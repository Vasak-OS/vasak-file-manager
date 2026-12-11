use std::fs;
use std::io::Read;

const MAX_PREVIEW_SIZE: u64 = 100 * 1024;

#[tauri::command]
pub fn read_text_file(path: String) -> Result<String, String> {
    let metadata = fs::metadata(&path).map_err(|e| format!("Failed to read file metadata: {e}"))?;

    if !metadata.is_file() {
        return Err("Not a file".into());
    }

    let file_size = metadata.len();
    let mut file = fs::File::open(&path).map_err(|e| format!("Failed to open file: {e}"))?;

    let read_size = std::cmp::min(file_size, MAX_PREVIEW_SIZE);
    let mut buffer = vec![0u8; read_size as usize];
    file.read_exact(&mut buffer)
        .map_err(|e| format!("Failed to read file: {e}"))?;

    let content =
        String::from_utf8(buffer).map_err(|e| format!("File is not valid UTF-8 text: {e}"))?;

    let is_truncated = file_size > MAX_PREVIEW_SIZE;

    Ok(if is_truncated {
        format!("{content}\n\n... (file truncated, showing first 100 KB)")
    } else {
        content
    })
}

/// Directorio temporal privado (0o700) para la salida de pdftoppm.
///
/// El modo 0o700 se fija explícitamente: `tempfile` crea el directorio con 0o777
/// (menos el umask) por omisión —con umask 022 queda 0o755—, lo que dejaría a
/// otros usuarios del temp compartido entrar y leer el PNG renderizado. Se aplica
/// vía `DirBuilder::mode`, atómico en el mkdir, sin ventana de carrera.
fn dir_temporal_privado() -> Result<tempfile::TempDir, String> {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .prefix("vsk-pdf-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .map_err(|e| format!("Failed to create temp dir: {e}"))
}

#[tauri::command]
pub fn read_pdf_preview(path: String) -> Result<String, String> {
    let metadata = fs::metadata(&path).map_err(|e| format!("Failed to read file metadata: {e}"))?;
    if !metadata.is_file() {
        return Err("Not a file".into());
    }

    // Directorio privado recién creado por llamada: pdftoppm escribe su PNG
    // adentro, así ningún otro usuario del temp compartido puede plantar un
    // symlink sobre la salida ni leerla. Se borra solo al salir —incluido el
    // camino de error— cuando se destruye `tmp_dir`.
    let tmp_dir = dir_temporal_privado()?;
    let tmp_output = tmp_dir.path().join("page");

    let status = std::process::Command::new("pdftoppm")
        .args(["-f", "1", "-l", "1", "-png", "-scale-to", "800"])
        .arg(&path)
        .arg(&tmp_output)
        .status()
        .map_err(|e| format!("Failed to run pdftoppm: {e}"))?;

    if !status.success() {
        return Err("pdftoppm failed to process the PDF".into());
    }

    // pdftoppm nombra la salida `<base>-<página>.png`, con el número rellenado
    // con ceros según la cantidad de páginas del documento; se busca por prefijo
    // en vez de asumir `-1.png`, igual que en `video_thumbnail`.
    let result_file = crate::video_thumbnail::png_generado(tmp_dir.path(), "page")
        .ok_or("pdftoppm no generó ninguna página")?;
    let data =
        fs::read(&result_file).map_err(|e| format!("Failed to read pdftoppm output: {e}"))?;

    use base64::Engine;
    Ok(base64::engine::general_purpose::STANDARD.encode(&data))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PDF_MINIMO: &[u8] = b"%PDF-1.4\n\
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>endobj\n\
trailer<</Root 1 0 R/Size 4>>\n%%EOF\n";

    #[test]
    fn la_vista_previa_del_pdf_no_sigue_un_symlink_plantado_en_el_temp_compartido() {
        // pdftoppm es requisito de la función: si falta, la prueba falla a la vista.
        assert!(
            std::process::Command::new("pdftoppm")
                .arg("-v")
                .output()
                .is_ok(),
            "pdftoppm no está instalado: no se puede probar read_pdf_preview"
        );

        let scratch = tempfile::tempdir().unwrap();
        let pdf = scratch.path().join("doc.pdf");
        fs::write(&pdf, PDF_MINIMO).unwrap();

        // Ruta predecible que usaba la versión vulnerable: <tmp>/vsk-pdf-<pid>-1.png
        let victima = scratch.path().join("victima.txt");
        fs::write(&victima, "contenido de la victima").unwrap();
        let trampa = std::env::temp_dir().join(format!("vsk-pdf-{}-1.png", std::process::id()));
        let _ = fs::remove_file(&trampa);
        std::os::unix::fs::symlink(&victima, &trampa).unwrap();

        let resultado = read_pdf_preview(pdf.to_string_lossy().into_owned());
        let _ = fs::remove_file(&trampa);

        assert_eq!(
            fs::read(&victima).unwrap(),
            b"contenido de la victima",
            "pdftoppm sobrescribió el archivo apuntado por el symlink predecible"
        );
        let b64 = resultado.expect("el PDF mínimo debería renderizarse");
        assert!(!b64.is_empty());
    }

    #[test]
    fn el_directorio_temporal_de_la_vista_previa_es_privado_del_dueno() {
        use std::os::unix::fs::PermissionsExt;
        let dir = dir_temporal_privado().unwrap();
        let modo = dir.path().metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(modo, 0o700, "modo {modo:o}: otros usuarios podrían entrar");
    }
}
