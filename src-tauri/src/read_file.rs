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

/// Ruta de entrada en forma segura para pasarla como argumento a `pdftoppm`.
///
/// `pdftoppm` toma cualquier token que empiece con `-` como opción, así que un
/// archivo cuyo nombre empieza con guion —p. ej. `-r`, `-mono.pdf`— pasado como
/// ruta relativa se interpreta como una bandera (#209): no hay inyección de
/// comando (no hay shell), pero la vista previa falla o se porta raro. Las rutas
/// absolutas empiezan con `/` y nunca tienen ese problema; a las relativas se les
/// antepone `./`, que deja el guion a salvo sin cambiar a qué archivo apuntan.
fn arg_entrada_pdftoppm(path: &str) -> std::ffi::OsString {
    use std::ffi::OsString;
    if std::path::Path::new(path).is_absolute() {
        OsString::from(path)
    } else {
        let mut arg = OsString::from("./");
        arg.push(path);
        arg
    }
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

    // Con plazo acotado (reusa `video_thumbnail::con_plazo`): un PDF patológico
    // puede colgar `pdftoppm` indefinidamente, y con `Command::status()` —sin
    // plazo— se congelaba la vista previa para siempre (#209).
    let mut orden = std::process::Command::new("pdftoppm");
    orden
        .args(["-f", "1", "-l", "1", "-png", "-scale-to", "800"])
        .arg(arg_entrada_pdftoppm(&path))
        .arg(&tmp_output);
    let salida = crate::video_thumbnail::con_plazo(orden)?;

    if !salida.status.success() {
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

    #[test]
    fn una_ruta_relativa_con_guion_inicial_no_se_pasa_como_opcion() {
        let arg = arg_entrada_pdftoppm("-foo.pdf");
        assert!(
            !arg.to_string_lossy().starts_with('-'),
            "{arg:?} empieza con guion: pdftoppm lo tomaría como opción"
        );
        assert_eq!(arg, std::ffi::OsString::from("./-foo.pdf"));
    }

    #[test]
    fn una_ruta_absoluta_se_pasa_tal_cual() {
        assert_eq!(
            arg_entrada_pdftoppm("/abs/-foo.pdf"),
            std::ffi::OsString::from("/abs/-foo.pdf")
        );
    }

    /// Serializa las pruebas que cambian el directorio de trabajo del proceso.
    static CWD: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct RestauraCwd(std::path::PathBuf);
    impl Drop for RestauraCwd {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.0);
        }
    }

    #[test]
    fn un_pdf_relativo_con_nombre_de_opcion_se_previsualiza() {
        assert!(
            std::process::Command::new("pdftoppm")
                .arg("-v")
                .output()
                .is_ok(),
            "pdftoppm no está instalado: no se puede probar read_pdf_preview"
        );
        let _cerrojo = CWD.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let _restaura = RestauraCwd(std::env::current_dir().unwrap());
        std::env::set_current_dir(dir.path()).unwrap();
        fs::write("-r", PDF_MINIMO).unwrap();

        let b64 = read_pdf_preview("-r".into())
            .expect("un PDF cuyo nombre empieza con guion debería renderizarse");
        assert!(!b64.is_empty());
    }
}
