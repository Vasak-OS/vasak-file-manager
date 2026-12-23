//! Guardas de la multiventana sobre un solo backend (issue #213, variante B de
//! .github#60).
//!
//! No levantan Tauri ni un display: leen el fuente y las capabilities y verifican
//! que el cableado que hace que haya varias ventanas sobre un mismo backend siga
//! en su sitio. La semántica (pilas de deshacer por ventana, watchers por label,
//! elección de la ventana destino) se prueba con pruebas unitarias dentro del
//! crate, donde los módulos son visibles.

use std::fs;
use std::path::PathBuf;

fn read_source(relative: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative);
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("no se pudo leer {relative}: {err}"))
}

/// El cuerpo de la función que empieza en `firma`, hasta la siguiente función de
/// primer nivel.
fn cuerpo_de<'a>(fuente: &'a str, firma: &str) -> &'a str {
    let inicio = fuente
        .find(firma)
        .unwrap_or_else(|| panic!("no se encontró `{firma}`"));
    let resto = &fuente[inicio..];
    let fin = resto[firma.len()..]
        .find("\n}\n")
        .map(|i| i + firma.len())
        .unwrap_or(resto.len());
    &resto[..fin]
}

fn ventanas_de(capability: &str) -> Vec<String> {
    let json: serde_json::Value =
        serde_json::from_str(&read_source(&format!("capabilities/{capability}")))
            .unwrap_or_else(|err| panic!("{capability} no es JSON: {err}"));
    json["windows"]
        .as_array()
        .unwrap_or_else(|| panic!("{capability} no tiene `windows`"))
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn las_ventanas_nuevas_tienen_los_mismos_permisos_que_la_principal() {
    let ventanas = ventanas_de("default.json");

    assert!(ventanas.contains(&"main".to_string()));
    assert!(
        ventanas.contains(&"fm-*".to_string()),
        "sin `fm-*` en la capability las ventanas nuevas no pueden invocar ningún comando"
    );
}

#[test]
fn la_ventana_del_menu_contextual_no_hereda_los_permisos_de_las_fm() {
    let ventanas = ventanas_de("context-menu.json");

    assert!(
        !ventanas.iter().any(|v| v.starts_with("fm-")),
        "el menú contextual lo dibuja el plugin y no debe poder abrir rutas: {ventanas:?}"
    );
}

#[test]
fn cerrar_una_ventana_detiene_sus_watchers_sin_cerrar_el_backend() {
    let lib = read_source("src/lib.rs");

    let manejador = lib
        .find(".on_window_event(")
        .expect("falta el manejador `on_window_event`");
    let resto = &lib[manejador..];
    assert!(
        resto.contains("WindowEvent::Destroyed"),
        "el cierre se atiende en `Destroyed`"
    );
    assert!(
        resto.contains("stop_watchers_for_window(window.label())"),
        "al destruirse una ventana se detienen los watchers de ESA ventana (por label)"
    );
}

#[test]
fn los_comandos_de_ventana_estan_registrados() {
    let lib = read_source("src/lib.rs");

    assert!(lib.contains("window::open_new_window"));
    assert!(lib.contains("window::take_pending_paths"));
}

#[test]
fn la_segunda_invocacion_se_rutea_a_una_ventana_y_no_abre_otro_proceso() {
    let lib = read_source("src/lib.rs");

    let registro = lib
        .find("tauri_plugin_single_instance::init(")
        .expect("falta la instancia única");
    let callback = &lib[registro..];
    let fin = callback.find("}))").unwrap_or(callback.len().min(600));
    assert!(
        callback[..fin].contains("file_manager1::route("),
        "el callback de instancia única entrega las rutas a `route`, que dirige a una ventana"
    );
}

#[test]
fn route_dirige_el_aviso_a_la_ventana_elegida_y_no_hace_broadcast() {
    let fuente = read_source("src/file_manager1.rs");
    let route = cuerpo_de(&fuente, "pub fn route<");

    assert!(
        route.contains("pick_target_window") && route.contains("resolve_live_target"),
        "route elige la ventana destino y confirma que sigue viva"
    );
    assert!(
        route.contains("emit_to(window.label(), OPEN_PATHS_EVENT"),
        "el aviso se dirige con emit_to al handle de la ventana elegida"
    );
    assert!(
        !route.contains("app.emit(OPEN_PATHS_EVENT"),
        "un broadcast abriría la ruta en todas las ventanas"
    );
    assert!(
        route.contains("open_window_with_paths"),
        "sin ventanas, route abre una sembrándole las rutas"
    );
}

#[test]
fn los_watchers_estan_keyados_por_ventana_y_avisan_solo_a_su_dueña() {
    let fuente = read_source("src/dir_watcher.rs");

    assert!(
        fuente.contains("HashMap<(String, String), WatcherHandle>"),
        "ACTIVE_WATCHERS se keya por (label, ruta)"
    );
    assert!(
        fuente.contains("emit_to(&label_for_thread, \"dir-change\""),
        "`dir-change` se dirige a la ventana dueña del watcher"
    );
    assert!(
        !fuente.contains("app_handle.emit(\"dir-change\""),
        "`dir-change` no puede ser broadcast"
    );
}

#[test]
fn las_pilas_de_deshacer_son_por_ventana() {
    let fuente = read_source("src/undo.rs");

    assert!(fuente.contains("UNDO_STACKS"));
    assert!(fuente.contains("REDO_STACKS"));
    assert!(
        !fuente.contains("static UNDO_STACK:") && !fuente.contains("static REDO_STACK:"),
        "no vuelve la pila global única"
    );
    for comando in [
        "pub fn undo_last_operation(window: tauri::WebviewWindow)",
        "pub fn redo_last_operation(window: tauri::WebviewWindow)",
        "pub fn get_undo_info(window: tauri::WebviewWindow)",
        "pub fn get_redo_info(window: tauri::WebviewWindow)",
        "pub fn clear_undo_history(window: tauri::WebviewWindow)",
    ] {
        assert!(fuente.contains(comando), "falta `{comando}`");
    }
}
