use log::info;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Lo que dice `run_with_pkexec` cuando la persona descartó el diálogo o la
/// autorización no se pudo obtener. Reconocerlo (`is_auth_refused`) es lo que
/// permite no volver a pedir la contraseña en la misma operación.
pub const AUTH_REFUSED: &str = "Authentication cancelled or polkit denied.";

#[cfg(not(test))]
fn pkexec_program() -> PathBuf {
    PathBuf::from("/usr/bin/pkexec")
}

/// En las pruebas, por omisión un programa que falla sin hacer nada: correr cada
/// operación de verdad sin que aparezca un diálogo de contraseña ni se toque el
/// disco. Una prueba puede poner el suyo (por hilo: corren en paralelo) para
/// contar cuántas veces se pidió elevar.
#[cfg(test)]
fn pkexec_program() -> PathBuf {
    testing::PKEXEC
        .with(|program| program.borrow().clone())
        .unwrap_or_else(|| PathBuf::from("/usr/bin/false"))
}

fn pkexec_available() -> bool {
    pkexec_program().exists()
}

/// Qué es el resultado de `pkexec`: 126 es que se descartó el diálogo y 127 que la
/// autorización no se pudo obtener (man pkexec); el resto es lo que dijo el
/// programa elevado.
fn outcome(exit_code: Option<i32>, stderr: &str) -> Result<(), String> {
    match exit_code {
        Some(0) => Ok(()),
        Some(126) | Some(127) => Err(AUTH_REFUSED.into()),
        _ => Err(stderr.trim().to_string()),
    }
}

/// `ETXTBSY` (26): otro hilo hizo `fork` mientras el `pkexec` falso de una prueba
/// seguía abierto para escribir, y el `exec` lo rechaza un instante. Pasa sólo con
/// pruebas en paralelo; se reintenta y no se le cuenta a nadie.
fn output_retrying_busy(args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut attempts = 0;
    loop {
        match Command::new(pkexec_program()).args(args).output() {
            Err(error) if error.raw_os_error() == Some(26) && attempts < 50 => {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result,
        }
    }
}

fn run_with_pkexec(args: &[&str]) -> Result<(), String> {
    if !pkexec_available() {
        return Err("pkexec not available. Install polkit.".into());
    }
    info!("Elevating privileges: pkexec {}", args.join(" "));
    let output =
        output_retrying_busy(args).map_err(|e| format!("Failed to execute pkexec: {e}"))?;
    outcome(
        output.status.code(),
        &String::from_utf8_lossy(&output.stderr),
    )
}

/// Si el error es que la persona no autorizó (descartó el diálogo o falló la
/// contraseña), no que el programa elevado falló.
pub fn is_auth_refused(error: &str) -> bool {
    error == AUTH_REFUSED
}

/// La autorización de **una** operación: lo que pide contraseña lo hace una vez, y
/// si la persona la rechaza no se vuelve a pedir.
///
/// Sin esto, una operación sobre varias cosas pide la contraseña por cada una, y
/// rechazarla en la primera no la detiene: la siguiente la vuelve a pedir.
#[derive(Default)]
pub struct Elevation {
    refused: Cell<bool>,
}

impl Elevation {
    pub fn new() -> Self {
        Self::default()
    }

    /// Si ya se rechazó en esta operación. Las operaciones no lo consultan: `attempt`
    /// ya no pide de nuevo.
    #[cfg(test)]
    pub fn refused(&self) -> bool {
        self.refused.get()
    }

    /// Da por rechazada la autorización de esta operación (la rechazó una
    /// llamada que no pasó por `attempt`).
    pub fn refuse(&self) {
        self.refused.set(true);
    }

    /// Corre `ask` (una llamada a pkexec) salvo que ya se haya rechazado: en ese
    /// caso devuelve el mismo rechazo sin mostrar nada.
    pub fn attempt(&self, ask: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        if self.refused.get() {
            return Err(AUTH_REFUSED.into());
        }
        let result = ask();
        if result.as_ref().is_err_and(|error| is_auth_refused(error)) {
            self.refused.set(true);
        }
        result
    }
}

/// `cp`/`touch` como root siguen un symlink en el destino y escriben a través, hacia
/// su objetivo, fuera del directorio elegido (CWE-59). La ruta sin privilegios ya se
/// protege con `symlink_metadata`/`create_new`, pero estos comandos elevados llegan
/// a un destino que un tercero no-root podría haber ocupado con un enlace (p. ej. un
/// directorio de grupo escribible).
///
/// Dos banderas, juntas, hacen que el destino **no** se siga: `--remove-destination`
/// desvincula lo que ocupa el nombre —un symlink a archivo o colgante— antes de abrir,
/// y `-T` (`--no-target-directory`) trata el destino como el archivo/carpeta en sí, no
/// como un directorio donde entrar: sin `-T`, un symlink→directorio se resolvería y se
/// copiaría *adentro* del objetivo (el escape seguiría abierto). Un destino real que se
/// reemplaza se borra igual que antes, y en `copy_dir_contents_with_pkexec` el merge
/// sobre un dir real existente sigue funcionando (sólo pisa los archivos que toca).
///
/// Queda una carrera residual (BAJA): `cp` hace `unlink()`→`open()` sin `O_NOFOLLOW`,
/// así que un tercero con escritura en el directorio podría replantar el enlace entre
/// medio. No es alcanzable en el caso normal —se eleva porque el directorio es de root,
/// donde ese tercero no escribe—; cerrarla del todo pediría `openat(O_NOFOLLOW)`, que
/// `cp` no expresa.
const REMOVE_DEST: &str = "--remove-destination";
const NO_TARGET_DIR: &str = "-T";

pub fn copy_with_pkexec(src: &Path, dest: &Path) -> Result<(), String> {
    run_with_pkexec(&[
        "cp",
        "-r",
        NO_TARGET_DIR,
        REMOVE_DEST,
        "--",
        &src.to_string_lossy(),
        &dest.to_string_lossy(),
    ])
}

/// `$1` el origen, `$2` el destino. Si `cp` falla, se borra el destino a medias
/// y se propaga el fallo. En una sola línea, que es como queda en el registro.
const COPY_FILE_OR_CLEANUP: &str =
    "src=$1; dest=$2; cp -T --remove-destination -- \"$src\" \"$dest\" || { rm -f -- \"$dest\"; exit 1; }";

/// La copia elevada de **un archivo** a un destino que esta llamada crea (el
/// submenú «Nuevo documento» cae acá cuando falta permiso). A diferencia de
/// `copy_with_pkexec`, borra el destino si `cp` falla a mitad: como la copia lo
/// crea, un archivo a medias queda huérfano y de root, y un reintento con el
/// mismo nombre chocaría con «ya existe». La limpieza va en la misma elevación
/// —una sola contraseña— y las rutas viajan como argumentos del script, nunca
/// dentro de su texto. No es para `copy_with_pkexec` genérico: con un `dest` que
/// ya existía (p. ej. al sobrescribir), borrarlo al fallar sería un desastre.
pub fn copy_file_with_pkexec_cleanup(src: &Path, dest: &Path) -> Result<(), String> {
    run_with_pkexec(&[
        "sh",
        "-c",
        COPY_FILE_OR_CLEANUP,
        "sh",
        &src.to_string_lossy(),
        &dest.to_string_lossy(),
    ])
}

/// El **contenido** de una carpeta sobre `dest`, exista ya o no. `cp -r src dest`
/// con `dest` existente copia *adentro* (`dest/src`), y una copia sin privilegios
/// que quedó a medias lo deja existiendo.
pub fn copy_dir_contents_with_pkexec(src: &Path, dest: &Path) -> Result<(), String> {
    run_with_pkexec(&[
        "cp",
        "-r",
        "-T",
        REMOVE_DEST,
        "--",
        &src.to_string_lossy(),
        &dest.to_string_lossy(),
    ])
}

/// Varias cosas **adentro** de `dest_dir`, con su mismo nombre, en una sola
/// elevación: una contraseña por operación y no una por archivo.
pub fn copy_into_with_pkexec(sources: &[&Path], dest_dir: &Path) -> Result<(), String> {
    let dest_dir = dest_dir.to_string_lossy().into_owned();
    let sources: Vec<String> = sources
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let mut args = vec!["cp", "-r", "-t", dest_dir.as_str(), REMOVE_DEST, "--"];
    args.extend(sources.iter().map(String::as_str));
    run_with_pkexec(&args)
}

/// Varias cosas **adentro** de `dest_dir`, con su mismo nombre, en una sola
/// elevación (`mv` también cruza dispositivos, copiando y borrando el original).
/// Si antes hay que borrar lo que ocupaba el lugar («reemplazar»), o sólo falta
/// borrar originales que ya se copiaron, va en la misma llamada: dos llamadas
/// serían dos contraseñas.
pub fn move_into_with_pkexec(
    removals: &[&Path],
    sources: &[&Path],
    dest_dir: &Path,
) -> Result<(), String> {
    let dest_dir = dest_dir.to_string_lossy().into_owned();
    let removals: Vec<String> = removals
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let sources: Vec<String> = sources
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    if removals.is_empty() {
        let mut args = vec!["mv", "-t", dest_dir.as_str(), "--"];
        args.extend(sources.iter().map(String::as_str));
        return run_with_pkexec(&args);
    }
    // Las rutas viajan como argumentos del script, nunca dentro de su texto.
    let count = removals.len().to_string();
    let mut args = vec![
        "sh",
        "-c",
        MOVE_AFTER_REMOVING,
        "sh",
        count.as_str(),
        dest_dir.as_str(),
    ];
    args.extend(removals.iter().map(String::as_str));
    args.extend(sources.iter().map(String::as_str));
    run_with_pkexec(&args)
}

/// `$1` cuántas rutas hay que borrar, `$2` el destino; después van esas rutas y,
/// al final, lo que se mueve adentro. En una sola línea, que es como queda en el
/// registro de llamadas.
const MOVE_AFTER_REMOVING: &str = "set -e; count=$1; dest=$2; shift 2; \
     while [ \"$count\" -gt 0 ]; do rm -rf -- \"$1\"; shift; count=$((count - 1)); done; \
     if [ \"$#\" -gt 0 ]; then mv -t \"$dest\" -- \"$@\"; fi";

/// Varias rutas en una sola elevación: una contraseña por operación.
pub fn remove_many_with_pkexec(paths: &[&Path]) -> Result<(), String> {
    let paths: Vec<String> = paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let mut args = vec!["rm", "-rf", "--"];
    args.extend(paths.iter().map(String::as_str));
    run_with_pkexec(&args)
}

pub fn move_with_pkexec(src: &Path, dest: &Path) -> Result<(), String> {
    run_with_pkexec(&["mv", "--", &src.to_string_lossy(), &dest.to_string_lossy()])
}

pub fn remove_with_pkexec(path: &Path) -> Result<(), String> {
    run_with_pkexec(&["rm", "-rf", "--", &path.to_string_lossy()])
}

pub fn create_dir_with_pkexec(path: &Path) -> Result<(), String> {
    run_with_pkexec(&["mkdir", "-p", "--", &path.to_string_lossy()])
}

pub fn create_file_with_pkexec(path: &Path) -> Result<(), String> {
    // `touch` sigue un symlink en `path` y crea/toca su objetivo, fuera del
    // directorio elegido (CWE-59). `cp --remove-destination -- /dev/null` desvincula
    // lo que ocupa el nombre y deja un archivo vacío real en su lugar, sin seguir el
    // enlace (igual que el `create_new`/O_EXCL de la ruta sin privilegios).
    run_with_pkexec(&[
        "cp",
        NO_TARGET_DIR,
        REMOVE_DEST,
        "--",
        "/dev/null",
        &path.to_string_lossy(),
    ])
}

pub fn rename_with_pkexec(src: &Path, dest: &Path) -> Result<(), String> {
    run_with_pkexec(&["mv", "--", &src.to_string_lossy(), &dest.to_string_lossy()])
}

/// Por el código y no sólo por el texto: GTK pone el proceso en el idioma de la
/// persona, y en castellano glibc dice «Permiso denegado», que no estaba en la
/// lista —no se pedía la contraseña nunca—. Rust agrega `(os error N)` en
/// cualquier idioma: 13 es `EACCES` y 1 es `EPERM`.
pub fn is_permission_denied(error: &str) -> bool {
    error.contains("(os error 13)")
        || error.contains("(os error 1)")
        || error.contains("Permiso denegado")
        || error.contains("Permission denied")
        || error.contains("Acceso denegado")
        || error.contains("Operation not permitted")
        || error.contains("Operación no permitida")
}

/// El `pkexec` falso de las pruebas de elevación (ver `pkexec_program`).
#[cfg(test)]
pub(crate) mod testing {
    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    thread_local! {
        pub(super) static PKEXEC: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    /// Un directorio de prueba propio, vacío.
    pub(crate) fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vasak-fm-{name}-{}", std::process::id()));
        cleanup(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Borra un directorio de prueba aunque haya quedado sin permiso de escritura.
    pub(crate) fn cleanup(dir: &Path) {
        if dir.exists() {
            let _ = std::process::Command::new("chmod")
                .args(["-R", "u+rwx"])
                .arg(dir)
                .status();
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// Quita el permiso de escritura: como un destino de root para una persona común.
    pub(crate) fn make_read_only(dir: &Path) {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    }

    /// Si la prueba corre como root el destino «de root» no niega nada.
    pub(crate) fn running_as_root() -> bool {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/proc/self")
            .map(|m| m.uid() == 0)
            .unwrap_or(false)
    }

    fn install(dir: &Path, script: &str) -> PathBuf {
        let program = dir.join("pkexec-falso");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        PKEXEC.with(|p| *p.borrow_mut() = Some(program));
        dir.join("invocaciones.log")
    }

    /// Un `pkexec` que **autoriza**: anota cada llamada y corre el comando con
    /// `root` escribible sólo mientras dura, como si lo hiciera root.
    pub(crate) fn install_authorizing(dir: &Path, root: &Path) -> PathBuf {
        let log = dir.join("invocaciones.log");
        install(
            dir,
            &format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\nchmod -R u+w '{}'\n\"$@\"\nrc=$?\nchmod -R u-w '{}'\nexit $rc\n",
                log.display(),
                root.display(),
                root.display()
            ),
        )
    }

    /// Un `pkexec` que **no autoriza**: anota la llamada y sale con `code`
    /// (126: se descartó el diálogo; 127: no se pudo autorizar).
    pub(crate) fn install_refusing(dir: &Path, code: i32) -> PathBuf {
        let log = dir.join("invocaciones.log");
        install(
            dir,
            &format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\nexit {code}\n",
                log.display()
            ),
        )
    }

    /// Las llamadas a pkexec que hubo, una por línea (los argumentos).
    pub(crate) fn invocations(log: &Path) -> Vec<String> {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cada_operacion_elevada_pasa_por_pkexec_y_devuelve_su_fallo() {
        let a = Path::new("/no/existe/a");
        let b = Path::new("/no/existe/b");
        assert!(copy_with_pkexec(a, b).is_err());
        assert!(move_with_pkexec(a, b).is_err());
        assert!(remove_with_pkexec(a).is_err());
        assert!(create_dir_with_pkexec(a).is_err());
        assert!(create_file_with_pkexec(a).is_err());
        assert!(rename_with_pkexec(a, b).is_err());
        assert!(copy_dir_contents_with_pkexec(a, b).is_err());
        assert!(copy_into_with_pkexec(&[a, b], Path::new("/no/existe/c")).is_err());
    }

    #[test]
    fn mover_y_borrar_varias_cosas_es_una_sola_llamada_con_todas_las_rutas() {
        use super::testing::*;
        let dir = scratch("argumentos-mover-borrar");
        let log = install_refusing(&dir, 126);
        let (a, b, dest) = (Path::new("/o/a"), Path::new("/o/b"), Path::new("/d"));

        assert_eq!(
            move_into_with_pkexec(&[], &[a, b], dest),
            Err(AUTH_REFUSED.to_string())
        );
        assert_eq!(
            remove_many_with_pkexec(&[a, b]),
            Err(AUTH_REFUSED.to_string())
        );

        let calls = invocations(&log);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0], "mv -t /d -- /o/a /o/b");
        assert_eq!(calls[1], "rm -rf -- /o/a /o/b");
        cleanup(&dir);
    }

    #[test]
    fn el_mensaje_en_castellano_de_permiso_denegado_se_detecta() {
        assert!(is_permission_denied("Permiso denegado (os error 13)"));
        assert!(is_permission_denied("Permiso denegado"));
    }

    #[test]
    fn el_codigo_13_se_detecta_aunque_el_texto_este_en_otro_idioma() {
        assert!(is_permission_denied("Zugriff verweigert (os error 13)"));
    }

    #[test]
    fn el_error_de_operacion_no_permitida_por_codigo_se_detecta() {
        let error = std::io::Error::from_raw_os_error(1).to_string();
        assert!(error.contains("(os error 1)"));
        assert!(is_permission_denied(&error));
        assert!(is_permission_denied("Operação não permitida (os error 1)"));
    }

    #[test]
    fn el_error_de_permiso_del_sistema_se_detecta_sea_cual_sea_el_idioma() {
        let error = std::io::Error::from_raw_os_error(13).to_string();
        assert!(is_permission_denied(&error));
    }

    #[test]
    fn los_errores_ajenos_a_los_permisos_no_piden_contrasena() {
        assert!(!is_permission_denied(
            "No such file or directory (os error 2)"
        ));
        assert!(!is_permission_denied(
            "No existe el archivo o el directorio (os error 2)"
        ));
        assert!(!is_permission_denied(
            "Cannot allocate memory (os error 12)"
        ));
        assert!(!is_permission_denied("No child processes (os error 10)"));
        assert!(!is_permission_denied("File exists (os error 17)"));
    }

    #[test]
    fn el_resultado_de_pkexec_distingue_no_autorizar_de_fallar_el_programa() {
        assert_eq!(outcome(Some(0), ""), Ok(()));
        // 126: se descartó el diálogo. 127: no se pudo autorizar (man pkexec). Antes
        // sólo se conocía el 127, y el 126 salía como un error sin texto.
        assert_eq!(outcome(Some(126), ""), Err(AUTH_REFUSED.to_string()));
        assert_eq!(outcome(Some(127), "x"), Err(AUTH_REFUSED.to_string()));
        // El programa elevado que falla dice por qué, y eso no es un rechazo.
        assert_eq!(
            outcome(Some(1), "cp: no hay espacio\n"),
            Err("cp: no hay espacio".to_string())
        );
        assert_eq!(outcome(None, "murió"), Err("murió".to_string()));
    }

    #[test]
    fn solo_el_rechazo_de_la_autorizacion_cuenta_como_rechazo() {
        assert!(is_auth_refused(AUTH_REFUSED));
        assert!(!is_auth_refused("cp: Permission denied"));
        assert!(!is_auth_refused(""));
    }

    #[test]
    fn la_autorizacion_de_una_operacion_no_vuelve_a_pedir_tras_un_rechazo() {
        let elevation = Elevation::new();
        let mut asked = 0;

        let first = elevation.attempt(|| {
            asked += 1;
            Err(AUTH_REFUSED.to_string())
        });
        let second = elevation.attempt(|| {
            asked += 1;
            Ok(())
        });

        assert_eq!(first, Err(AUTH_REFUSED.to_string()));
        // Sin esto cada cosa de la operación volvía a mostrar la contraseña.
        assert_eq!(second, Err(AUTH_REFUSED.to_string()));
        assert_eq!(asked, 1);
        assert!(elevation.refused());
    }

    #[test]
    fn un_fallo_del_programa_elevado_no_corta_las_autorizaciones_siguientes() {
        let elevation = Elevation::new();

        assert!(elevation.attempt(|| Err("cp: sin espacio".into())).is_err());
        assert!(!elevation.refused());
        assert_eq!(elevation.attempt(|| Ok(())), Ok(()));
    }

    #[test]
    fn rechazar_por_fuera_de_attempt_tambien_corta() {
        let elevation = Elevation::new();
        elevation.refuse();
        let mut asked = false;

        let result = elevation.attempt(|| {
            asked = true;
            Ok(())
        });

        assert!(result.is_err() && !asked);
    }

    #[test]
    fn copiar_varias_cosas_adentro_es_una_sola_llamada_con_cada_origen() {
        let dir = testing::scratch("polkit-adentro");
        let log = testing::install_refusing(&dir, 1);

        let _ = copy_into_with_pkexec(
            &[Path::new("/o/a b.txt"), Path::new("/o/carpeta")],
            Path::new("/d"),
        );

        // `-t` antes de `--` y los orígenes después: un nombre que empieza con
        // «-» no se toma por opción.
        assert_eq!(
            testing::invocations(&log),
            vec!["cp -r -t /d --remove-destination -- /o/a b.txt /o/carpeta".to_string()]
        );
        testing::cleanup(&dir);
    }

    #[test]
    fn copiar_el_contenido_de_una_carpeta_usa_t_para_no_anidarla() {
        let dir = testing::scratch("polkit-contenido");
        let log = testing::install_refusing(&dir, 1);

        let _ = copy_dir_contents_with_pkexec(Path::new("/o/c"), Path::new("/d/c"));

        assert_eq!(
            testing::invocations(&log),
            vec!["cp -r -T --remove-destination -- /o/c /d/c".to_string()]
        );
        testing::cleanup(&dir);
    }

    /// Un `pkexec` «pasa-manos»: corre el comando tal cual, sin elevar.
    fn install_passthrough(dir: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let program = dir.join("pkexec-pasamanos");
        std::fs::write(&program, "#!/bin/sh\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        testing::PKEXEC.with(|p| *p.borrow_mut() = Some(program));
    }

    #[test]
    fn la_copia_de_un_archivo_con_limpieza_devuelve_el_fallo_de_pkexec() {
        let a = Path::new("/no/existe/a");
        let b = Path::new("/no/existe/b");
        assert!(copy_file_with_pkexec_cleanup(a, b).is_err());
    }

    #[test]
    fn la_copia_con_limpieza_deja_el_archivo_con_el_mismo_contenido() {
        let dir = testing::scratch("copia-limpieza-feliz");
        install_passthrough(&dir);
        let (src, dest) = (
            dir.join("origen con espacios.txt"),
            dir.join("destino 'raro'.txt"),
        );
        std::fs::write(&src, "contenido de la plantilla").unwrap();

        assert_eq!(copy_file_with_pkexec_cleanup(&src, &dest), Ok(()));
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "contenido de la plantilla"
        );
        testing::cleanup(&dir);
    }

    #[test]
    fn si_la_copia_falla_se_borra_el_destino_a_medias() {
        let dir = testing::scratch("copia-limpieza-falla");
        install_passthrough(&dir);
        let (src, dest) = (dir.join("no-existe"), dir.join("parcial.txt"));
        std::fs::write(&dest, "a medias").unwrap();

        assert!(copy_file_with_pkexec_cleanup(&src, &dest).is_err());
        assert!(!dest.exists(), "el parcial debía borrarse");
        testing::cleanup(&dir);
    }

    #[test]
    fn la_copia_generica_en_el_mismo_fallo_no_borra_el_destino() {
        let dir = testing::scratch("copia-generica-falla");
        install_passthrough(&dir);
        let (src, dest) = (dir.join("no-existe"), dir.join("previo.txt"));
        std::fs::write(&dest, "ya existia").unwrap();

        assert!(copy_with_pkexec(&src, &dest).is_err());
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "ya existia");
        testing::cleanup(&dir);
    }

    /// Un destino que es un symlink a un «testigo» fuera de la carpeta: la copia
    /// elevada no debe escribir a través del enlace (CWE-59).
    fn destino_enlazado_a_testigo(dir: &Path) -> (PathBuf, PathBuf) {
        let testigo = dir.join("testigo-afuera.txt");
        std::fs::write(&testigo, "original del testigo").unwrap();
        let dest = dir.join("destino.txt");
        std::os::unix::fs::symlink(&testigo, &dest).unwrap();
        (testigo, dest)
    }

    #[test]
    fn copiar_sobre_un_symlink_no_escribe_en_su_objetivo() {
        let dir = testing::scratch("copia-symlink");
        install_passthrough(&dir);
        let (testigo, dest) = destino_enlazado_a_testigo(&dir);
        let src = dir.join("origen.txt");
        std::fs::write(&src, "contenido del origen").unwrap();

        assert_eq!(copy_with_pkexec(&src, &dest), Ok(()));
        assert_eq!(
            std::fs::read_to_string(&testigo).unwrap(),
            "original del testigo"
        );
        assert!(!std::fs::symlink_metadata(&dest).unwrap().is_symlink());
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "contenido del origen"
        );
        testing::cleanup(&dir);
    }

    #[test]
    fn copiar_adentro_sobre_un_symlink_no_escribe_en_su_objetivo() {
        let dir = testing::scratch("copia-adentro-symlink");
        install_passthrough(&dir);
        let (testigo, dest) = destino_enlazado_a_testigo(&dir);
        let origenes = dir.join("origenes");
        std::fs::create_dir(&origenes).unwrap();
        std::fs::write(origenes.join("destino.txt"), "contenido del origen").unwrap();

        assert_eq!(
            copy_into_with_pkexec(&[&origenes.join("destino.txt")], &dir),
            Ok(())
        );
        assert_eq!(
            std::fs::read_to_string(&testigo).unwrap(),
            "original del testigo"
        );
        assert!(!std::fs::symlink_metadata(&dest).unwrap().is_symlink());
        testing::cleanup(&dir);
    }

    #[test]
    fn la_copia_con_limpieza_sobre_un_symlink_no_escribe_en_su_objetivo() {
        let dir = testing::scratch("copia-limpieza-symlink");
        install_passthrough(&dir);
        let (testigo, dest) = destino_enlazado_a_testigo(&dir);
        let src = dir.join("origen.txt");
        std::fs::write(&src, "contenido del origen").unwrap();

        assert_eq!(copy_file_with_pkexec_cleanup(&src, &dest), Ok(()));
        assert_eq!(
            std::fs::read_to_string(&testigo).unwrap(),
            "original del testigo"
        );
        assert!(!std::fs::symlink_metadata(&dest).unwrap().is_symlink());
        testing::cleanup(&dir);
    }

    #[test]
    fn crear_un_archivo_sobre_un_symlink_colgante_no_crea_su_objetivo() {
        let dir = testing::scratch("crear-symlink-colgante");
        install_passthrough(&dir);
        let testigo = dir.join("testigo-afuera.txt");
        let dest = dir.join("nuevo.txt");
        std::os::unix::fs::symlink(&testigo, &dest).unwrap();

        assert_eq!(create_file_with_pkexec(&dest), Ok(()));
        assert!(!testigo.exists(), "no debía crearse el objetivo del enlace");
        assert!(!std::fs::symlink_metadata(&dest).unwrap().is_symlink());
        assert_eq!(std::fs::metadata(&dest).unwrap().len(), 0);
        testing::cleanup(&dir);
    }

    /// Un destino que es un symlink a un directorio real «externo»: sin `-T`, `cp`
    /// lo resuelve y crea el archivo *adentro* del directorio de afuera (CWE-59).
    fn destino_enlazado_a_directorio_externo(dir: &Path) -> (PathBuf, PathBuf) {
        let externo = dir.join("directorio-externo");
        std::fs::create_dir(&externo).unwrap();
        let dest = dir.join("destino.txt");
        std::os::unix::fs::symlink(&externo, &dest).unwrap();
        (externo, dest)
    }

    fn assert_enlace_reemplazado_sin_escape(externo: &Path, dest: &Path) {
        assert_eq!(
            std::fs::read_dir(externo).unwrap().count(),
            0,
            "no debía aparecer nada dentro del directorio externo"
        );
        assert!(std::fs::symlink_metadata(dest).unwrap().is_file());
    }

    #[test]
    fn copiar_sobre_un_symlink_a_directorio_no_escapa_al_directorio() {
        let dir = testing::scratch("copia-symlink-dir");
        install_passthrough(&dir);
        let (externo, dest) = destino_enlazado_a_directorio_externo(&dir);
        let src = dir.join("origen.txt");
        std::fs::write(&src, "contenido del origen").unwrap();

        assert_eq!(copy_with_pkexec(&src, &dest), Ok(()));
        assert_enlace_reemplazado_sin_escape(&externo, &dest);
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "contenido del origen"
        );
        testing::cleanup(&dir);
    }

    #[test]
    fn la_copia_con_limpieza_sobre_un_symlink_a_directorio_no_escapa() {
        let dir = testing::scratch("copia-limpieza-symlink-dir");
        install_passthrough(&dir);
        let (externo, dest) = destino_enlazado_a_directorio_externo(&dir);
        let src = dir.join("origen.txt");
        std::fs::write(&src, "contenido del origen").unwrap();

        assert_eq!(copy_file_with_pkexec_cleanup(&src, &dest), Ok(()));
        assert_enlace_reemplazado_sin_escape(&externo, &dest);
        testing::cleanup(&dir);
    }

    #[test]
    fn crear_un_archivo_sobre_un_symlink_a_directorio_no_escapa() {
        let dir = testing::scratch("crear-symlink-dir");
        install_passthrough(&dir);
        let (externo, dest) = destino_enlazado_a_directorio_externo(&dir);

        assert_eq!(create_file_with_pkexec(&dest), Ok(()));
        assert_enlace_reemplazado_sin_escape(&externo, &dest);
        assert_eq!(std::fs::metadata(&dest).unwrap().len(), 0);
        testing::cleanup(&dir);
    }
}
