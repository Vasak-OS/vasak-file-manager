//! La interfaz `org.freedesktop.FileManager1` y el ruteo de una ruta a la
//! ventana que ya está abierta.
//!
//! Es el contrato estándar de freedesktop para «mostrar esto en el gestor de
//! archivos»: lo hablan GTK, los navegadores y cualquier app que quiera abrir
//! una carpeta o resaltar un archivo. Sin él, «mostrar en la carpeta» no hacía
//! nada, y cada invocación por línea de comandos abría una ventana nueva en vez
//! de sumar una pestaña a la que ya estaba.
//!
//! Las dos puertas —el bus y la instancia única— terminan en lo mismo: resolver
//! lo que pidieron a un directorio que existe (reusando `startup_path`) y
//! avisarle al frontend para que lo abra en una pestaña nueva, al frente.

use std::path::PathBuf;

use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewWindow};

use crate::startup_path;
use crate::window;

/// El nombre de bus, la ruta de objeto y el nombre de la interfaz, tal como los
/// fija freedesktop.
const BUS_NAME: &str = "org.freedesktop.FileManager1";
const OBJECT_PATH: &str = "/org/freedesktop/FileManager1";

/// El evento que escucha el frontend para abrir cada ruta en una pestaña.
const OPEN_PATHS_EVENT: &str = "open-paths";

/// Resuelve cada URI a un directorio y, si hay alguno, lo rutea a la ventana.
///
/// Devuelve las rutas resueltas sólo para que las pruebas puedan comprobar el
/// mapeo sin un bus ni una ventana de por medio.
fn resolve_uris(uris: &[String]) -> Vec<PathBuf> {
    uris.iter()
        .filter_map(|uri| startup_path::resolve(uri))
        .collect()
}

/// Lleva al frente la ventana elegida y le pide a su frontend que abra cada ruta
/// en una pestaña nueva.
///
/// Con varias ventanas sobre un mismo backend, el aviso ya no es un broadcast:
/// se dirige a la ventana que corresponde (`window::pick_target_window` elige la
/// enfocada, si no `main`, si no cualquiera) con `emit_to`, para que la ruta no
/// aparezca en todas. Si no hay ninguna ventana —todas cerradas, backend vivo—,
/// se abre una sembrándole las rutas, que su frontend reclama al montarse con
/// `take_pending_paths`: emitir a una ventana recién creada correría contra el
/// montaje de su listener.
///
/// El foco es con lo que da Tauri: bajo Wayfire `set_focus` devuelve `Ok` y el
/// compositor lo ignora, así que la ventana puede no levantarse sola; traerla al
/// frente de verdad es trabajo del compositor y queda fuera de acá.
pub fn route<R: Runtime>(app: &AppHandle<R>, paths: &[PathBuf]) {
    if paths.is_empty() {
        return;
    }

    let as_strings: Vec<String> = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();

    // Elegir una ventana viva a la que dirigir el aviso. La elegida puede cerrarse
    // entre que se la elige y que se la va a usar, así que se devuelve el handle ya
    // obtenido en el mismo paso en que se lo confirma presente: nunca se emite a un
    // label muerto —una `main` viva no recibiría nada—. Si no queda ninguna, se
    // siembra una ventana nueva con las rutas, para que un pedido externo no se
    // pierda mientras haya backend vivo.
    let target = resolve_live_target(
        || window::pick_target_window(app),
        |label| app.get_webview_window(label),
    );

    match target {
        Some(window) => {
            // Enfocar va siempre sobre ESE handle, sin una segunda consulta por
            // label que pudiera encontrarlo ya cerrado y perder el pedido en vez de
            // haberlo redirigido a otra ventana viva.
            let _ = window.unminimize();
            let _ = window.set_focus();
            // El handshake de readiness: si la ventana elegida todavía no montó su
            // listener de `open-paths` (recién enfocada o recién creada), emitir se
            // perdería. El gate retiene el pedido y la ventana lo drena al avisar que
            // está lista; si ya lo está, se emite en el acto.
            match window::route_paths_for(window.label(), as_strings) {
                Some(paths) => {
                    let _ = window.emit_to(window.label(), OPEN_PATHS_EVENT, paths);
                }
                None => {
                    // Encolado: la ventana reclamará las rutas con
                    // `window_ready_for_paths` en cuanto su listener esté montado.
                    // Salvo que se haya cerrado en el ínterin: ahí su `forget` ya
                    // corrió y lo encolado quedaría bajo un label muerto. Se
                    // reconfirma la vida (con el lock del gate ya liberado) y, si no
                    // está, se limpia para no filtrar la entrada.
                    window::forget_if_dead(
                        window.label(),
                        app.get_webview_window(window.label()).is_some(),
                    );
                }
            }
        }
        None => {
            if let Err(error) = window::open_window_with_paths(app, as_strings) {
                log::warn!("No se pudo abrir una ventana para las rutas entrantes: {error}");
            }
        }
    }
}

/// Repite `pick` hasta que `get` devuelva un handle vivo para el label elegido, y
/// devuelve ESE handle (no sólo el label). La ventana elegida puede cerrarse entre
/// que se la elige y que se la usa; devolver el `WebviewWindow` ya obtenido en el
/// mismo paso en que se lo confirma presente deja que el caller enfoque y emita sobre
/// él sin una segunda consulta por label que podría encontrarlo ya cerrado. Se vuelve
/// a elegir mientras `pick` dé un label que `get` no resuelve; devuelve `None` en
/// cuanto `pick` no da ninguno (el caller siembra una ventana nueva). El lazo termina
/// porque las ventanas sólo salen del registro al cerrarse.
fn resolve_live_target<R: Runtime>(
    mut pick: impl FnMut() -> Option<String>,
    get: impl Fn(&str) -> Option<WebviewWindow<R>>,
) -> Option<WebviewWindow<R>> {
    loop {
        // `?`: en cuanto `pick` no da ningún label, se devuelve `None` y el caller
        // siembra una ventana nueva.
        let label = pick()?;
        if let Some(window) = get(&label) {
            return Some(window);
        }
        // La elegida ya no está; elegir otra.
    }
}

struct FileManager1<R: Runtime> {
    app: AppHandle<R>,
}

#[zbus::interface(name = "org.freedesktop.FileManager1")]
impl<R: Runtime> FileManager1<R> {
    /// Abre cada carpeta en una pestaña. Las URIs ya son directorios.
    fn show_folders(&self, uris: Vec<String>, _startup_id: String) {
        route(&self.app, &resolve_uris(&uris));
    }

    /// Resalta cada archivo: `startup_path::resolve` devuelve la carpeta que lo
    /// contiene, que es lo que se abre.
    fn show_items(&self, uris: Vec<String>, _startup_id: String) {
        route(&self.app, &resolve_uris(&uris));
    }

    /// No hay una vista de propiedades a la que llegar por el bus; lo honesto es
    /// abrir la carpeta que contiene el elemento, como `ShowItems`.
    fn show_item_properties(&self, uris: Vec<String>, _startup_id: String) {
        route(&self.app, &resolve_uris(&uris));
    }
}

/// Registra el nombre de bus y sirve la interfaz hasta que el proceso termina.
///
/// Si el nombre ya tiene dueño —otro gestor de archivos corriendo— falla el
/// registro y se devuelve el error: no es fatal, el gestor anda igual, sólo que
/// «mostrar en la carpeta» irá a ese otro. Mantener viva la conexión es lo que
/// deja la interfaz publicada, así que la función no retorna mientras el bus
/// esté arriba.
pub async fn serve(app: AppHandle) -> zbus::Result<()> {
    let _connection = zbus::connection::Builder::session()?
        .name(BUS_NAME)?
        .serve_at(OBJECT_PATH, FileManager1 { app })?
        .build()
        .await?;

    // La conexión se cierra al soltarse: pending la mantiene en alcance.
    std::future::pending::<()>().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tauri::Listener;

    use std::path::Path;

    use super::*;

    fn temporal(nombre: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vasak-fm1-{nombre}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Las URIs de carpeta se resuelven tal cual; `ShowFolders` abre eso.
    #[test]
    fn resuelve_uris_de_carpeta() {
        let dir = temporal("carpeta");
        let uri = format!("file://{}", dir.to_str().unwrap());
        assert_eq!(resolve_uris(&[uri]), vec![dir]);
    }

    /// `ShowItems` llega con el archivo: lo que se abre es la carpeta que lo
    /// contiene, no el archivo.
    #[test]
    fn un_item_se_resuelve_a_su_carpeta() {
        let dir = temporal("con-item");
        let archivo = dir.join("foto.png");
        std::fs::write(&archivo, b"").unwrap();
        let uri = format!("file://{}", archivo.to_str().unwrap());
        assert_eq!(resolve_uris(&[uri]), vec![dir]);
    }

    /// Sin URIs no hay nada que abrir.
    #[test]
    fn sin_uris_no_hay_rutas() {
        assert_eq!(resolve_uris(&[]), Vec::<PathBuf>::new());
    }

    /// Varias URIs llegan en el orden pedido: cada una es una pestaña y la
    /// última queda al frente.
    #[test]
    fn conserva_el_orden_de_las_uris() {
        let primera = temporal("orden-a");
        let segunda = temporal("orden-b");
        let uris = [
            format!("file://{}", segunda.to_str().unwrap()),
            format!("file://{}", primera.to_str().unwrap()),
        ];
        assert_eq!(resolve_uris(&uris), vec![segunda, primera]);
    }

    /// Los nombres con espacios llegan escapados en la URI y hay que
    /// deshacerlo, o la carpeta «no existe».
    #[test]
    fn deshace_el_escapado_de_la_uri() {
        let dir = temporal("con espacio");
        let uri = format!("file://{}", dir.to_str().unwrap().replace(' ', "%20"));
        assert_eq!(resolve_uris(&[uri]), vec![dir]);
    }

    /// Una URI que no es `file://` (un `https://`, un `smb://`) no se abre
    /// localmente.
    #[test]
    fn descarta_las_uris_remotas() {
        let remotas = [
            "https://example.com/a".to_string(),
            "smb://equipo/a".to_string(),
        ];
        assert_eq!(resolve_uris(&remotas), Vec::<PathBuf>::new());
    }

    /// Los nombres son contrato con terceros: el bus y la ruta los fija
    /// freedesktop, y el evento lo escucha `App.vue` por su nombre literal.
    #[test]
    fn los_nombres_del_contrato_no_cambian() {
        assert_eq!(BUS_NAME, "org.freedesktop.FileManager1");
        assert_eq!(OBJECT_PATH, "/org/freedesktop/FileManager1");
        assert_eq!(OPEN_PATHS_EVENT, "open-paths");
    }

    /// Lo que se emite es lo que el frontend recibe en `open-paths`.
    fn rutas_emitidas(paths: &[PathBuf]) -> Vec<String> {
        let app = tauri::test::mock_app();
        // El aviso ya no es broadcast: se dirige a una ventana. Con una `main`
        // presente, `route` resuelve a ella y le emite; se escucha en esa ventana,
        // no global, como hace el frontend webview-scoped.
        let window = tauri::WebviewWindowBuilder::new(&app, "main", tauri::WebviewUrl::default())
            .build()
            .unwrap();
        let recibido = Arc::new(Mutex::new(Vec::<String>::new()));
        let guardado = recibido.clone();
        window.listen(OPEN_PATHS_EVENT, move |evento| {
            guardado.lock().unwrap().push(evento.payload().to_string());
        });
        // El handshake de readiness: `route` sólo emite a una ventana que ya avisó
        // que su listener está montado. En producción lo hace el frontend al cargar;
        // acá se marca a mano para ejercitar la emisión.
        crate::window::mark_ready_and_drain("main");

        route(app.handle(), paths);

        // El evento del mock se entrega en el acto, en el mismo hilo.
        let recibido = recibido.lock().unwrap();
        recibido.clone()
    }

    #[test]
    fn route_emite_open_paths_con_todas_las_rutas() {
        let emitidos = rutas_emitidas(&[PathBuf::from("/a"), PathBuf::from("/b c")]);
        assert_eq!(emitidos, vec![r#"["/a","/b c"]"#.to_string()]);
    }

    /// Sin rutas no se levanta ventana ni se avisa: un `ShowFolders([])` no
    /// puede abrir una pestaña vacía.
    /// Llama a un método del bus, sin bus, sobre un `AppHandle` de mentira, con
    /// `uri`, y devuelve lo que salió por `open-paths`.
    fn por_el_bus(
        uri: String,
        metodo: impl Fn(&FileManager1<tauri::test::MockRuntime>, Vec<String>),
    ) -> Vec<String> {
        let app = tauri::test::mock_app();
        // Igual que `rutas_emitidas`: el aviso se dirige a la ventana `main`.
        let window = tauri::WebviewWindowBuilder::new(&app, "main", tauri::WebviewUrl::default())
            .build()
            .unwrap();
        let recibido = Arc::new(Mutex::new(Vec::<String>::new()));
        let guardado = recibido.clone();
        window.listen(OPEN_PATHS_EVENT, move |evento| {
            guardado.lock().unwrap().push(evento.payload().to_string());
        });
        crate::window::mark_ready_and_drain("main");
        let bus = FileManager1 {
            app: app.handle().clone(),
        };

        metodo(&bus, vec![uri]);

        let emitidos = recibido.lock().unwrap();
        emitidos.clone()
    }

    fn carpeta_con_archivo(nombre: &str) -> (PathBuf, String, String) {
        let dir = temporal(nombre);
        let archivo = dir.join("a.txt");
        std::fs::write(&archivo, b"").unwrap();
        let uri_dir = format!("file://{}", dir.to_str().unwrap());
        let uri_archivo = format!("file://{}", archivo.to_str().unwrap());
        (dir, uri_dir, uri_archivo)
    }

    fn json_de(dir: &Path) -> String {
        serde_json::to_string(&[dir.to_str().unwrap()]).unwrap()
    }

    #[test]
    fn show_folders_abre_la_carpeta() {
        let (dir, uri_dir, _) = carpeta_con_archivo("bus-folders");
        let emitidos = por_el_bus(uri_dir, |bus, uris| bus.show_folders(uris, String::new()));
        assert_eq!(emitidos, vec![json_de(&dir)]);
    }

    #[test]
    fn show_items_abre_la_carpeta_que_contiene_el_archivo() {
        let (dir, _, uri_archivo) = carpeta_con_archivo("bus-items");
        let emitidos = por_el_bus(uri_archivo, |bus, uris| bus.show_items(uris, String::new()));
        assert_eq!(emitidos, vec![json_de(&dir)]);
    }

    #[test]
    fn show_item_properties_abre_la_carpeta_que_contiene_el_archivo() {
        let (dir, _, uri_archivo) = carpeta_con_archivo("bus-props");
        let emitidos = por_el_bus(uri_archivo, |bus, uris| {
            bus.show_item_properties(uris, String::new())
        });
        assert_eq!(emitidos, vec![json_de(&dir)]);
    }

    /// Una URI que no se puede abrir no levanta la ventana ni emite.
    #[test]
    fn un_metodo_del_bus_con_una_uri_rota_no_emite() {
        let emitidos = por_el_bus("file:///no/existe/nada".into(), |bus, uris| {
            bus.show_folders(uris, String::new())
        });
        assert!(emitidos.is_empty());
    }

    #[test]
    fn route_sin_rutas_no_emite_nada() {
        assert!(rutas_emitidas(&[]).is_empty());
    }

    /// La ventana principal, si existe, se des-minimiza y se enfoca; y aun así
    /// el evento sale.
    #[test]
    fn route_con_la_ventana_principal_tambien_emite() {
        let app = tauri::test::mock_app();
        let window = tauri::WebviewWindowBuilder::new(&app, "main", tauri::WebviewUrl::default())
            .build()
            .unwrap();
        let recibido = Arc::new(Mutex::new(0));
        let contador = recibido.clone();
        window.listen(OPEN_PATHS_EVENT, move |_| {
            *contador.lock().unwrap() += 1;
        });
        crate::window::mark_ready_and_drain("main");

        route(app.handle(), &[PathBuf::from("/a")]);

        assert_eq!(*recibido.lock().unwrap(), 1);
    }

    /// Con varias ventanas el aviso es dirigido, no broadcast: sólo lo recibe la
    /// ventana elegida (sin ninguna enfocada, `main`), no las demás.
    #[test]
    fn route_dirige_el_aviso_a_una_sola_ventana_y_no_a_todas() {
        let app = tauri::test::mock_app();
        let crear = |label: &str| {
            tauri::WebviewWindowBuilder::new(&app, label, tauri::WebviewUrl::default())
                .build()
                .unwrap()
        };
        let principal = crear("main");
        let otra = crear("fm-prueba-dirigido");
        let recibidos_main = Arc::new(Mutex::new(0));
        let recibidos_otra = Arc::new(Mutex::new(0));
        let c1 = recibidos_main.clone();
        let c2 = recibidos_otra.clone();
        principal.listen(OPEN_PATHS_EVENT, move |_| *c1.lock().unwrap() += 1);
        otra.listen(OPEN_PATHS_EVENT, move |_| *c2.lock().unwrap() += 1);
        // La elegida (con `main` presente y sin foco, es `main`) tiene que estar
        // lista para que el aviso se emita en vez de encolarse.
        crate::window::mark_ready_and_drain("main");
        crate::window::mark_ready_and_drain("fm-prueba-dirigido");

        route(app.handle(), &[PathBuf::from("/a")]);

        assert_eq!(*recibidos_main.lock().unwrap(), 1, "la elegida lo recibe");
        assert_eq!(
            *recibidos_otra.lock().unwrap(),
            0,
            "las demás ventanas no reciben un aviso que no era para ellas"
        );
        assert_eq!(app.webview_windows().len(), 2, "no se abre ventana de más");
    }

    /// Sin ninguna ventana, `route` abre una y le siembra las rutas: las reclama
    /// con `take_pending_paths` al montarse, sin depender de una emisión que
    /// correría contra el montaje de su listener.
    #[test]
    fn route_sin_ninguna_ventana_abre_una_con_las_rutas_sembradas() {
        let app = tauri::test::mock_app();
        assert!(app.webview_windows().is_empty());

        route(app.handle(), &[PathBuf::from("/a"), PathBuf::from("/b")]);

        let ventanas = app.webview_windows();
        assert_eq!(ventanas.len(), 1, "se abre exactamente una ventana");
        let label = ventanas.keys().next().unwrap().clone();
        assert!(
            label.starts_with("fm-"),
            "la ventana nueva es fm-<n>: {label}"
        );
        assert_eq!(
            crate::window::take_pending_for(&label),
            vec!["/a".to_string(), "/b".to_string()]
        );
    }

    /// Sin `main` ni foco, el destino es alguna ventana que EXISTE: el aviso le
    /// llega a una sola de ellas y no se siembra una ventana de más.
    #[test]
    fn route_sin_principal_emite_a_una_ventana_viva_y_no_siembra_otra() {
        let app = tauri::test::mock_app();
        let recibidos: Vec<Arc<Mutex<u32>>> = (0..3).map(|_| Arc::new(Mutex::new(0))).collect();
        let ventanas: Vec<_> = (0..3)
            .map(|n| {
                tauri::WebviewWindowBuilder::new(
                    &app,
                    format!("fm-vivo-{n}"),
                    tauri::WebviewUrl::default(),
                )
                .build()
                .unwrap()
            })
            .collect();
        for (ventana, contador) in ventanas.iter().zip(&recibidos) {
            let contador = contador.clone();
            ventana.listen(OPEN_PATHS_EVENT, move |_| *contador.lock().unwrap() += 1);
            // Cualquiera de las tres puede ser la elegida: todas listas, así la que
            // toque emite.
            crate::window::mark_ready_and_drain(ventana.label());
        }

        route(app.handle(), &[PathBuf::from("/a")]);

        let total: u32 = recibidos.iter().map(|c| *c.lock().unwrap()).sum();
        assert_eq!(total, 1, "lo recibe exactamente una ventana viva");
        assert_eq!(app.webview_windows().len(), 3, "no se siembra otra ventana");
    }

    /// Lo que no existe no aporta ruta, y el resto sí: una URI rota no tira abajo
    /// las buenas.
    #[test]
    fn descarta_lo_que_no_se_puede_abrir() {
        let dir = temporal("mezcla");
        let buena = format!("file://{}", dir.to_str().unwrap());
        let mala = "file:///no/existe/nada".to_string();
        assert_eq!(resolve_uris(&[mala, buena]), vec![dir]);
    }

    #[test]
    fn resolve_live_target_salta_los_labels_muertos_y_devuelve_uno_vivo() {
        let app = tauri::test::mock_app();
        tauri::WebviewWindowBuilder::new(&app, "fm-vivo", tauri::WebviewUrl::default())
            .build()
            .unwrap();
        let mut candidatos = vec!["fm-vivo", "fm-muerto"];
        let elegido = resolve_live_target(
            || candidatos.pop().map(String::from),
            |label| app.get_webview_window(label),
        );

        assert_eq!(
            elegido.map(|w| w.label().to_string()).as_deref(),
            Some("fm-vivo")
        );
    }

    #[test]
    fn resolve_live_target_sin_ningun_vivo_da_none() {
        let mut candidatos = vec!["fm-a", "fm-b"];
        let elegido = resolve_live_target(
            || candidatos.pop().map(String::from),
            |_| None::<tauri::WebviewWindow<tauri::test::MockRuntime>>,
        );

        assert!(elegido.is_none());
    }

    /// Cada label elegido se consulta una sola vez y lo que se devuelve es el handle
    /// que esa consulta dio: no hay una segunda consulta por label que pueda
    /// encontrarlo ya cerrado.
    #[test]
    fn resolve_live_target_consulta_cada_label_una_vez_y_devuelve_ese_handle() {
        let app = tauri::test::mock_app();
        for label in ["fm-a", "fm-b"] {
            tauri::WebviewWindowBuilder::new(&app, label, tauri::WebviewUrl::default())
                .build()
                .unwrap();
        }
        let consultas = std::cell::RefCell::new(Vec::<String>::new());
        let mut candidatos = vec!["fm-b", "fm-a", "fm-muerto"];
        let elegido = resolve_live_target(
            || candidatos.pop().map(String::from),
            |label| {
                consultas.borrow_mut().push(label.to_string());
                app.get_webview_window(label)
            },
        );

        assert_eq!(elegido.unwrap().label(), "fm-a");
        assert_eq!(*consultas.borrow(), ["fm-muerto", "fm-a"]);
    }

    /// Una ventana viva que todavía no avisó que está lista: el pedido queda
    /// encolado para cuando avise y la reconfirmación de vida (rama `None` de
    /// `route`) no lo descarta. Label propio: el gate es estático y compartido, y
    /// otras pruebas dejan `main` marcada lista.
    #[test]
    fn route_a_una_ventana_viva_no_lista_encola_y_no_descarta() {
        let label = "fm-ruta-viva-3001";
        let app = tauri::test::mock_app();
        tauri::WebviewWindowBuilder::new(&app, label, tauri::WebviewUrl::default())
            .build()
            .unwrap();

        route(app.handle(), &[PathBuf::from("/a")]);

        assert_eq!(
            crate::window::mark_ready_and_drain(label),
            ["/a"],
            "lo encolado para una ventana viva se conserva hasta que avise"
        );
        crate::window::forget_route_gate(label);
    }
}
