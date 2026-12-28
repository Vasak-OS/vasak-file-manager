// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

mod cloud_accounts;
mod commands;
mod dir_reader;
mod dir_size;
mod dir_watcher;
mod montaje;
mod mount_cloud;
mod startup_path;

mod clipboard;
mod compress;
mod extract;
mod file_manager1;
mod file_operations;
mod global_search;
mod mount_watcher;
mod open_with;
mod polkit;
mod read_file;
mod system_icons;
mod terminal;
mod tipo_de_contenido;
mod undo;
pub mod utils;
mod video_thumbnail;
mod window;

// Sólo lo necesita el descubrimiento del webview, que es de debug.
#[cfg(debug_assertions)]
use gtk::prelude::*;
use std::path::PathBuf;
use tauri::Manager;
// Sólo se usan para abrir las herramientas de desarrollo, que no existen en
// un build de release.
#[cfg(debug_assertions)]
use commands::webkit::find_webkit_webview;
#[cfg(debug_assertions)]
use webkit2gtk::{SettingsExt, WebViewExt};

/// Where the translations are. The plugin only probes paths relative to the
/// binary and to the working directory, and none of those exist for a binary in
/// /usr/bin, so the installed location has to be named explicitly or the whole
/// interface shows translation keys.
fn locales_dir() -> Option<String> {
    let candidates = [
        PathBuf::from("locales"),
        PathBuf::from("src-tauri/locales"),
        PathBuf::from("/usr/share/vasak-file-manager/locales"),
    ];

    candidates
        .into_iter()
        .find(|path| path.is_dir())
        .map(|path| path.to_string_lossy().into_owned())
}

/// Picks the startup language from the session locale, falling back to Spanish,
/// which is what the UI shipped with before it was translatable.
fn default_locale() -> String {
    let raw = std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LC_MESSAGES"))
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_default();

    match raw.split(['_', '.', '@']).next().unwrap_or("") {
        "en" => "en".to_string(),
        _ => "es".to_string(),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            // El kernel avisa cuando cambia la tabla de montajes, así que el
            // frontend no tiene que preguntar por las unidades cada cinco
            // segundos. Ver `mount_watcher`.
            mount_watcher::start(app.handle().clone());

            // El índice de la búsqueda global vivió un tiempo en el directorio
            // de datos de esta aplicación y hoy lo mantiene `vasak-prism` en la
            // caché compartida. Lo de allá quedó tirado y no se va solo: son
            // nueve megas en un directorio que nadie mira. Ver `huerfano`.
            global_search::huerfano::limpiar_el_de_siempre();

            if let Some(window) = app.get_webview_window("main") {
                #[cfg(debug_assertions)]
                if let Ok(gtk_window) = window.gtk_window() {
                    let container = gtk_window.clone().upcast::<gtk::Container>();
                    if let Some(wv) = find_webkit_webview(&container) {
                        if let Some(settings) = WebViewExt::settings(&wv) {
                            settings.set_enable_developer_extras(true);
                        }
                    }
                }
                // El ícono de la ventana inicial y el de las `fm-*` salen del
                // mismo helper (ver `window::apply_icon`): `WebviewWindowBuilder`
                // no lo hereda de `tauri.conf.json`.
                window::apply_icon(&window);
            }
            // Expone org.freedesktop.FileManager1 en el bus de sesión: el
            // contrato estándar de «mostrar en el gestor de archivos». En un
            // hilo aparte porque mantiene viva la conexión y no retorna; que
            // falle (otro gestor ya dueño del nombre) no impide arrancar.
            let fm1_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = file_manager1::serve(fm1_handle).await {
                    log::warn!("No se pudo exponer org.freedesktop.FileManager1 en D-Bus: {error}");
                }
            });

            // Publica el avance de copiar/mover/borrar como
            // `com.canonical.Unity.LauncherEntry`, para que el panel lo muestre en
            // su cápsula de actividad (#190). Best-effort, igual que FileManager1.
            commands::launcher_entry::start(app.handle());

            Ok(())
        })
        // Instancia única: va de primero (antes de window-state, o la segunda
        // instancia deja mal el estado de la ventana). La segunda invocación no
        // abre otra ventana —rutea su ruta a la que ya está corriendo— y sale.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if let Some(path) = startup_path::from_args(argv.into_iter()) {
                file_manager1::route(app, &[path]);
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_config_manager::init())
        .plugin(tauri_plugin_vicons::init())
        .plugin(tauri_plugin_i18n_vsk::init_with_path(
            Some(default_locale()),
            locales_dir(),
        ))
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_denylist(&["quick-view"])
                .build(),
        )
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_system_fonts::init())
        .plugin(tauri_plugin_log::Builder::new().build())
        .plugin(tauri_plugin_drag_and_drop_wayland::init())
        // El diario del sistema, con el nombre de esta aplicación. Va **primero**
        // de todos los plugins: instala el gancho de pánico, y un pánico mientras
        // arranca otro plugin es de los más probables y de los que menos rastro
        // dejan — sin esto sólo queda un volcado de núcleo sin símbolos.
        .plugin(tauri_plugin_vsk_journal::init())
        .plugin(tauri_plugin_vsk_contextual_menu::init())
        // Cerrar una ventana detiene sus watchers de directorio, pero no el
        // backend: las demás ventanas siguen. El botón del sistema no pasa por el
        // frontend, así que el cierre por label vive acá (patrón de vasak-terminal).
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                dir_watcher::stop_watchers_for_window(window.label());
                // Olvida el estado de readiness/encolado de la ventana cerrada, para
                // que el gate de ruteo no acumule labels muertos.
                window::forget_route_gate(window.label());
                // Lo mismo con las pilas de deshacer/rehacer: con "no adoptar" (#216)
                // la entrada de una operación tardía queda bajo este label, que ya no
                // alcanza ninguna ventana viva; sin esto se acumulan labels muertos.
                undo::forget_window(window.label());
            }
        })
        .invoke_handler(tauri::generate_handler![
            cloud_accounts::list_cloud_drives,
            mount_cloud::mount_cloud_drive,
            video_thumbnail,
            commands::webkit::tune_webview,
            clipboard::clipboard_read_text,
            clipboard::clipboard_write_text,
            dir_reader::read_dir,
            dir_reader::count_dir_items,
            tipo_de_contenido::iconos_de_tipo,
            tipo_de_contenido::mirando_adentro,
            startup_path::startup_path,
            dir_reader::get_system_drives,
            dir_reader::get_parent_dir,
            dir_reader::path_exists,
            dir_reader::get_mountable_devices,
            dir_reader::mount_drive,
            dir_reader::unmount_drive,
            commands::volumen::set_volume_label,
            dir_reader::mount_network_share,
            dir_size::get_dir_size,
            dir_size::get_dir_sizes_batch,
            dir_size::get_dir_size_progress,
            dir_size::get_active_calculations,
            dir_size::invalidate_dir_size_cache,
            dir_size::clear_dir_size_cache,
            dir_size::cancel_dir_size,
            file_operations::check_conflicts,
            commands::file_operations::copy_items,
            file_operations::ensure_directory,
            commands::file_operations::move_items,
            file_operations::link_items,
            file_operations::rename_item,
            file_operations::rename_items,
            commands::file_operations::delete_items,
            file_operations::cancel_file_operation,
            file_operations::create_item,
            global_search::global_search_init,
            global_search::global_search_get_status,
            global_search::global_search_query,
            global_search::global_search_query_paths,
            open_with::get_associated_programs,
            open_with::open_with_program,
            open_with::open_with_default,
            system_icons::get_system_icon,
            terminal::get_available_terminals,
            terminal::get_terminal_icons,
            terminal::open_terminal,
            dir_watcher::watch_directory,
            dir_watcher::unwatch_directory,
            dir_watcher::get_watched_directories,
            extract::extract_archive,
            extract::list_archive,
            compress::compress_items,
            undo::undo_last_operation,
            undo::redo_last_operation,
            undo::get_undo_info,
            undo::get_redo_info,
            undo::clear_undo_history,
            undo::list_trash,
            undo::restore_trash,
            undo::empty_trash,
            read_file::read_text_file,
            read_file::read_pdf_preview,
            window::open_new_window,
            window::take_pending_paths,
            window::window_ready_for_paths,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// Ruta de la miniatura de un video, generándola con ffmpeg si hace falta.
///
/// Devuelve una ruta y no la imagen: la vista la carga con el protocolo de
/// archivos, así que los bytes no cruzan el IPC. Antes cada miniatura viajaba
/// como data URL en base64 —un tercio más de bytes— y se volvía a generar en
/// cada visita a la carpeta, decodificando el video a resolución completa
/// dentro del proceso de la interfaz.
#[tauri::command]
async fn video_thumbnail(path: String) -> Result<String, String> {
    // En un hilo aparte: ffmpeg tarda cientos de milisegundos y el hilo de los
    // comandos atiende a toda la ventana.
    tauri::async_runtime::spawn_blocking(move || {
        video_thumbnail::miniatura(std::path::Path::new(&path))
            .map(|ruta| ruta.to_string_lossy().to_string())
    })
    .await
    .map_err(|error| format!("La generación de la miniatura se interrumpió: {error}"))?
}
