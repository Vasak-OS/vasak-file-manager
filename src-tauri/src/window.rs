// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

//! Ventanas nuevas sobre el mismo backend (multiventana, issue #213).
//!
//! Variante B de la iniciativa de instancia-única/multiventana (.github#60): una
//! segunda invocación —o el botón «nueva ventana» del frontend— no levanta otro
//! proceso, abre otra `WebviewWindow` sobre este mismo backend. Cada ventana se
//! identifica por su label (`fm-<n>`), y el estado por ventana —el historial de
//! deshacer, los watchers de directorio, las rutas iniciales— se keya por él.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};

use once_cell::sync::Lazy;
use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// Numera las ventanas nuevas para darles un label único (`fm-<n>`). Arranca en 1
/// porque la ventana inicial ya es `main`.
static NEXT_WINDOW: AtomicU32 = AtomicU32::new(1);

/// Las rutas con las que abre una ventana recién creada, keyadas por su label.
///
/// Se siembran ANTES de construir la ventana y el frontend las reclama con
/// `take_pending_paths` cuando su propio listener ya está montado. Así no se
/// pierde el aviso de «abrí estas rutas» emitido antes de que el nuevo webview
/// registre su escucha de `open-paths`: es el mismo patrón `LaunchIntent` de
/// vasak-terminal, donde emitir a una ventana recién construida corre contra el
/// montaje de su frontend.
static PENDING_PATHS: Lazy<Mutex<HashMap<String, Vec<String>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

fn lock_pending() -> MutexGuard<'static, HashMap<String, Vec<String>>> {
    PENDING_PATHS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// El handshake de readiness para pedidos externos (bus / instancia única).
///
/// `route` puede elegir una ventana `fm-*` recién enfocada o recién creada cuyo
/// listener de `open-paths` todavía no está montado: se registra DESPUÉS de la
/// init del workspace. Si `route` emitiera ahí sin más, el aviso se perdería, y
/// `take_pending_paths` sólo trae las rutas sembradas al CREAR la ventana, no las
/// que llegan después. Con este gate, el backend retiene el pedido hasta que la
/// ventana avisa que su listener quedó montado (`window_ready_for_paths`) y recién
/// ahí se lo entrega, sin que la siembra inicial lo pise (son mapas aparte).
struct RouteGate {
    /// Ventanas cuyo listener de `open-paths` ya está montado.
    ready: HashSet<String>,
    /// Rutas externas que llegaron antes de que la ventana estuviera lista,
    /// esperando a que avise para drenarlas.
    queued: HashMap<String, Vec<String>>,
}

/// Techo de rutas encoladas por ventana no lista. Una ventana viva pero que nunca
/// avisa —su listener no montó, o un cliente del bus la martilla con pedidos antes
/// de que esté lista— haría crecer su cola sin fin en el backend compartido. Al
/// pasar el techo se descartan las más viejas (las últimas son la intención más
/// reciente de quien pide); es la presión de contra (backpressure) de la cola.
const MAX_QUEUED_PATHS: usize = 1024;

/// Encola `paths` en la cola de una ventana sin pasar `MAX_QUEUED_PATHS` rutas y,
/// sobre todo, sin que la cola retenga capacidad proporcional al lote entrante: un
/// `ShowFolders` enorme no debe dejar la cola con `len` acotado pero capacidad
/// gigante reservada, que es justo la memoria que se quiere acotar.
///
/// Si la suma excede el techo se descartan las más viejas (primero la cola vieja,
/// después el frente del lote), con constancia de cuántas —un descarte silencioso
/// escondería un cliente que inunda la cola—. Cuando el lote por sí solo llena el
/// techo, la cola se reconstruye con capacidad exacta en vez de extender sobre el
/// lote enorme, para no heredar su reserva.
fn push_bounded(queue: &mut Vec<String>, paths: Vec<String>) {
    let total = queue.len() + paths.len();
    if total <= MAX_QUEUED_PATHS {
        queue.extend(paths);
        return;
    }

    let descartadas = total - MAX_QUEUED_PATHS;
    if descartadas < queue.len() {
        // Alcanza con descartar las más viejas de la cola; el lote entra entero (y
        // es más chico que el techo, así que extender no desborda la reserva).
        queue.drain(0..descartadas);
        queue.extend(paths);
    } else {
        // El lote por sí solo llena o excede el techo: la cola vieja se va entera y
        // sólo sobreviven las últimas `MAX_QUEUED_PATHS` del lote. Se reconstruye
        // con capacidad exacta para no quedarse con la reserva del lote enorme.
        let del_lote = descartadas - queue.len();
        let mut acotada = Vec::with_capacity(MAX_QUEUED_PATHS);
        acotada.extend(paths.into_iter().skip(del_lote));
        *queue = acotada;
    }
    log::warn!(
        "[vasak-file-manager] cola de ruteo llena: se descartaron {descartadas} rutas \
         viejas (techo {MAX_QUEUED_PATHS})"
    );
}

static ROUTE_GATE: Lazy<Mutex<RouteGate>> = Lazy::new(|| {
    Mutex::new(RouteGate {
        ready: HashSet::new(),
        queued: HashMap::new(),
    })
});

fn lock_gate() -> MutexGuard<'static, RouteGate> {
    ROUTE_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Qué hacer con un pedido externo dirigido a `label`. `Some(paths)`: la ventana
/// ya está lista, emitir ahora. `None`: no lo está todavía, quedaron encoladas y se
/// entregan cuando avise. El chequeo y el encolado van bajo el mismo lock, así no
/// hay ventana entre comprobar que no está lista y encolar: si avisa en el medio,
/// o bien ya estaba `ready` (se emite) o bien el drenado posterior ve lo encolado.
pub(crate) fn route_paths_for(label: &str, paths: Vec<String>) -> Option<Vec<String>> {
    let mut gate = lock_gate();
    if gate.ready.contains(label) {
        Some(paths)
    } else {
        push_bounded(gate.queued.entry(label.to_string()).or_default(), paths);
        None
    }
}

/// La ventana avisa que su listener de `open-paths` quedó montado: se la marca
/// lista y se le entregan las rutas externas que llegaron mientras no lo estaba.
pub(crate) fn mark_ready_and_drain(label: &str) -> Vec<String> {
    let mut gate = lock_gate();
    gate.ready.insert(label.to_string());
    gate.queued.remove(label).unwrap_or_default()
}

/// Olvida el estado de readiness de una ventana cerrada. Los labels `fm-N` no se
/// reusan, pero no dejar basura evita que `ready` y `queued` crezcan sin fin.
pub(crate) fn forget_route_gate(label: &str) {
    let mut gate = lock_gate();
    gate.ready.remove(label);
    gate.queued.remove(label);
}

/// Tras encolar un pedido para una ventana que todavía no estaba lista, descarta lo
/// encolado si la ventana ya no está viva (`alive == false`).
///
/// La ventana elegida puede cerrarse justo entre que se la confirma viva y que el
/// pedido se encola: su handler de cierre llama `forget_route_gate` ANTES de que el
/// pedido entre en la cola, así que lo encolado quedaría bajo un label muerto que
/// ninguna ventana va a reclamar (`window_ready_for_paths` nunca llega) ni limpiar.
/// Reconfirmar la vida DESPUÉS de encolar lo detecta: si está muerta, se limpia.
///
/// `alive` se evalúa con el lock del gate ya liberado a propósito: consultar el
/// registro de ventanas de Tauri bajo este lock lo invertiría contra el handler de
/// cierre (que toma primero el de Tauri y después éste), y eso traba.
pub(crate) fn forget_if_dead(label: &str, alive: bool) {
    if !alive {
        forget_route_gate(label);
    }
}

/// La ventana reclama las rutas externas que llegaron antes de que su listener de
/// `open-paths` estuviera montado, y queda marcada lista para las siguientes (que
/// ya le llegan por emisión directa). La llama el frontend justo después de
/// registrar ese listener.
#[tauri::command]
pub fn window_ready_for_paths(window: WebviewWindow) -> Vec<String> {
    mark_ready_and_drain(window.label())
}

/// Le pone a una ventana el ícono de la aplicación, que `WebviewWindowBuilder` no
/// hereda de `tauri.conf.json`. Mejor esfuerzo: si el archivo no está o no se
/// puede leer, la ventana abre con el ícono por omisión.
pub fn apply_icon<R: Runtime>(window: &WebviewWindow<R>) {
    let icon_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("icons/icon.png");
    if icon_path.exists() {
        if let Ok(image) = tauri::image::Image::from_path(&icon_path) {
            let _ = window.set_icon(image);
        }
    }
}

/// Construye una ventana `fm-*` sembrando sus rutas pendientes antes de crearla.
///
/// Siembra primero y construye después para que la primera escucha del frontend
/// ya encuentre sus rutas con `take_pending_paths`. Si `build()` falla, limpia la
/// siembra: sin ventana no hay quién reclame esas rutas y quedarían colgadas
/// ocupando el label.
fn build_window<R: Runtime>(
    app: &AppHandle<R>,
    label: &str,
    paths: Vec<String>,
) -> Result<(), String> {
    if !paths.is_empty() {
        lock_pending().insert(label.to_string(), paths);
    }

    let construccion = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .title("Vasak File Manager")
        .inner_size(1280.0, 720.0)
        .min_inner_size(750.0, 500.0)
        .resizable(true)
        .decorations(false)
        .transparent(true)
        .build();

    match construccion {
        Ok(window) => {
            apply_icon(&window);
            Ok(())
        }
        Err(error) => {
            lock_pending().remove(label);
            let mensaje = format!("no se pudo abrir la ventana nueva: {error}");
            log::error!("[vasak-file-manager] {mensaje}");
            Err(mensaje)
        }
    }
}

/// Reserva un label `fm-<n>` nuevo con el contador global.
fn next_label() -> String {
    let n = NEXT_WINDOW.fetch_add(1, Ordering::SeqCst);
    format!("fm-{n}")
}

/// Abre una ventana nueva sobre este backend, opcionalmente mostrando `path`.
///
/// Genérico sobre el runtime para que `file_manager1::route` lo use bajo el mock
/// de Tauri; el comando `open_new_window` es una capa fina sobre esta función.
pub fn open_window_impl<R: Runtime>(
    app: &AppHandle<R>,
    path: Option<String>,
) -> Result<String, String> {
    open_window_with_paths(app, path.into_iter().collect())
}

/// Abre una ventana nueva sembrando varias rutas (ver `build_window`). La usa el
/// ruteo del bus/instancia única cuando no hay ninguna ventana a la que dirigir.
pub fn open_window_with_paths<R: Runtime>(
    app: &AppHandle<R>,
    paths: Vec<String>,
) -> Result<String, String> {
    let label = next_label();
    build_window(app, &label, paths)?;
    Ok(label)
}

/// Abre una ventana nueva sobre este backend. Si `path` viene, la ventana la
/// reclama con `take_pending_paths` al montarse. Devuelve el label de la ventana.
#[tauri::command]
pub fn open_new_window(app: AppHandle, path: Option<String>) -> Result<String, String> {
    open_window_impl(&app, path)
}

/// Saca y devuelve las rutas iniciales de la ventana que invoca. Vacío si no se
/// sembró ninguna (una ventana abierta sin ruta, o una segunda llamada).
#[tauri::command]
pub fn take_pending_paths(window: WebviewWindow) -> Vec<String> {
    take_pending_for(window.label())
}

/// Saca las rutas sembradas para un label. Sin `WebviewWindow` para probarlo.
pub(crate) fn take_pending_for(label: &str) -> Vec<String> {
    lock_pending().remove(label).unwrap_or_default()
}

/// A qué ventana dirigir una ruta entrante, por su label: la que tiene el foco,
/// si no `main`, si no la primera que exista, si no `None` (no hay ninguna).
///
/// Depende sólo del `AppHandle`, así que se puede ejercitar con un mock sin tocar
/// el disco ni el bus.
pub fn pick_target_window<R: Runtime>(app: &AppHandle<R>) -> Option<String> {
    let windows = app.webview_windows();

    // La enfocada primero: es la que la persona está mirando.
    if let Some((label, _)) = windows
        .iter()
        .find(|(_, window)| window.is_focused().unwrap_or(false))
    {
        return Some(label.clone());
    }

    if windows.contains_key("main") {
        return Some("main".to_string());
    }

    windows.keys().next().cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::test::{mock_app, MockRuntime};

    fn ventana(app: &tauri::App<MockRuntime>, label: &str) -> WebviewWindow<MockRuntime> {
        WebviewWindowBuilder::new(app, label, WebviewUrl::default())
            .build()
            .unwrap()
    }

    #[test]
    fn sin_ninguna_ventana_no_hay_a_quien_dirigir_la_ruta() {
        let app = mock_app();
        assert_eq!(pick_target_window(app.handle()), None);
    }

    #[test]
    fn sin_ventana_enfocada_se_prefiere_la_principal() {
        let app = mock_app();
        // Muchas `fm-*` alrededor: el orden del mapa de ventanas no está fijado, y
        // sin la preferencia por `main` la elegida sería una cualquiera de ellas.
        for n in 7010..7020 {
            ventana(&app, &format!("fm-{n}"));
        }
        ventana(&app, "main");

        assert_eq!(pick_target_window(app.handle()).as_deref(), Some("main"));
    }

    #[test]
    fn sin_principal_ni_foco_se_elige_alguna_ventana_que_exista() {
        let app = mock_app();
        ventana(&app, "fm-7003");

        assert_eq!(pick_target_window(app.handle()).as_deref(), Some("fm-7003"));
    }

    #[test]
    fn las_rutas_sembradas_se_reclaman_una_sola_vez_y_por_ventana() {
        lock_pending().insert("fm-7005".into(), vec!["/a".into(), "/b".into()]);
        lock_pending().insert("fm-7006".into(), vec!["/c".into()]);

        assert_eq!(take_pending_for("fm-7005"), ["/a", "/b"]);
        assert!(
            take_pending_for("fm-7005").is_empty(),
            "una segunda llamada no repite la siembra"
        );
        assert_eq!(
            take_pending_for("fm-7006"),
            ["/c"],
            "reclamar una ventana no toca las rutas de otra"
        );
    }

    #[test]
    fn abrir_una_ventana_con_ruta_la_siembra_bajo_su_label() {
        let app = mock_app();

        let label = open_window_impl(app.handle(), Some("/carpeta".into())).unwrap();

        assert!(label.starts_with("fm-"));
        assert!(app.get_webview_window(&label).is_some());
        assert_eq!(take_pending_for(&label), ["/carpeta"]);
    }

    #[test]
    fn abrir_ventanas_sin_ruta_da_labels_distintos_y_no_siembra() {
        let app = mock_app();

        let primera = open_window_impl(app.handle(), None).unwrap();
        let segunda = open_window_impl(app.handle(), None).unwrap();

        assert_ne!(primera, segunda, "cada ventana tiene su propio label");
        assert!(take_pending_for(&primera).is_empty());
        assert!(take_pending_for(&segunda).is_empty());
    }

    #[test]
    fn una_ventana_no_lista_encola_las_rutas_y_las_entrega_al_avisar() {
        let label = "fm-ready-1001";

        assert_eq!(route_paths_for(label, vec!["/a".into()]), None);
        assert_eq!(route_paths_for(label, vec!["/b".into(), "/c".into()]), None);

        assert_eq!(mark_ready_and_drain(label), ["/a", "/b", "/c"]);
        assert!(
            mark_ready_and_drain(label).is_empty(),
            "lo entregado no se entrega dos veces"
        );
        forget_route_gate(label);
    }

    #[test]
    fn una_ventana_lista_recibe_las_rutas_directo_y_no_se_encolan() {
        let label = "fm-ready-1002";
        assert!(mark_ready_and_drain(label).is_empty());

        assert_eq!(
            route_paths_for(label, vec!["/x".into()]),
            Some(vec!["/x".to_string()])
        );
        assert!(
            mark_ready_and_drain(label).is_empty(),
            "una ventana lista no acumula nada"
        );
        forget_route_gate(label);
    }

    #[test]
    fn olvidar_la_ventana_borra_lo_listo_y_lo_encolado() {
        let label = "fm-ready-1003";
        assert_eq!(route_paths_for(label, vec!["/viejo".into()]), None);
        forget_route_gate(label);
        assert!(
            mark_ready_and_drain(label).is_empty(),
            "lo encolado se descartó al olvidar"
        );
        forget_route_gate(label);

        // Tras olvidar, deja de estar lista: vuelve a encolar en vez de emitir.
        assert_eq!(route_paths_for(label, vec!["/nuevo".into()]), None);
        assert_eq!(mark_ready_and_drain(label), ["/nuevo"]);
        forget_route_gate(label);
    }

    #[test]
    fn la_readiness_de_una_ventana_no_afecta_a_otra() {
        let lista = "fm-ready-1004";
        let otra = "fm-ready-1005";
        mark_ready_and_drain(lista);

        assert_eq!(route_paths_for(otra, vec!["/p".into()]), None);
        assert_eq!(mark_ready_and_drain(otra), ["/p"]);
        forget_route_gate(lista);
        forget_route_gate(otra);
    }

    #[test]
    fn la_cola_de_una_ventana_no_lista_no_pasa_del_techo_y_descarta_las_viejas() {
        let label = "fm-cota-2001";
        let de_mas = 50;
        for n in 0..(MAX_QUEUED_PATHS + de_mas) {
            assert_eq!(route_paths_for(label, vec![format!("/{n}")]), None);
        }

        let drenadas = mark_ready_and_drain(label);

        assert_eq!(drenadas.len(), MAX_QUEUED_PATHS, "la cola quedó acotada");
        assert_eq!(
            drenadas.first().map(String::as_str),
            Some(format!("/{de_mas}").as_str()),
            "se descartaron las más viejas del frente"
        );
        assert_eq!(
            drenadas.last().map(String::as_str),
            Some(format!("/{}", MAX_QUEUED_PATHS + de_mas - 1).as_str()),
            "la más reciente se conserva"
        );
        forget_route_gate(label);
    }

    #[test]
    fn un_solo_pedido_mayor_que_el_techo_tambien_queda_acotado() {
        let label = "fm-cota-2002";
        let lote: Vec<String> = (0..MAX_QUEUED_PATHS + 10)
            .map(|n| format!("/{n}"))
            .collect();

        assert_eq!(route_paths_for(label, lote), None);

        let drenadas = mark_ready_and_drain(label);
        assert_eq!(drenadas.len(), MAX_QUEUED_PATHS);
        assert_eq!(drenadas.first().map(String::as_str), Some("/10"));
        forget_route_gate(label);
    }

    #[test]
    fn por_debajo_del_techo_no_se_descarta_nada() {
        let label = "fm-cota-2003";
        let lote: Vec<String> = (0..MAX_QUEUED_PATHS).map(|n| format!("/{n}")).collect();

        assert_eq!(route_paths_for(label, lote.clone()), None);

        assert_eq!(mark_ready_and_drain(label), lote);
        forget_route_gate(label);
    }

    #[test]
    fn lo_encolado_bajo_una_ventana_ya_cerrada_se_limpia() {
        let label = "fm-cota-2004";
        assert_eq!(route_paths_for(label, vec!["/huerfana".into()]), None);

        forget_if_dead(label, false);

        assert!(
            mark_ready_and_drain(label).is_empty(),
            "la entrada del label muerto no quedó huérfana"
        );
        forget_route_gate(label);
    }

    #[test]
    fn lo_encolado_bajo_una_ventana_viva_se_conserva() {
        let label = "fm-cota-2005";
        assert_eq!(route_paths_for(label, vec!["/viva".into()]), None);

        forget_if_dead(label, true);

        assert_eq!(mark_ready_and_drain(label), ["/viva"]);
        forget_route_gate(label);
    }

    #[test]
    fn la_cola_no_retiene_la_capacidad_de_un_lote_enorme() {
        let mut cola: Vec<String> = Vec::new();

        push_bounded(
            &mut cola,
            (0..MAX_QUEUED_PATHS * 4).map(|n| n.to_string()).collect(),
        );

        assert_eq!(cola.len(), MAX_QUEUED_PATHS);
        assert!(
            cola.capacity() <= MAX_QUEUED_PATHS,
            "la cola no retiene la reserva del lote enorme (capacidad {})",
            cola.capacity()
        );
    }
}
