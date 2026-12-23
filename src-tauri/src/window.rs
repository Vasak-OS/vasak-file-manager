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

use std::collections::HashMap;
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
}
