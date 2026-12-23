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
use tauri::{Emitter, Manager, WebviewWindow};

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
                    registry.watchers.remove(&key_for_thread);
                }
                return;
            }
        };

        if let Err(err) = watcher.watch(&watch_path, RecursiveMode::NonRecursive) {
            log::error!("Failed to watch {}: {}", path_for_thread, err);
            if let Ok(mut registry) = ACTIVE_WATCHERS.lock() {
                registry.watchers.remove(&key_for_thread);
            }
            return;
        }

        log::info!("Started watching directory: {}", path_for_thread);

        let debounce_duration = Duration::from_millis(300);
        let mut last_emit_time: Option<Instant> = None;
        let mut pending_emit = false;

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
                    let should_emit = match last_emit_time {
                        Some(last_time) => now.duration_since(last_time) >= debounce_duration,
                        None => true,
                    };

                    if should_emit {
                        let kind = event_kind_to_string(&event.kind);
                        let changed_path = event
                            .paths
                            .first()
                            .map(|path| normalize_path(&path.to_string_lossy()))
                            .unwrap_or_default();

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

                        last_emit_time = Some(now);
                        pending_emit = false;
                    } else {
                        pending_emit = true;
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

        if let Ok(mut registry) = ACTIVE_WATCHERS.lock() {
            registry.watchers.remove(&key_for_thread);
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
}
