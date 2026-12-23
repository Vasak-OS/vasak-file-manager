// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

use crate::utils::normalize_path;
use notify::{event::ModifyKind, Config, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager, WebviewWindow};

/// Los watchers activos, keyados por `(label de la ventana, ruta normalizada)`.
///
/// Con varias ventanas sobre un mismo backend, dos ventanas pueden mirar la misma
/// carpeta a la vez: la clave lleva el label para que cada una tenga el suyo y
/// cerrar una ventana no deje sin aviso a la otra. El aviso `dir-change` se dirige
/// con `emit_to` sólo a la ventana dueña del watcher.
static ACTIVE_WATCHERS: Lazy<Mutex<HashMap<(String, String), WatcherHandle>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

struct WatcherHandle {
    stop_signal: Arc<Mutex<bool>>,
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
        let mut watchers = ACTIVE_WATCHERS.lock().map_err(|err| err.to_string())?;
        if watchers.contains_key(&key) {
            return Ok(());
        }
        watchers.insert(key.clone(), WatcherHandle { stop_signal });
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
                if let Ok(mut watchers) = ACTIVE_WATCHERS.lock() {
                    watchers.remove(&key_for_thread);
                }
                return;
            }
        };

        if let Err(err) = watcher.watch(&watch_path, RecursiveMode::NonRecursive) {
            log::error!("Failed to watch {}: {}", path_for_thread, err);
            if let Ok(mut watchers) = ACTIVE_WATCHERS.lock() {
                watchers.remove(&key_for_thread);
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

        if let Ok(mut watchers) = ACTIVE_WATCHERS.lock() {
            watchers.remove(&key_for_thread);
        }
    });

    Ok(())
}

#[tauri::command]
pub async fn unwatch_directory(window: WebviewWindow, path: String) -> Result<(), String> {
    let label = window.label().to_string();
    let normalized_path = normalize_path(&path);
    let key = (label, normalized_path.clone());

    let mut watchers = ACTIVE_WATCHERS.lock().map_err(|err| err.to_string())?;

    if let Some(handle) = watchers.remove(&key) {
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
    let watchers = ACTIVE_WATCHERS.lock().map_err(|err| err.to_string())?;
    Ok(watchers
        .keys()
        .filter(|(watcher_label, _)| watcher_label == label)
        .map(|(_, path)| path.clone())
        .collect())
}

/// Detiene y descarta todos los watchers de una ventana. Lo llama el manejador de
/// `WindowEvent::Destroyed`: al cerrarse una ventana sus watchers tienen que
/// parar, sin tocar los de las demás ventanas —el backend sobrevive a la ventana—.
pub fn stop_watchers_for_window(label: &str) {
    let mut watchers = ACTIVE_WATCHERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    let keys: Vec<(String, String)> = watchers
        .keys()
        .filter(|(watcher_label, _)| watcher_label == label)
        .cloned()
        .collect();

    for key in keys {
        if let Some(handle) = watchers.remove(&key) {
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
}
