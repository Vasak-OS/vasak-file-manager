// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

use crate::utils::normalize_path;
use notify::{event::ModifyKind, Config, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use once_cell::sync::Lazy;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewWindow};

/// El registro de watchers y el conjunto de ventanas ya cerradas, **bajo un solo
/// lock**.
///
/// Con varias ventanas sobre un mismo backend, dos ventanas pueden mirar la misma
/// carpeta a la vez: la clave lleva el label para que cada una tenga el suyo y
/// cerrar una ventana no deje sin aviso a la otra. El aviso `dir-change` se dirige
/// con `emit_to` sólo a la ventana dueña del watcher.
///
/// Cerrar una ventana (`stop_watchers_for_window`) puede correr contra un
/// `watch_directory` suyo todavía en vuelo. Si la marca de cierre viviera en otro
/// lock —o fuera un chequeo de existencia aparte—, el registro podría recibir, justo
/// después de la limpieza, un watcher para una ventana ya cerrada, que quedaría
/// colgado. Por eso la marca de cierre y el registro comparten este `Mutex`: cerrar
/// marca el label e insertar lo rechaza si está marcado, todo bajo el mismo lock.
struct WatcherRegistry {
    /// Watchers activos, keyados por `(label de la ventana, ruta normalizada)`.
    watchers: HashMap<(String, String), WatcherHandle>,
    /// Labels de ventanas ya cerradas. Sólo crece: los labels `fm-N` no se reusan,
    /// así que el conjunto queda acotado a las ventanas cerradas de la sesión.
    closed: HashSet<String>,
}

static ACTIVE_WATCHERS: Lazy<Mutex<WatcherRegistry>> = Lazy::new(|| {
    Mutex::new(WatcherRegistry {
        watchers: HashMap::new(),
        closed: HashSet::new(),
    })
});

struct WatcherHandle {
    stop_signal: Arc<Mutex<bool>>,
}

/// Reserva el slot de un watcher bajo el lock que el caller ya tiene tomado (recibe
/// `&mut WatcherRegistry`). Devuelve `true` si insertó el handle —hay que arrancar el
/// hilo del watcher— y `false`, sin insertar, cuando no corresponde registrar:
///
/// - la ventana (`key.0`) ya está marcada cerrada: su `stop_watchers_for_window` ya
///   pasó y nadie detendría este watcher, que quedaría colgado;
/// - ya hay un watcher para esa misma `(ventana, ruta)`: idempotente, dos llamadas
///   concurrentes no arrancan dos hilos.
///
/// El chequeo de `closed` y la inserción van juntos, bajo el único lock del registro:
/// así no hay ventana entre comprobar el cierre e insertar.
fn try_register(
    registry: &mut WatcherRegistry,
    key: (String, String),
    handle: WatcherHandle,
) -> bool {
    if registry.closed.contains(&key.0) {
        return false;
    }
    if registry.watchers.contains_key(&key) {
        return false;
    }
    registry.watchers.insert(key, handle);
    true
}

/// Quita del registro la entrada de este watcher sólo si sigue siendo la suya:
/// compara por identidad de `Arc` la señal de parada guardada contra la de este
/// hilo. Si la ventana des-vigiló y re-vigiló la misma ruta antes de que este hilo
/// saliera, la entrada bajo esa clave ya es la del reemplazo (otra `Arc`): borrarla
/// lo dejaría corriendo sin registro —`unwatch_directory` y el cierre de ventana no
/// lo encontrarían, las invalidaciones de ancestro lo saltarían y otro `watch`
/// podría arrancar un watcher duplicado—. Pura, para probar sin montar el hilo.
fn remove_if_owned(
    registry: &mut WatcherRegistry,
    key: &(String, String),
    own_stop_signal: &Arc<Mutex<bool>>,
) {
    let is_own = registry
        .watchers
        .get(key)
        .is_some_and(|handle| Arc::ptr_eq(&handle.stop_signal, own_stop_signal));
    if is_own {
        registry.watchers.remove(key);
    }
}

fn is_relevant_event(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(_)
    )
}

fn event_kind_to_string(kind: &EventKind) -> &'static str {
    match kind {
        EventKind::Create(_) => "create",
        EventKind::Remove(_) => "remove",
        EventKind::Modify(ModifyKind::Name(_)) => "rename",
        EventKind::Modify(ModifyKind::Data(_)) => "modify",
        _ => "change",
    }
}

/// Un cambio que puede invalidar una ruta vigilada por otra ventana: renombrar o
/// borrar un ancestro deja a esa ventana apuntando a una ruta que ya no existe.
/// Crear o modificar un ancestro no saca de lugar a un descendiente, así que no
/// hace falta invalidar a nadie.
fn invalidates_descendants(kind: &str) -> bool {
    matches!(kind, "rename" | "remove")
}

/// Un evento que se posterga por el debounce no puede perder su ancestro: si
/// invalida descendientes, se acumula en `pending` para el aviso diferido.
fn queue_ancestors_while_pending(pending: &mut Vec<String>, changed: Vec<String>, kind: &str) {
    if invalidates_descendants(kind) {
        pending.extend(changed);
    }
}

/// Al salir del loop del watcher —parada pedida o canal cerrado— hay que vaciar
/// los ancestros que hubieran quedado encolados por un rename diferido: el buffer
/// es local del hilo y se perdería, dejando a la ventana descendiente en una ruta
/// que ya no existe. Separado del cuerpo del hilo para poder probar el drenaje de
/// salida sin montar el watcher real.
fn flush_pending_ancestors_on_exit<R: Runtime>(
    app: &AppHandle<R>,
    pending: &[String],
    owner_label: &str,
) {
    if !pending.is_empty() {
        notify_descendant_windows(app, pending, owner_label);
    }
}

/// En una emisión inmediata, combina los ancestros ya acumulados con los del
/// evento actual y devuelve la lista completa a avisar, dejando `pending` vacío.
/// Drenar acá es clave: si no, un evento que dispara la emisión sin invalidar
/// descendientes (p. ej. un modify) limpiaría `pending_emit` y el timeout ya no
/// volvería a drenar la cola, perdiendo un rename de ancestro encolado y dejando
/// a la ventana descendiente en una ruta que ya no existe.
fn drain_ancestors_on_emit(
    pending: &mut Vec<String>,
    changed: Vec<String>,
    kind: &str,
) -> Vec<String> {
    if invalidates_descendants(kind) {
        pending.extend(changed);
    }
    std::mem::take(pending)
}

/// `true` si `watched` cuelga por debajo de `ancestor` (descendiente **estricto**:
/// no la misma ruta). Normaliza la barra final —el path vigilado llega con `/`
/// final desde el frontend y el del evento sin ella desde el sistema de archivos—
/// y exige que el siguiente carácter tras el ancestro sea un separador, para que
/// `/work/parentX` no cuente como descendiente de `/work/parent`.
fn is_strict_descendant(watched: &str, ancestor: &str) -> bool {
    let watched = watched.trim_end_matches('/');
    let ancestor = ancestor.trim_end_matches('/');
    if ancestor.is_empty() || watched.len() <= ancestor.len() {
        return false;
    }
    watched.starts_with(ancestor) && watched.as_bytes()[ancestor.len()] == b'/'
}

/// Las ventanas —distintas de la dueña del watcher— cuyo path vigilado es
/// descendiente estricto de alguno de los ancestros cambiados. Pura, para probar
/// la selección sin un `AppHandle` ni ventanas de por medio. Devuelve pares
/// `(label, ancestro)`: el ancestro va como `watchedPath` del aviso, que por ser
/// prefijo estricto nunca coincide con el path propio de la ventana destino, así
/// que su listener cae en la rama de `validateCurrentPath` (revalidar), no en la
/// de refrescar la carpeta propia.
fn affected_descendant_windows(
    registry: &WatcherRegistry,
    ancestors: &[String],
    owner_label: &str,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (label, watched) in registry.watchers.keys() {
        if label == owner_label {
            continue;
        }
        if let Some(ancestor) = ancestors
            .iter()
            .find(|ancestor| is_strict_descendant(watched, ancestor))
        {
            let entry = (label.clone(), ancestor.clone());
            if !out.contains(&entry) {
                out.push(entry);
            }
        }
    }
    out
}

/// Avisa a las ventanas cuyo path cuelga de un ancestro renombrado o borrado para
/// que revaliden. Con la entrega de `dir-change` dirigida sólo a la ventana dueña
/// del watcher, el watcher **no recursivo** de una ventana que mira un descendiente
/// no se entera del cambio del ancestro y se queda mostrando una ruta inexistente
/// (antes, con el broadcast, recibía el evento de la otra y revalidaba). Esta es la
/// invalidación aparte que lo repone, sin volver al broadcast.
fn notify_descendant_windows<R: Runtime>(
    app: &AppHandle<R>,
    ancestors: &[String],
    owner_label: &str,
) {
    if ancestors.is_empty() {
        return;
    }

    let affected = {
        let registry = ACTIVE_WATCHERS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        affected_descendant_windows(&registry, ancestors, owner_label)
    };

    for (label, ancestor) in affected {
        let payload = serde_json::json!({
            "watchedPath": ancestor,
            "changedPath": "",
            "kind": "ancestor-change",
        });

        if let Err(err) = app.emit_to(&label, "dir-change", payload) {
            log::error!("Failed to emit ancestor dir-change to {}: {}", label, err);
        }
    }
}

#[tauri::command]
pub async fn watch_directory(window: WebviewWindow, path: String) -> Result<(), String> {
    let label = window.label().to_string();
    let app = window.app_handle().clone();
    let normalized_path = normalize_path(&path);
    let watch_path = PathBuf::from(&path);

    if !watch_path.exists() {
        return Err(format!("Path does not exist: {}", path));
    }

    if !watch_path.is_dir() {
        return Err(format!("Path is not a directory: {}", path));
    }

    let stop_signal = Arc::new(Mutex::new(false));
    let stop_signal_clone = Arc::clone(&stop_signal);

    // La clave lleva el label de la ventana: dos ventanas pueden mirar la misma
    // carpeta sin pisarse.
    let key = (label.clone(), normalized_path.clone());

    // Reserve the slot atomically: hold the lock while checking AND inserting so
    // two concurrent calls for the same window+path can't both spawn a watcher
    // thread (the second insert used to orphan the first thread's stop signal).
    {
        let mut registry = ACTIVE_WATCHERS.lock().map_err(|err| err.to_string())?;
        // Reservar el slot bajo el lock. Si no se registró (ventana ya cerrada, o ya
        // había un watcher para esta misma ventana+ruta), no se arranca el hilo.
        if !try_register(&mut registry, key.clone(), WatcherHandle { stop_signal }) {
            return Ok(());
        }
    }

    let app_handle = app.clone();
    let path_for_thread = normalized_path.clone();
    let label_for_thread = label.clone();
    let key_for_thread = key.clone();

    thread::spawn(move || {
        let (tx, rx) = std::sync::mpsc::channel();

        let watcher_result = RecommendedWatcher::new(
            move |res: Result<notify::Event, notify::Error>| {
                if let Ok(event) = res {
                    let _ = tx.send(event);
                }
            },
            Config::default().with_poll_interval(Duration::from_secs(1)),
        );

        let mut watcher = match watcher_result {
            Ok(watcher) => watcher,
            Err(err) => {
                log::error!("Failed to create watcher for {}: {}", path_for_thread, err);
                if let Ok(mut registry) = ACTIVE_WATCHERS.lock() {
                    remove_if_owned(&mut registry, &key_for_thread, &stop_signal_clone);
                }
                return;
            }
        };

        if let Err(err) = watcher.watch(&watch_path, RecursiveMode::NonRecursive) {
            log::error!("Failed to watch {}: {}", path_for_thread, err);
            if let Ok(mut registry) = ACTIVE_WATCHERS.lock() {
                remove_if_owned(&mut registry, &key_for_thread, &stop_signal_clone);
            }
            return;
        }

        log::info!("Started watching directory: {}", path_for_thread);

        let debounce_duration = Duration::from_millis(300);
        let mut last_emit_time: Option<Instant> = None;
        let mut pending_emit = false;
        // Ancestros renombrados/borrados cuyos eventos el debounce descartó: al
        // emitir el aviso diferido se usan para invalidar a las ventanas que miran
        // un descendiente, que de otro modo perderían el cambio de ancestro.
        let mut pending_ancestors: Vec<String> = Vec::new();

        loop {
            {
                let should_stop = stop_signal_clone
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                if *should_stop {
                    log::info!("Stopping watcher for: {}", path_for_thread);
                    break;
                }
            }

            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(event) => {
                    if !is_relevant_event(&event.kind) {
                        continue;
                    }

                    let now = Instant::now();
                    let kind = event_kind_to_string(&event.kind);
                    // Todas las rutas del evento, no sólo la primera: un rename trae
                    // el origen y el destino, y el ancestro a invalidar puede ser
                    // cualquiera de los dos (la ventana descendiente cuelga del
                    // nombre viejo).
                    let changed_paths: Vec<String> = event
                        .paths
                        .iter()
                        .map(|path| normalize_path(&path.to_string_lossy()))
                        .filter(|path| !path.is_empty())
                        .collect();
                    let changed_path = changed_paths.first().cloned().unwrap_or_default();
                    let should_emit = match last_emit_time {
                        Some(last_time) => now.duration_since(last_time) >= debounce_duration,
                        None => true,
                    };

                    if should_emit {
                        let payload = serde_json::json!({
                            "watchedPath": path_for_thread.clone(),
                            "changedPath": changed_path,
                            "kind": kind,
                        });

                        if let Err(err) =
                            app_handle.emit_to(&label_for_thread, "dir-change", payload)
                        {
                            log::error!("Failed to emit dir-change event: {}", err);
                        }

                        // Drena los ancestros acumulados junto con los del evento
                        // actual y los avisa de una vez (ver `drain_ancestors_on_emit`).
                        let to_notify =
                            drain_ancestors_on_emit(&mut pending_ancestors, changed_paths, kind);
                        if !to_notify.is_empty() {
                            notify_descendant_windows(&app_handle, &to_notify, &label_for_thread);
                        }

                        last_emit_time = Some(now);
                        pending_emit = false;
                    } else {
                        pending_emit = true;
                        queue_ancestors_while_pending(&mut pending_ancestors, changed_paths, kind);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if pending_emit {
                        if let Some(last_time) = last_emit_time {
                            if Instant::now().duration_since(last_time) >= debounce_duration {
                                let payload = serde_json::json!({
                                    "watchedPath": path_for_thread.clone(),
                                    "changedPath": "",
                                    "kind": "change",
                                });

                                if let Err(err) =
                                    app_handle.emit_to(&label_for_thread, "dir-change", payload)
                                {
                                    log::error!("Failed to emit dir-change event: {}", err);
                                }

                                if !pending_ancestors.is_empty() {
                                    notify_descendant_windows(
                                        &app_handle,
                                        &pending_ancestors,
                                        &label_for_thread,
                                    );
                                    pending_ancestors.clear();
                                }

                                last_emit_time = Some(Instant::now());
                                pending_emit = false;
                            }
                        }
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    log::info!("Watcher channel disconnected for: {}", path_for_thread);
                    break;
                }
            }
        }

        flush_pending_ancestors_on_exit(&app_handle, &pending_ancestors, &label_for_thread);

        if let Ok(mut registry) = ACTIVE_WATCHERS.lock() {
            remove_if_owned(&mut registry, &key_for_thread, &stop_signal_clone);
        }
    });

    Ok(())
}

#[tauri::command]
pub async fn unwatch_directory(window: WebviewWindow, path: String) -> Result<(), String> {
    let label = window.label().to_string();
    let normalized_path = normalize_path(&path);
    let key = (label, normalized_path.clone());

    let mut registry = ACTIVE_WATCHERS.lock().map_err(|err| err.to_string())?;

    if let Some(handle) = registry.watchers.remove(&key) {
        let mut should_stop = handle
            .stop_signal
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        *should_stop = true;
        log::info!("Signaled watcher to stop for: {}", normalized_path);
    }

    Ok(())
}

#[tauri::command]
pub fn get_watched_directories(window: WebviewWindow) -> Result<Vec<String>, String> {
    watched_directories_for(window.label())
}

/// Las carpetas que mira una ventana, sin las de las demás. Sin `WebviewWindow`
/// para probarlo.
fn watched_directories_for(label: &str) -> Result<Vec<String>, String> {
    let registry = ACTIVE_WATCHERS.lock().map_err(|err| err.to_string())?;
    Ok(registry
        .watchers
        .keys()
        .filter(|(watcher_label, _)| watcher_label == label)
        .map(|(_, path)| path.clone())
        .collect())
}

/// Detiene y descarta todos los watchers de una ventana. Lo llama el manejador de
/// `WindowEvent::Destroyed`: al cerrarse una ventana sus watchers tienen que
/// parar, sin tocar los de las demás ventanas —el backend sobrevive a la ventana—.
pub fn stop_watchers_for_window(label: &str) {
    let mut registry = ACTIVE_WATCHERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    // Marcar la ventana como cerrada ANTES de soltar el lock: un `watch_directory`
    // suyo todavía en vuelo que tome el lock después verá la marca y no registrará un
    // watcher huérfano. Bajo el mismo lock que el registro, no hay carrera entre
    // marcar y limpiar.
    registry.closed.insert(label.to_string());

    let keys: Vec<(String, String)> = registry
        .watchers
        .keys()
        .filter(|(watcher_label, _)| watcher_label == label)
        .cloned()
        .collect();

    for key in keys {
        if let Some(handle) = registry.watchers.remove(&key) {
            let mut should_stop = handle
                .stop_signal
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            *should_stop = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handle() -> (WatcherHandle, Arc<Mutex<bool>>) {
        let senal = Arc::new(Mutex::new(false));
        (
            WatcherHandle {
                stop_signal: Arc::clone(&senal),
            },
            senal,
        )
    }

    fn registrar(label: &str, ruta: &str) -> Arc<Mutex<bool>> {
        let (h, senal) = handle();
        ACTIVE_WATCHERS
            .lock()
            .unwrap()
            .watchers
            .insert((label.to_string(), ruta.to_string()), h);
        senal
    }

    fn restan(label: &str) -> Vec<String> {
        let mut rutas = watched_directories_for(label).unwrap();
        rutas.sort();
        rutas
    }

    #[test]
    fn cerrar_una_ventana_baja_sus_watchers_y_deja_vivos_los_de_las_otras() {
        let a1 = registrar("fm-8001", "/x/uno");
        let a2 = registrar("fm-8001", "/x/dos");
        // La misma carpeta que mira la ventana A, mirada por la B.
        let b1 = registrar("fm-8002", "/x/uno");

        stop_watchers_for_window("fm-8001");

        assert!(*a1.lock().unwrap() && *a2.lock().unwrap(), "A se detiene");
        assert!(!*b1.lock().unwrap(), "B sigue mirando su carpeta");
        assert!(restan("fm-8001").is_empty());
        assert_eq!(restan("fm-8002"), ["/x/uno"]);

        stop_watchers_for_window("fm-8002");
    }

    #[test]
    fn cada_ventana_ve_solo_las_carpetas_que_ella_mira() {
        registrar("fm-8003", "/y/a");
        registrar("fm-8003", "/y/b");
        registrar("fm-8004", "/y/c");

        assert_eq!(restan("fm-8003"), ["/y/a", "/y/b"]);
        assert_eq!(restan("fm-8004"), ["/y/c"]);
        assert!(restan("fm-8005").is_empty());

        stop_watchers_for_window("fm-8003");
        stop_watchers_for_window("fm-8004");
    }

    #[test]
    fn dos_ventanas_pueden_mirar_la_misma_carpeta_sin_pisarse() {
        let a = registrar("fm-8006", "/z/compartida");
        let b = registrar("fm-8007", "/z/compartida");

        assert_eq!(restan("fm-8006"), ["/z/compartida"]);
        assert_eq!(restan("fm-8007"), ["/z/compartida"]);

        stop_watchers_for_window("fm-8006");
        assert!(*a.lock().unwrap());
        assert!(!*b.lock().unwrap());

        stop_watchers_for_window("fm-8007");
    }

    fn esta_cerrada(label: &str) -> bool {
        ACTIVE_WATCHERS.lock().unwrap().closed.contains(label)
    }

    /// El caso de la carrera: la ventana se cierra cuando todavía no registró nada
    /// (su `watch_directory` sigue en vuelo). Cerrarla tiene que dejar la marca
    /// bajo el mismo lock del registro, para que esa inserción tardía se rechace.
    #[test]
    fn cerrar_una_ventana_sin_watchers_igual_la_marca_como_cerrada() {
        assert!(!esta_cerrada("fm-8010"));

        stop_watchers_for_window("fm-8010");

        assert!(esta_cerrada("fm-8010"));
        assert!(restan("fm-8010").is_empty());
    }

    #[test]
    fn cerrar_una_ventana_no_marca_como_cerradas_a_las_demas() {
        registrar("fm-8011", "/w/a");

        stop_watchers_for_window("fm-8012");

        assert!(esta_cerrada("fm-8012"));
        assert!(!esta_cerrada("fm-8011"), "la otra ventana sigue abierta");
        assert_eq!(restan("fm-8011"), ["/w/a"]);

        stop_watchers_for_window("fm-8011");
    }

    fn registro_vacio() -> WatcherRegistry {
        WatcherRegistry {
            watchers: HashMap::new(),
            closed: HashSet::new(),
        }
    }

    #[test]
    fn registrar_en_una_ventana_cerrada_se_rechaza_y_no_deja_nada() {
        let mut registro = registro_vacio();
        registro.closed.insert("fm-8020".to_string());
        let (h, _) = handle();

        let aceptado = try_register(&mut registro, ("fm-8020".into(), "/r/a".into()), h);

        assert!(!aceptado);
        assert!(registro.watchers.is_empty(), "no queda un watcher huérfano");
    }

    #[test]
    fn registrar_en_una_ventana_abierta_inserta_y_no_pisa_un_duplicado() {
        let mut registro = registro_vacio();
        let clave = ("fm-8021".to_string(), "/r/a".to_string());
        let (h1, _) = handle();
        let (h2, _) = handle();

        assert!(try_register(&mut registro, clave.clone(), h1));
        assert!(registro.watchers.contains_key(&clave));
        assert!(!try_register(&mut registro, clave, h2), "ya había uno");
        assert_eq!(registro.watchers.len(), 1);
    }

    fn registro_con(ventanas: &[(&str, &str)]) -> WatcherRegistry {
        let mut registro = registro_vacio();
        for (label, ruta) in ventanas {
            let (h, _) = handle();
            registro
                .watchers
                .insert((label.to_string(), ruta.to_string()), h);
        }
        registro
    }

    #[test]
    fn un_descendiente_estricto_se_reconoce_con_o_sin_barra_final() {
        assert!(is_strict_descendant("/work/parent/child/", "/work/parent"));
        assert!(is_strict_descendant("/work/parent/child", "/work/parent/"));
        assert!(is_strict_descendant("/work/parent/a/b/c", "/work/parent"));
    }

    #[test]
    fn la_misma_ruta_no_es_descendiente_estricto() {
        assert!(!is_strict_descendant("/work/parent", "/work/parent"));
        assert!(!is_strict_descendant("/work/parent/", "/work/parent"));
        assert!(!is_strict_descendant("/work/parent", "/work/parent/"));
    }

    #[test]
    fn un_hermano_con_prefijo_comun_no_es_descendiente() {
        assert!(!is_strict_descendant("/work/parentX", "/work/parent"));
        assert!(!is_strict_descendant("/work/parentX/child", "/work/parent"));
        assert!(!is_strict_descendant("/work", "/work/parent"));
    }

    #[test]
    fn un_ancestro_vacio_no_invalida_a_nadie() {
        assert!(!is_strict_descendant("/work/parent", ""));
        assert!(!is_strict_descendant("/work/parent", "/"));
    }

    #[test]
    fn solo_renombrar_o_borrar_invalida_a_los_descendientes() {
        assert!(invalidates_descendants("rename"));
        assert!(invalidates_descendants("remove"));
        assert!(!invalidates_descendants("create"));
        assert!(!invalidates_descendants("modify"));
        assert!(!invalidates_descendants("change"));
    }

    #[test]
    fn solo_se_avisa_a_la_ventana_ajena_que_mira_un_descendiente() {
        let registro = registro_con(&[
            ("fm-A", "/work/"),
            ("fm-B", "/work/parent/child/"),
            ("fm-C", "/otra/"),
        ]);

        let afectadas =
            affected_descendant_windows(&registro, &["/work/parent".to_string()], "fm-A");

        assert_eq!(
            afectadas,
            vec![("fm-B".to_string(), "/work/parent".to_string())]
        );
    }

    #[test]
    fn la_ventana_duena_no_se_avisa_aunque_mire_un_descendiente() {
        let registro = registro_con(&[
            ("fm-A", "/work/parent/child/"),
            ("fm-B", "/work/parent/child/"),
        ]);

        let afectadas =
            affected_descendant_windows(&registro, &["/work/parent".to_string()], "fm-A");

        assert_eq!(
            afectadas,
            vec![("fm-B".to_string(), "/work/parent".to_string())]
        );
    }

    #[test]
    fn con_varios_ancestros_cada_ventana_se_avisa_una_sola_vez() {
        let registro = registro_con(&[
            ("fm-B", "/work/parent/child/"),
            ("fm-B", "/work/parent/child/deep/"),
            ("fm-C", "/otro/x/"),
        ]);

        let mut afectadas = affected_descendant_windows(
            &registro,
            &[
                "/work/parent".to_string(),
                "/work/parent/child".to_string(),
                "/otro".to_string(),
            ],
            "fm-A",
        );
        afectadas.sort();

        // fm-B mira dos rutas bajo el mismo ancestro: un solo aviso, no dos.
        assert_eq!(
            afectadas,
            vec![
                ("fm-B".to_string(), "/work/parent".to_string()),
                ("fm-C".to_string(), "/otro".to_string()),
            ]
        );
    }

    #[test]
    fn sin_ancestros_no_se_avisa_a_nadie() {
        let registro = registro_con(&[("fm-B", "/work/parent/child/")]);
        assert!(affected_descendant_windows(&registro, &[], "fm-A").is_empty());
    }

    #[test]
    fn el_ancestro_renombrado_avisa_solo_a_la_ventana_descendiente() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tauri::test::mock_app;
        use tauri::{Listener, WebviewUrl, WebviewWindowBuilder};

        let app = mock_app();
        let etiquetas = ["fm-owner-9101", "fm-desc-9101", "fm-otra-9101"];
        let mut contadores = Vec::new();
        let mut payloads = Vec::new();
        for etiqueta in etiquetas {
            let ventana = WebviewWindowBuilder::new(&app, etiqueta, WebviewUrl::default())
                .build()
                .unwrap();
            let contador = Arc::new(AtomicUsize::new(0));
            let recibidos = Arc::new(Mutex::new(Vec::<String>::new()));
            let (c, r) = (Arc::clone(&contador), Arc::clone(&recibidos));
            ventana.listen("dir-change", move |evento| {
                c.fetch_add(1, Ordering::SeqCst);
                r.lock().unwrap().push(evento.payload().to_string());
            });
            contadores.push(contador);
            payloads.push(recibidos);
        }
        registrar("fm-owner-9101", "/work/");
        registrar("fm-desc-9101", "/work/parent/child/");
        registrar("fm-otra-9101", "/otra/");

        notify_descendant_windows(app.handle(), &["/work/parent".to_string()], "fm-owner-9101");

        for etiqueta in etiquetas {
            stop_watchers_for_window(etiqueta);
        }
        assert_eq!(contadores[0].load(Ordering::SeqCst), 0, "la dueña no");
        assert_eq!(
            contadores[1].load(Ordering::SeqCst),
            1,
            "la descendiente sí"
        );
        assert_eq!(contadores[2].load(Ordering::SeqCst), 0, "la ajena no");
        let payload = payloads[1].lock().unwrap()[0].clone();
        assert!(
            payload.contains("\"watchedPath\":\"/work/parent\""),
            "{payload}"
        );
        assert!(payload.contains("ancestor-change"), "{payload}");
    }

    #[test]
    fn al_parar_el_watcher_se_avisan_los_ancestros_que_quedaron_encolados() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tauri::test::mock_app;
        use tauri::{Listener, WebviewUrl, WebviewWindowBuilder};

        let app = mock_app();
        let etiquetas = ["fm-owner-9102", "fm-desc-9102"];
        let mut contadores = Vec::new();
        let mut payloads = Vec::new();
        for etiqueta in etiquetas {
            let ventana = WebviewWindowBuilder::new(&app, etiqueta, WebviewUrl::default())
                .build()
                .unwrap();
            let contador = Arc::new(AtomicUsize::new(0));
            let recibidos = Arc::new(Mutex::new(Vec::<String>::new()));
            let (c, r) = (Arc::clone(&contador), Arc::clone(&recibidos));
            ventana.listen("dir-change", move |evento| {
                c.fetch_add(1, Ordering::SeqCst);
                r.lock().unwrap().push(evento.payload().to_string());
            });
            contadores.push(contador);
            payloads.push(recibidos);
        }
        registrar("fm-owner-9102", "/work/");
        registrar("fm-desc-9102", "/work/parent/child/");

        // El hilo salió de su loop con un ancestro todavía encolado.
        flush_pending_ancestors_on_exit(
            app.handle(),
            &["/work/parent".to_string()],
            "fm-owner-9102",
        );
        // Sin nada encolado la salida no avisa a nadie.
        flush_pending_ancestors_on_exit(app.handle(), &[], "fm-owner-9102");

        for etiqueta in etiquetas {
            stop_watchers_for_window(etiqueta);
        }
        assert_eq!(contadores[0].load(Ordering::SeqCst), 0, "la dueña no");
        assert_eq!(
            contadores[1].load(Ordering::SeqCst),
            1,
            "la descendiente recibe un solo aviso"
        );
        let payload = payloads[1].lock().unwrap()[0].clone();
        assert!(
            payload.contains("\"watchedPath\":\"/work/parent\""),
            "{payload}"
        );
        assert!(payload.contains("ancestor-change"), "{payload}");
    }

    #[test]
    fn el_ancestro_encolado_se_drena_aunque_el_evento_inmediato_no_invalide() {
        let mut pendientes = vec!["/work/parent".to_string()];

        let avisar = drain_ancestors_on_emit(&mut pendientes, vec![], "modify");

        assert_eq!(avisar, vec!["/work/parent".to_string()]);
        assert!(pendientes.is_empty(), "la cola tiene que quedar vacía");
    }

    #[test]
    fn la_emision_inmediata_que_invalida_avisa_su_propio_ancestro() {
        let mut pendientes: Vec<String> = Vec::new();

        let avisar =
            drain_ancestors_on_emit(&mut pendientes, vec!["/work/p".to_string()], "rename");

        assert_eq!(avisar, vec!["/work/p".to_string()]);
        assert!(pendientes.is_empty());
    }

    #[test]
    fn la_emision_inmediata_combina_lo_encolado_con_lo_nuevo_en_orden() {
        let mut pendientes = vec!["/a".to_string()];

        let avisar = drain_ancestors_on_emit(&mut pendientes, vec!["/b".to_string()], "remove");

        assert_eq!(avisar, vec!["/a".to_string(), "/b".to_string()]);
        assert!(pendientes.is_empty());
    }

    #[test]
    fn la_emision_inmediata_que_no_invalida_ignora_los_ancestros_nuevos() {
        let mut pendientes: Vec<String> = Vec::new();

        let avisar = drain_ancestors_on_emit(&mut pendientes, vec!["/x".to_string()], "modify");

        assert!(avisar.is_empty());
        assert!(pendientes.is_empty());
    }

    #[test]
    fn el_evento_diferido_acumula_ancestros_solo_si_invalida_descendientes() {
        let mut pendientes: Vec<String> = Vec::new();

        queue_ancestors_while_pending(&mut pendientes, vec!["/m".to_string()], "modify");
        assert!(pendientes.is_empty(), "un modify no encola");

        queue_ancestors_while_pending(&mut pendientes, vec!["/r".to_string()], "rename");
        assert_eq!(pendientes, vec!["/r".to_string()]);
    }

    #[test]
    fn un_re_watch_no_deja_que_el_hilo_viejo_borre_la_entrada_del_reemplazo() {
        let mut registry = WatcherRegistry {
            watchers: HashMap::new(),
            closed: HashSet::new(),
        };
        let key = ("fm-1".to_string(), "/x".to_string());
        let (handle_reemplazo, senal_reemplazo) = handle();
        let senal_hilo_viejo = Arc::new(Mutex::new(false));
        registry.watchers.insert(key.clone(), handle_reemplazo);

        remove_if_owned(&mut registry, &key, &senal_hilo_viejo);
        assert!(
            registry.watchers.contains_key(&key),
            "el hilo viejo no debe borrar la entrada del reemplazo"
        );

        remove_if_owned(&mut registry, &key, &senal_reemplazo);
        assert!(
            !registry.watchers.contains_key(&key),
            "el dueño real sí borra su entrada"
        );
    }
}
