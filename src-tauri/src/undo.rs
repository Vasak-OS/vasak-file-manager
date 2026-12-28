use once_cell::sync::Lazy;
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::polkit;

/// Bounded so a long session can't grow the stack without limit.
const MAX_UNDO_ENTRIES: usize = 50;

/// Las pilas de deshacer y rehacer **por ventana** (label -> pila).
///
/// Con varias ventanas sobre un mismo backend (multiventana, #213) el historial
/// es de cada ventana: deshacer en una no revierte lo que se hizo en otra. Cada
/// label tiene su par de pilas; se crean a demanda la primera vez que se las
/// pide. Un `Arc<Mutex<..>>` por pila para poder soltarlo del mapa y seguir
/// operándolo (lo usa `run_step`, que toma dos pilas a la vez).
type Stack = Arc<Mutex<Vec<UndoEntry>>>;
type Stacks = Lazy<Mutex<HashMap<String, Stack>>>;

static UNDO_STACKS: Stacks = Lazy::new(|| Mutex::new(HashMap::new()));
/// La pila de rehacer de cada ventana: la inversa de cada operación deshecha. Una
/// operación nueva la vacía (ver `push`), como en cualquier editor: rehacer sólo
/// tiene sentido sobre lo que se acaba de deshacer.
static REDO_STACKS: Stacks = Lazy::new(|| Mutex::new(HashMap::new()));
static NEXT_ENTRY_ID: AtomicU64 = AtomicU64::new(1);

/// La pila de un label en un mapa de pilas, creándola vacía si es la primera vez.
fn stack_for(stacks: &Stacks, label: &str) -> Stack {
    let mut map = stacks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.entry(label.to_string())
        .or_insert_with(|| Arc::new(Mutex::new(Vec::new())))
        .clone()
}

/// La pila de deshacer de una ventana.
fn undo_stack(label: &str) -> Stack {
    stack_for(&UNDO_STACKS, label)
}

/// La pila de rehacer de una ventana.
fn redo_stack(label: &str) -> Stack {
    stack_for(&REDO_STACKS, label)
}

/// Identidad de un archivo en Unix: dispositivo + inodo. Dos rutas con la misma
/// identidad son el mismo archivo; si cambia, en la ruta hay OTRO archivo. Sirve
/// para que deshacer una creación sólo borre el archivo que esa operación creó y
/// no uno que otra ventana puso después en la misma ruta (con pilas por ventana,
/// el orden LIFO ya no protege contra eso).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIdentity {
    dev: u64,
    ino: u64,
}

impl FileIdentity {
    /// La identidad del nodo en `path`, o `None` si no se puede leer (no existe o
    /// sin permiso). `symlink_metadata` no sigue enlaces: la identidad es la del
    /// propio nodo creado en la ruta, no la de su destino. `pub(crate)` para que los
    /// sitios de creación (`file_operations`, `compress`) capturen la identidad ni
    /// bien crean cada ítem, sin re-statear al cierre del lote.
    pub(crate) fn of(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::symlink_metadata(path).ok()?;
        Some(FileIdentity {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }
}

/// Apila la entrada de deshacer de una operación que corre fuera del hilo
/// principal —copiar, mover, borrar, comprimir—, que puede terminar DESPUÉS de que
/// su ventana dueña se cerró.
///
/// **No adoptar.** Si la ventana dueña ya no está, la entrada NO la hereda una
/// ventana superviviente: queda bajo el label muerto, inalcanzable, igual que en
/// base. Adoptarla reexpone un camino de daño de datos —un superviviente
/// ejecutaría el undo/redo heredado sin verificar la identidad ni el alcance de lo
/// que la operación tocó: borrar rutas que el undo nunca restauró, borrar lo que
/// otra ventana agregó dentro de un directorio copiado, restaurar la versión
/// equivocada de un borrado—. El rediseño del handoff con verificación de
/// identidad va en el seguimiento #218; hasta entonces el `app` se mantiene en la
/// firma para ese trabajo, pero acá no se consulta el estado de ventanas.
pub fn push_targeted<R: tauri::Runtime>(
    _app: &tauri::AppHandle<R>,
    owner: &str,
    kind: &str,
    item_count: usize,
    partial: bool,
    action: UndoAction,
) {
    push(owner, kind, item_count, partial, action);
}

/// The inverse of an operation that already succeeded.
#[derive(Debug, Clone)]
pub enum UndoAction {
    /// Remove paths the operation created (copy, create, compress). Cada ruta lleva
    /// la identidad del archivo que la operación creó ahí (`None` si no se pudo leer
    /// al apilar): al deshacer sólo se borra si en la ruta sigue estando ESE archivo.
    RemoveCreated {
        paths: Vec<(PathBuf, Option<FileIdentity>)>,
    },
    /// Move each `current` back to `original` (move, rename).
    MoveBack { pairs: Vec<(PathBuf, PathBuf)> },
    /// Restore trashed items whose original path is listed and that were
    /// deleted at or after `deleted_after` (unix seconds).
    RestoreFromTrash {
        paths: Vec<PathBuf>,
        deleted_after: i64,
    },
}

impl UndoAction {
    /// Un `RemoveCreated` cuyas identidades ya se capturaron **al crear cada ítem**,
    /// dentro del loop de creación, no al cierre del lote. Así se cierra la ventana
    /// TOCTOU entre crear la ruta y statearla: si se stateara al final, otra ventana
    /// podría reemplazar el archivo en el medio y se registraría la identidad del
    /// reemplazo, con lo que el undo terminaría borrándolo. Cada sitio de creación
    /// (copy / link / create / compress) pasa los pares `(ruta, identidad)` ya
    /// resueltos con `FileIdentity::of` ni bien crea el ítem. Un `None` (stat recién
    /// creado que falla, improbable) borra por ruta, como antes.
    pub fn remove_created_identified(paths: Vec<(PathBuf, Option<FileIdentity>)>) -> Self {
        UndoAction::RemoveCreated { paths }
    }
}

#[derive(Debug, Clone)]
pub struct UndoEntry {
    pub id: String,
    /// "copy" | "move" | "link" | "rename" | "delete" | "create" | "compress"
    pub kind: String,
    pub item_count: usize,
    /// True when some items of the original operation can't be undone (e.g. a
    /// conflict was resolved by replacing an existing file, which we never
    /// delete on undo because the replaced original is unrecoverable).
    pub partial: bool,
    pub action: UndoAction,
}

/// What the UI needs to label the undo affordance.
#[derive(Serialize, Clone)]
pub struct UndoInfo {
    pub id: String,
    pub kind: String,
    pub item_count: usize,
    pub partial: bool,
}

#[derive(Serialize)]
pub struct UndoResult {
    pub success: bool,
    pub error: Option<String>,
    pub kind: Option<String>,
    pub undone_count: usize,
    pub failed_count: usize,
    /// Directories the UI should refresh / invalidate after the undo.
    pub affected_paths: Vec<String>,
}

pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

/// Una acción sin nada que hacer: deshacerla o rehacerla sería un no-op, así que
/// no entra a ninguna pila.
fn action_is_empty(action: &UndoAction) -> bool {
    match action {
        UndoAction::RemoveCreated { paths } => paths.is_empty(),
        UndoAction::MoveBack { pairs } => pairs.is_empty(),
        UndoAction::RestoreFromTrash { paths, .. } => paths.is_empty(),
    }
}

fn new_entry(kind: String, item_count: usize, partial: bool, action: UndoAction) -> UndoEntry {
    UndoEntry {
        id: format!("undo-{}", NEXT_ENTRY_ID.fetch_add(1, Ordering::Relaxed)),
        kind,
        item_count,
        partial,
        action,
    }
}

/// Apila una entrada, recortando la más vieja si se pasa del tope.
fn push_entry(stack: &Mutex<Vec<UndoEntry>>, entry: UndoEntry) {
    if let Ok(mut stack) = stack.lock() {
        stack.push(entry);

        if stack.len() > MAX_UNDO_ENTRIES {
            stack.remove(0);
        }
    }
}

/// La inversa de una acción: lo que hay que hacer para rehacer lo que esa acción
/// deshizo (o deshacer lo que rehízo). Mandar a la papelera y restaurar son
/// inversas la una de la otra; mover de vuelta se invierte dando vuelta cada par.
/// `applied_at` es cuándo se aplicó la acción, para que el restaurado de la
/// inversa sólo tome lo que ESA acción mandó a la papelera y no una copia vieja.
/// `removed_created` son las rutas que un `RemoveCreated` efectivamente mandó a la
/// papelera (las `Removed`): la inversa restaura sólo ésas, nunca las `Skipped` de
/// otra ventana, que de otro modo volverían a la historia como objetivo de borrado.
fn inverse_action(action: &UndoAction, applied_at: i64, removed_created: &[PathBuf]) -> UndoAction {
    match action {
        UndoAction::RemoveCreated { .. } => UndoAction::RestoreFromTrash {
            paths: removed_created.to_vec(),
            deleted_after: applied_at,
        },
        UndoAction::MoveBack { pairs } => UndoAction::MoveBack {
            pairs: pairs
                .iter()
                .map(|(current, original)| (original.clone(), current.clone()))
                .collect(),
        },
        // La inversa de restaurar es volver a quitar lo creado. No se registra
        // identidad acá: lo que se restauró no se vuelve a identificar, así que este
        // `RemoveCreated` borra por ruta (comportamiento previo) al rehacer.
        UndoAction::RestoreFromTrash { paths, .. } => UndoAction::RemoveCreated {
            paths: paths.iter().map(|path| (path.clone(), None)).collect(),
        },
    }
}

/// Records the inverse of a just-completed operation. Entries with nothing to
/// undo are dropped so the UI never offers a no-op undo. Una operación nueva
/// invalida la pila de rehacer, como en cualquier editor.
pub fn push(label: &str, kind: &str, item_count: usize, partial: bool, action: UndoAction) {
    if action_is_empty(&action) {
        return;
    }

    if let Ok(mut redo) = redo_stack(label).lock() {
        redo.clear();
    }

    let undo = undo_stack(label);
    push_entry(
        &undo,
        new_entry(kind.to_string(), item_count, partial, action),
    );
}

/// El resultado de intentar borrar una ruta que una operación creó, al deshacerla.
enum RemoveOutcome {
    /// Se borró, o no había nada que borrar.
    Removed,
    /// No se borró a propósito: en la ruta ya no está el archivo que la operación
    /// creó, sino otro. No es éxito (no se deshizo) ni error (no falló): se protege
    /// un archivo ajeno a la operación de un borrado equivocado.
    Skipped,
    /// No se pudo borrar.
    Failed(String),
}

/// Removes a path created by the undone operation. Goes through the trash so an
/// undo can itself never destroy data irrecoverably; falls back to a hard
/// delete (and then to pkexec) when the trash is unavailable.
///
/// `expected` es la identidad que el archivo tenía cuando la operación lo creó. Con
/// pilas de deshacer por ventana, otra ventana puede haber borrado ese archivo y
/// puesto uno nuevo en la misma ruta; sin este control, deshacer borraría el archivo
/// equivocado (pérdida de datos). Por eso, si hay identidad registrada y en la ruta
/// hay OTRO archivo, no se toca. `None` (no se pudo leer al apilar, o inversa de un
/// restaurar) borra por ruta, como antes.
fn remove_created(path: &Path, expected: Option<FileIdentity>) -> RemoveOutcome {
    if !path.exists() {
        // La ruta ya no tiene nada: deshacer la creación es un no-op, como antes.
        return RemoveOutcome::Removed;
    }

    if let Some(expected) = expected {
        // Sólo se compara cuando se puede leer la identidad actual; si no se puede,
        // se procede como antes (no empeora el caso que ya existía sin este control).
        if let Some(current) = FileIdentity::of(path) {
            if current != expected {
                return RemoveOutcome::Skipped;
            }
        }
    }

    if trash::delete(path).is_ok() {
        return RemoveOutcome::Removed;
    }

    let result = if path.is_dir() {
        // No recursivo a propósito: la identidad validada es la del inodo del
        // directorio, no la de su contenido, y otra ventana pudo crear archivos
        // adentro. Sin papelera, un directorio creado se borra sólo si quedó vacío;
        // si tiene contenido, `remove_dir` falla con ENOTEMPTY y el deshacer informa
        // que no pudo, en vez de destruir de forma irreversible datos que podrían ser
        // ajenos (la papelera es recuperable; el hard-delete no). El borrado recursivo
        // que respete el contenido ajeno va a un issue de endurecimiento aparte (#215).
        fs::remove_dir(path).map_err(|error| error.to_string())
    } else {
        fs::remove_file(path).map_err(|error| error.to_string())
    };

    match result {
        Ok(()) => RemoveOutcome::Removed,
        Err(error) => {
            if polkit::is_permission_denied(&error) {
                match polkit::remove_with_pkexec(path) {
                    Ok(()) => RemoveOutcome::Removed,
                    Err(error) => RemoveOutcome::Failed(error),
                }
            } else {
                RemoveOutcome::Failed(error)
            }
        }
    }
}

fn move_back(current: &Path, original: &Path) -> Result<(), String> {
    if !current.exists() {
        return Err(format!("Item no longer exists: {}", current.display()));
    }

    if original.exists() {
        return Err(format!(
            "Cannot restore, something already occupies {}",
            original.display()
        ));
    }

    if let Some(parent) = original.parent() {
        if !parent.exists() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
    }

    match fs::rename(current, original) {
        Ok(()) => Ok(()),
        Err(error) => {
            if polkit::is_permission_denied(&error.to_string()) {
                polkit::move_with_pkexec(current, original)
            } else {
                Err(error.to_string())
            }
        }
    }
}

/// Restores the trashed items matching `paths` that were deleted at or after
/// `deleted_after`. When the same path was trashed more than once only the most
/// recent copy is restored, both because that is the one the undone operation
/// created and because `restore_all` rejects two items sharing an original path.
fn restore_from_trash(paths: &[PathBuf], deleted_after: i64) -> Result<usize, String> {
    let wanted: std::collections::HashSet<&PathBuf> = paths.iter().collect();

    let items = trash::os_limited::list().map_err(|error| error.to_string())?;

    let mut newest: std::collections::HashMap<PathBuf, trash::TrashItem> =
        std::collections::HashMap::new();

    for item in items {
        let original = item.original_path();

        if !wanted.contains(&original) || item.time_deleted < deleted_after {
            continue;
        }

        newest
            .entry(original)
            .and_modify(|existing| {
                if item.time_deleted > existing.time_deleted {
                    *existing = item.clone();
                }
            })
            .or_insert(item);
    }

    if newest.is_empty() {
        return Err("No matching items found in trash".to_string());
    }

    let count = newest.len();
    let to_restore: Vec<trash::TrashItem> = newest.into_values().collect();

    trash::os_limited::restore_all(to_restore).map_err(|error| error.to_string())?;

    Ok(count)
}

/// Una entrada de la papelera para la vista: lo que hace falta para mostrarla y
/// restaurarla. La ruta original es la llave con la que `restore_trash` la
/// encuentra de vuelta.
#[derive(Serialize)]
pub struct TrashEntry {
    pub name: String,
    pub original_path: String,
    /// Segundos unix en que se mandó a la papelera.
    pub deleted_time: i64,
}

/// Convierte las entradas del crate a lo que ve la vista y las ordena, la más
/// nueva primero. Separado del listado del sistema para poder probarlo sin una
/// papelera real.
fn trash_entries(items: Vec<trash::TrashItem>) -> Vec<TrashEntry> {
    let mut entries: Vec<TrashEntry> = items
        .into_iter()
        .map(|item| TrashEntry {
            name: item.name.to_string_lossy().into_owned(),
            original_path: item.original_path().to_string_lossy().into_owned(),
            deleted_time: item.time_deleted,
        })
        .collect();

    entries.sort_by_key(|a| std::cmp::Reverse(a.deleted_time));
    entries
}

/// Lista la papelera del sistema (freedesktop), lo más nuevo primero.
#[tauri::command]
pub fn list_trash() -> Result<Vec<TrashEntry>, String> {
    let items = trash::os_limited::list().map_err(|error| error.to_string())?;
    Ok(trash_entries(items))
}

/// Restaura las entradas cuya ruta original está en `paths`. Si una ruta se
/// mandó a la papelera más de una vez, restaura la copia más nueva: es lo mismo
/// que hace el deshacer (sin filtro de tiempo acá, de ahí `i64::MIN`).
#[tauri::command]
pub fn restore_trash(paths: Vec<String>) -> Result<usize, String> {
    let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    restore_from_trash(&paths, i64::MIN)
}

/// Vacía la papelera: borra definitivamente todo. Devuelve cuántos elementos se
/// borraron.
#[tauri::command]
pub fn empty_trash() -> Result<usize, String> {
    let items = trash::os_limited::list().map_err(|error| error.to_string())?;
    let count = items.len();
    trash::os_limited::purge_all(items).map_err(|error| error.to_string())?;
    Ok(count)
}

fn parent_of(path: &Path) -> Option<String> {
    path.parent()
        .map(|parent| parent.to_string_lossy().to_string())
}

impl UndoResult {
    /// Un resultado sin nada hecho: la pila vacía, o el candado envenenado.
    fn failed(error: String) -> Self {
        UndoResult {
            success: false,
            error: Some(error),
            kind: None,
            undone_count: 0,
            failed_count: 0,
            affected_paths: Vec::new(),
        }
    }
}

/// Lo que dejó aplicar una acción: cuántos ítems salieron, cuántos no, el último
/// error y los directorios a refrescar (ordenados, sin repetir).
struct ActionOutcome {
    undone_count: usize,
    failed_count: usize,
    last_error: Option<String>,
    affected: Vec<String>,
    /// Las rutas que un `RemoveCreated` efectivamente mandó a la papelera (outcome
    /// `Removed`). La inversa restaura **sólo** estas: una ruta `Skipped` (donde hay
    /// otro archivo ajeno) nunca entra a la historia como objetivo de borrado, así
    /// que un rehacer/deshacer posterior no puede terminar borrándola.
    removed_created_paths: Vec<PathBuf>,
}

/// Aplica una acción sobre el disco. Deshacer y rehacer son lo mismo —aplicar una
/// acción—, así que la mecánica vive acá una sola vez.
fn apply_action(action: &UndoAction) -> ActionOutcome {
    let mut undone_count = 0usize;
    let mut failed_count = 0usize;
    let mut skipped_count = 0usize;
    let mut last_error: Option<String> = None;
    let mut affected: Vec<String> = Vec::new();
    let mut removed_created_paths: Vec<PathBuf> = Vec::new();

    match action {
        UndoAction::RemoveCreated { paths } => {
            for (path, expected) in paths {
                if let Some(parent) = parent_of(path) {
                    affected.push(parent);
                }

                match remove_created(path, *expected) {
                    RemoveOutcome::Removed => {
                        undone_count += 1;
                        // Sólo las rutas realmente removidas alimentan la inversa; las
                        // `Skipped` (archivo ajeno) quedan fuera a propósito.
                        removed_created_paths.push(path.clone());
                    }
                    RemoveOutcome::Skipped => skipped_count += 1,
                    RemoveOutcome::Failed(error) => {
                        failed_count += 1;
                        last_error = Some(error);
                    }
                }
            }
        }
        UndoAction::MoveBack { pairs } => {
            for (current, original) in pairs {
                if let Some(parent) = parent_of(current) {
                    affected.push(parent);
                }

                if let Some(parent) = parent_of(original) {
                    affected.push(parent);
                }

                match move_back(current, original) {
                    Ok(()) => undone_count += 1,
                    Err(error) => {
                        failed_count += 1;
                        last_error = Some(error);
                    }
                }
            }
        }
        UndoAction::RestoreFromTrash {
            paths,
            deleted_after,
        } => {
            for path in paths {
                if let Some(parent) = parent_of(path) {
                    affected.push(parent);
                }
            }

            match restore_from_trash(paths, *deleted_after) {
                Ok(count) => undone_count = count,
                Err(error) => {
                    failed_count = paths.len();
                    last_error = Some(error);
                }
            }
        }
    }

    // Si no se deshizo ni falló nada pero se omitió borrar algo, la operación no
    // perdió datos a propósito: se deja constancia para la UI, que de otro modo
    // vería un deshacer sin efecto y sin motivo.
    if undone_count == 0 && failed_count == 0 && skipped_count > 0 {
        last_error = Some(
            "No se deshizo la creación: en la ruta hay otro archivo, no el creado (se protegió para no perder datos)"
                .to_string(),
        );
    }

    affected.sort();
    affected.dedup();

    ActionOutcome {
        undone_count,
        failed_count,
        last_error,
        affected,
        removed_created_paths,
    }
}

/// Saca la última entrada de `from`, la aplica, y si salió completa apila su
/// inversa en `to`, para poder deshacer lo que se acaba de hacer. Deshacer y
/// rehacer son la misma mecánica con las pilas al revés.
fn run_step(
    from: &Mutex<Vec<UndoEntry>>,
    to: &Mutex<Vec<UndoEntry>>,
    nothing_message: &str,
) -> UndoResult {
    let entry = match from.lock() {
        Ok(mut stack) => stack.pop(),
        Err(error) => return UndoResult::failed(error.to_string()),
    };

    let Some(entry) = entry else {
        return UndoResult::failed(nothing_message.to_string());
    };

    // Antes de aplicar: lo que la inversa de `RemoveCreated` tiene que restaurar
    // es lo que esta aplicación manda a la papelera ahora, no una copia vieja.
    let applied_at = now_secs();
    let outcome = apply_action(&entry.action);
    let success = outcome.failed_count == 0 && outcome.undone_count > 0;

    // Sólo si salió completa: apilar la inversa de un paso a medio hacer dejaría
    // la pila opuesta ofreciendo deshacer algo que no pasó del todo.
    if success {
        push_entry(
            to,
            new_entry(
                entry.kind.clone(),
                entry.item_count,
                false,
                inverse_action(&entry.action, applied_at, &outcome.removed_created_paths),
            ),
        );
    }

    UndoResult {
        success,
        error: outcome.last_error,
        kind: Some(entry.kind),
        undone_count: outcome.undone_count,
        failed_count: outcome.failed_count,
        affected_paths: outcome.affected,
    }
}

/// La entrada en el tope de una pila, descrita para la UI.
fn top_info(stack: &Stack) -> Option<UndoInfo> {
    let stack = stack.lock().ok()?;

    stack.last().map(|entry| UndoInfo {
        id: entry.id.clone(),
        kind: entry.kind.clone(),
        item_count: entry.item_count,
        partial: entry.partial,
    })
}

/// Describe la operación que un deshacer revertiría en esta ventana.
fn undo_info_for(label: &str) -> Option<UndoInfo> {
    top_info(&undo_stack(label))
}

/// Describe la operación que un rehacer volvería a hacer en esta ventana.
fn redo_info_for(label: &str) -> Option<UndoInfo> {
    top_info(&redo_stack(label))
}

/// Vacía las dos pilas de una ventana.
fn clear_for(label: &str) {
    if let Ok(mut stack) = undo_stack(label).lock() {
        stack.clear();
    }
    if let Ok(mut redo) = redo_stack(label).lock() {
        redo.clear();
    }
}

/// Olvida las pilas de deshacer y rehacer de una ventana que se cerró.
///
/// Con "no adoptar" (#216) la entrada de una operación que termina después de
/// cerrarse su ventana dueña queda bajo el label de esa ventana, que ya no se
/// alcanza desde ninguna ventana viva. Sin esto, cada ventana que se abre y se
/// cierra deja su par de pilas en el mapa para siempre: la misma acumulación de
/// labels muertos que el gate de ruteo (#219). El handler `WindowEvent::Destroyed`
/// lo llama al cerrarse la ventana, junto a `forget_route_gate`.
///
/// Quita la entrada del mapa, no sólo vacía el `Vec` (como `clear_for`): dejar la
/// entrada vacía sería la misma acumulación por label muerto que se quiere evitar.
/// Es la paridad con `forget_route_gate`, que también da de baja la clave.
pub fn forget_window(label: &str) {
    for stacks in [&UNDO_STACKS, &REDO_STACKS] {
        let mut map = stacks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.remove(label);
    }
}

/// Deshace la última operación de la ventana: aplica la inversa de la pila de
/// deshacer y, si sale, deja su inversa rehacible en la de rehacer.
fn undo_for(label: &str) -> UndoResult {
    let (undo, redo) = (undo_stack(label), redo_stack(label));
    run_step(&undo, &redo, "Nothing to undo")
}

/// Rehace la última operación deshecha de la ventana: aplica la inversa de la
/// pila de rehacer y, si sale, la vuelve a dejar deshacible en la de deshacer.
fn redo_for(label: &str) -> UndoResult {
    let (undo, redo) = (undo_stack(label), redo_stack(label));
    run_step(&redo, &undo, "Nothing to redo")
}

/// Describes the operation that a call to `undo_last_operation` would reverse.
#[tauri::command]
pub fn get_undo_info(window: tauri::WebviewWindow) -> Option<UndoInfo> {
    undo_info_for(window.label())
}

#[tauri::command]
pub fn clear_undo_history(window: tauri::WebviewWindow) {
    clear_for(window.label());
}

#[tauri::command]
pub fn undo_last_operation(window: tauri::WebviewWindow) -> UndoResult {
    undo_for(window.label())
}

/// Describe la operación que un `redo_last_operation` volvería a hacer.
#[tauri::command]
pub fn get_redo_info(window: tauri::WebviewWindow) -> Option<UndoInfo> {
    redo_info_for(window.label())
}

/// Rehace la última operación deshecha en la ventana que invoca.
#[tauri::command]
pub fn redo_last_operation(window: tauri::WebviewWindow) -> UndoResult {
    redo_for(window.label())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vfm-undo-test-{}", tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("failed to create temp dir");
        dir
    }

    fn item(name: &str, parent: &str, time_deleted: i64) -> trash::TrashItem {
        trash::TrashItem {
            id: format!("id-{name}").into(),
            name: name.into(),
            original_parent: PathBuf::from(parent),
            time_deleted,
        }
    }

    #[test]
    fn las_entradas_de_la_papelera_salen_con_su_ruta_original() {
        let entries = trash_entries(vec![item("informe.pdf", "/home/pato/Documentos", 100)]);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "informe.pdf");
        assert_eq!(
            entries[0].original_path,
            "/home/pato/Documentos/informe.pdf"
        );
        assert_eq!(entries[0].deleted_time, 100);
    }

    #[test]
    fn las_entradas_de_la_papelera_van_de_la_mas_nueva_a_la_mas_vieja() {
        let entries = trash_entries(vec![
            item("viejo", "/a", 100),
            item("nuevo", "/b", 300),
            item("medio", "/c", 200),
        ]);

        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["nuevo", "medio", "viejo"]);
    }

    #[test]
    fn una_papelera_vacia_da_una_lista_vacia() {
        assert!(trash_entries(Vec::new()).is_empty());
    }

    /// Redirige la papelera de `trash` a un directorio propio y deja el entorno
    /// como estaba al soltarse, aunque la prueba falle a medias. El crate lee
    /// `XDG_DATA_HOME` en cada llamada; ninguna otra prueba toca la papelera.
    pub(crate) struct PapeleraTemporal {
        previo: Option<std::ffi::OsString>,
        // Declarado después de `previo`: se suelta al final de `drop`, con el
        // entorno ya restaurado. `XDG_DATA_HOME` es del proceso entero, así que
        // dos pruebas con su propia papelera no pueden correr a la vez.
        _candado: std::sync::MutexGuard<'static, ()>,
    }

    static CANDADO_PAPELERA: Mutex<()> = Mutex::new(());

    /// Los statics `UNDO_STACKS`/`REDO_STACKS` son del proceso: quien los toque
    /// toma este candado.
    pub(crate) static CANDADO_PILAS: Mutex<()> = Mutex::new(());

    /// La ventana con la que las pruebas de una sola ventana ejercitan las pilas
    /// por label. Las funciones de abajo son los comandos sin el `WebviewWindow`,
    /// que no se puede construir fuera de un runtime real.
    pub(crate) const ETIQUETA: &str = "fm-prueba";

    pub(crate) fn clear_undo_history() {
        clear_for(ETIQUETA)
    }
    pub(crate) fn get_undo_info() -> Option<UndoInfo> {
        undo_info_for(ETIQUETA)
    }
    pub(crate) fn get_redo_info() -> Option<UndoInfo> {
        redo_info_for(ETIQUETA)
    }
    pub(crate) fn undo_last_operation() -> UndoResult {
        undo_for(ETIQUETA)
    }
    pub(crate) fn redo_last_operation() -> UndoResult {
        redo_for(ETIQUETA)
    }

    impl PapeleraTemporal {
        pub(crate) fn nueva(datos: &Path) -> Self {
            let candado = CANDADO_PAPELERA.lock().unwrap_or_else(|e| e.into_inner());
            let previo = std::env::var_os("XDG_DATA_HOME");
            std::env::set_var("XDG_DATA_HOME", datos);
            Self {
                previo,
                _candado: candado,
            }
        }
    }

    impl Drop for PapeleraTemporal {
        fn drop(&mut self) {
            match &self.previo {
                Some(valor) => std::env::set_var("XDG_DATA_HOME", valor),
                None => std::env::remove_var("XDG_DATA_HOME"),
            }
        }
    }

    // `empty_trash` no se prueba a propósito: purga todo lo que `list()`
    // devuelve, incluidas las papeleras de otros montajes, y correr la suite en
    // una máquina de desarrollo borraría cosas de verdad.
    #[test]
    fn lo_que_se_manda_a_la_papelera_se_lista_y_se_restaura() {
        let raiz = temp_dir("papelera");
        let datos = raiz.join("datos");
        fs::create_dir_all(&datos).unwrap();
        let archivo = raiz.join("para-la-papelera.txt");
        fs::write(&archivo, b"contenido").unwrap();

        let resultado = {
            let _papelera = PapeleraTemporal::nueva(&datos);

            trash::delete(&archivo).expect("mandar a la papelera");
            let ruta = archivo.to_string_lossy().into_owned();

            // Por ruta única y no por cantidad: `list()` también ve las
            // papeleras de otros montajes.
            let listada = list_trash()
                .expect("listar")
                .iter()
                .any(|entry| entry.original_path == ruta);
            let existia_en_la_papelera = !archivo.exists();
            let restauradas = restore_trash(vec![ruta]);
            (listada, existia_en_la_papelera, restauradas)
        };

        let (listada, salio_de_su_lugar, restauradas) = resultado;
        let volvio = archivo.exists();
        let _ = fs::remove_dir_all(&raiz);

        assert!(salio_de_su_lugar, "el archivo debía salir de su lugar");
        assert!(listada, "la papelera debía listar el archivo borrado");
        assert_eq!(restauradas, Ok(1));
        assert!(volvio, "el archivo debía volver a su ruta original");
    }

    #[test]
    fn restaurar_una_ruta_que_no_esta_en_la_papelera_falla() {
        let resultado = restore_trash(vec!["/no/existe/vfm-papelera-fantasma.txt".to_string()]);

        assert!(resultado.is_err());
    }

    #[test]
    fn move_back_restores_the_original_location() {
        let dir = temp_dir("restore");
        let original = dir.join("original.txt");
        let moved = dir.join("moved.txt");
        fs::write(&moved, b"content").unwrap();

        move_back(&moved, &original).expect("move back should succeed");

        assert!(original.exists(), "original path should be restored");
        assert!(!moved.exists(), "moved path should be gone");
        assert_eq!(fs::read(&original).unwrap(), b"content");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn move_back_refuses_to_overwrite_an_occupied_destination() {
        let dir = temp_dir("occupied");
        let original = dir.join("original.txt");
        let moved = dir.join("moved.txt");
        fs::write(&original, b"existing").unwrap();
        fs::write(&moved, b"new").unwrap();

        assert!(move_back(&moved, &original).is_err());
        assert_eq!(
            fs::read(&original).unwrap(),
            b"existing",
            "the occupant must not be clobbered"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn move_back_recreates_a_missing_parent_directory() {
        let dir = temp_dir("parent");
        let original = dir.join("gone").join("original.txt");
        let moved = dir.join("moved.txt");
        fs::write(&moved, b"content").unwrap();

        move_back(&moved, &original).expect("move back should recreate the parent");

        assert!(original.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    /// All stack assertions live in one test because the stack is global and
    /// Rust runs tests in parallel.
    #[test]
    fn stack_records_pops_and_bounds_entries() {
        let _pilas = CANDADO_PILAS.lock().unwrap_or_else(|e| e.into_inner());
        clear_undo_history();

        // An action with nothing to reverse is never offered to the user.
        push(
            ETIQUETA,
            "copy",
            0,
            false,
            UndoAction::RemoveCreated { paths: Vec::new() },
        );
        assert!(get_undo_info().is_none());

        let dir = temp_dir("stack");
        let original = dir.join("original.txt");
        let moved = dir.join("moved.txt");
        fs::write(&moved, b"content").unwrap();

        push(
            ETIQUETA,
            "move",
            1,
            false,
            UndoAction::MoveBack {
                pairs: vec![(moved.clone(), original.clone())],
            },
        );

        let info = get_undo_info().expect("entry should be on the stack");
        assert_eq!(info.kind, "move");
        assert_eq!(info.item_count, 1);

        let result = undo_last_operation();
        assert!(result.success, "undo failed: {:?}", result.error);
        assert_eq!(result.undone_count, 1);
        assert!(original.exists());
        assert!(!moved.exists());

        // Popped, so there is nothing left to undo.
        assert!(get_undo_info().is_none());
        assert!(!undo_last_operation().success);

        // The stack never grows past its bound.
        for index in 0..(MAX_UNDO_ENTRIES + 10) {
            push(
                ETIQUETA,
                "rename",
                1,
                false,
                UndoAction::MoveBack {
                    pairs: vec![(
                        PathBuf::from(format!("/nonexistent/{}", index)),
                        PathBuf::from(format!("/nonexistent/original-{}", index)),
                    )],
                },
            );
        }

        let depth = undo_stack(ETIQUETA).lock().unwrap().len();
        assert_eq!(depth, MAX_UNDO_ENTRIES);

        clear_undo_history();
        let _ = fs::remove_dir_all(&dir);
    }

    // ---- Rehacer (#145) -------------------------------------------------

    fn ruta(texto: &str) -> PathBuf {
        PathBuf::from(texto)
    }

    fn pila() -> Mutex<Vec<UndoEntry>> {
        Mutex::new(Vec::new())
    }

    fn con(accion: UndoAction) -> Mutex<Vec<UndoEntry>> {
        Mutex::new(vec![new_entry("move".into(), 1, false, accion)])
    }

    fn mover(pares: Vec<(PathBuf, PathBuf)>) -> UndoAction {
        UndoAction::MoveBack { pairs: pares }
    }

    fn profundidad(pila: &Mutex<Vec<UndoEntry>>) -> usize {
        pila.lock().unwrap().len()
    }

    /// La acción de la última entrada de una pila, para mirar qué quedó apilado.
    fn tope(pila: &Mutex<Vec<UndoEntry>>) -> UndoAction {
        pila.lock()
            .unwrap()
            .last()
            .expect("pila vacía")
            .action
            .clone()
    }

    #[test]
    fn la_inversa_de_crear_es_restaurar_de_la_papelera_desde_ese_momento() {
        let inversa = inverse_action(
            &UndoAction::RemoveCreated {
                paths: vec![(ruta("/a"), None), (ruta("/b"), None)],
            },
            1234,
            &[ruta("/a"), ruta("/b")],
        );

        match inversa {
            UndoAction::RestoreFromTrash {
                paths,
                deleted_after,
            } => {
                assert_eq!(paths, [ruta("/a"), ruta("/b")]);
                assert_eq!(deleted_after, 1234);
            }
            otra => panic!("se esperaba RestoreFromTrash, salió {otra:?}"),
        }
    }

    #[test]
    fn la_inversa_de_restaurar_de_la_papelera_es_quitar_lo_creado() {
        let inversa = inverse_action(
            &UndoAction::RestoreFromTrash {
                paths: vec![ruta("/a")],
                deleted_after: 5,
            },
            999,
            &[],
        );

        match inversa {
            UndoAction::RemoveCreated { paths } => assert_eq!(paths, [(ruta("/a"), None)]),
            otra => panic!("se esperaba RemoveCreated, salió {otra:?}"),
        }
    }

    #[test]
    fn la_inversa_de_mover_da_vuelta_cada_par_y_conserva_el_orden() {
        let inversa = inverse_action(
            &mover(vec![
                (ruta("/dest/a"), ruta("/orig/a")),
                (ruta("/dest/b"), ruta("/orig/b")),
            ]),
            0,
            &[],
        );

        match inversa {
            UndoAction::MoveBack { pairs } => assert_eq!(
                pairs,
                [
                    (ruta("/orig/a"), ruta("/dest/a")),
                    (ruta("/orig/b"), ruta("/dest/b"))
                ]
            ),
            otra => panic!("se esperaba MoveBack, salió {otra:?}"),
        }
    }

    #[test]
    fn invertir_dos_veces_devuelve_la_accion_original() {
        let pares = vec![(ruta("/x/a"), ruta("/y/a"))];
        match inverse_action(&inverse_action(&mover(pares.clone()), 1, &[]), 2, &[]) {
            UndoAction::MoveBack { pairs } => assert_eq!(pairs, pares),
            otra => panic!("se esperaba MoveBack, salió {otra:?}"),
        }

        let creadas = vec![ruta("/c"), ruta("/d")];
        let ida_y_vuelta = inverse_action(
            &inverse_action(
                &UndoAction::RemoveCreated {
                    paths: creadas.iter().map(|p| (p.clone(), None)).collect(),
                },
                10,
                &creadas,
            ),
            20,
            &[],
        );
        match ida_y_vuelta {
            UndoAction::RemoveCreated { paths } => assert_eq!(
                paths.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(),
                creadas
            ),
            otra => panic!("se esperaba RemoveCreated, salió {otra:?}"),
        }

        // Desde el otro extremo el instante se reescribe: lo que importa es
        // que el de la vuelta sea el del último `applied_at`.
        let vuelta = inverse_action(
            &inverse_action(
                &UndoAction::RestoreFromTrash {
                    paths: creadas.clone(),
                    deleted_after: 1,
                },
                50,
                &[],
            ),
            60,
            &creadas,
        );
        match vuelta {
            UndoAction::RestoreFromTrash {
                paths,
                deleted_after,
            } => {
                assert_eq!(paths, creadas);
                assert_eq!(deleted_after, 60);
            }
            otra => panic!("se esperaba RestoreFromTrash, salió {otra:?}"),
        }
    }

    #[test]
    fn una_accion_sin_nada_que_hacer_esta_vacia_y_una_con_contenido_no() {
        assert!(action_is_empty(&UndoAction::RemoveCreated {
            paths: vec![]
        }));
        assert!(action_is_empty(&mover(vec![])));
        assert!(action_is_empty(&UndoAction::RestoreFromTrash {
            paths: vec![],
            deleted_after: 7,
        }));

        assert!(!action_is_empty(&UndoAction::RemoveCreated {
            paths: vec![(ruta("/a"), None)]
        }));
        assert!(!action_is_empty(&mover(vec![(ruta("/a"), ruta("/b"))])));
        assert!(!action_is_empty(&UndoAction::RestoreFromTrash {
            paths: vec![ruta("/a")],
            deleted_after: 7,
        }));
    }

    #[test]
    fn una_pila_llena_descarta_la_entrada_mas_vieja() {
        let pila = pila();
        for indice in 0..(MAX_UNDO_ENTRIES + 3) {
            push_entry(
                &pila,
                new_entry(
                    format!("k{indice}"),
                    1,
                    false,
                    mover(vec![(ruta("/a"), ruta("/b"))]),
                ),
            );
        }

        let pila = pila.lock().unwrap();
        assert_eq!(pila.len(), MAX_UNDO_ENTRIES);
        assert_eq!(pila[0].kind, "k3", "se descartan las más viejas");
        assert_eq!(
            pila.last().unwrap().kind,
            format!("k{}", MAX_UNDO_ENTRIES + 2)
        );
    }

    #[test]
    fn con_la_pila_vacia_no_hay_nada_que_hacer_y_el_mensaje_es_el_pedido() {
        let (desde, hasta) = (pila(), pila());

        let resultado = run_step(&desde, &hasta, "Nothing to redo");

        assert!(!resultado.success);
        assert_eq!(resultado.error.as_deref(), Some("Nothing to redo"));
        assert_eq!(resultado.undone_count, 0);
        assert_eq!(profundidad(&hasta), 0);
    }

    #[test]
    fn un_movimiento_se_deshace_y_se_rehace_de_verdad_en_el_disco() {
        let dir = temp_dir("ida-y-vuelta");
        let origen = dir.join("a.txt");
        let destino = dir.join("b.txt");
        fs::write(&destino, b"contenido").unwrap();

        // La operación original movió a -> b; deshacerla es b -> a.
        let (deshacer, rehacer) = (con(mover(vec![(destino.clone(), origen.clone())])), pila());

        let paso = run_step(&deshacer, &rehacer, "x");
        assert!(paso.success, "deshacer falló: {:?}", paso.error);
        assert_eq!(paso.kind.as_deref(), Some("move"));
        assert_eq!((paso.undone_count, paso.failed_count), (1, 0));
        assert_eq!(paso.affected_paths, [dir.to_string_lossy().into_owned()]);
        assert!(origen.exists() && !destino.exists());
        assert_eq!(profundidad(&deshacer), 0);
        match tope(&rehacer) {
            UndoAction::MoveBack { pairs } => {
                assert_eq!(pairs, [(origen.clone(), destino.clone())])
            }
            otra => panic!("se esperaba MoveBack, salió {otra:?}"),
        }

        // Rehacer es el mismo paso con las pilas al revés: a -> b otra vez.
        let paso = run_step(&rehacer, &deshacer, "y");
        assert!(paso.success, "rehacer falló: {:?}", paso.error);
        assert!(destino.exists() && !origen.exists());
        assert_eq!(fs::read(&destino).unwrap(), b"contenido");
        assert_eq!(profundidad(&rehacer), 0);
        match tope(&deshacer) {
            UndoAction::MoveBack { pairs } => assert_eq!(pairs, [(destino, origen)]),
            otra => panic!("se esperaba MoveBack, salió {otra:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn un_paso_fallido_no_deja_su_inversa_en_la_otra_pila() {
        let dir = temp_dir("paso-fallido");
        let (deshacer, rehacer) = (
            con(mover(vec![(dir.join("no-existe"), dir.join("original"))])),
            pila(),
        );

        let paso = run_step(&deshacer, &rehacer, "x");

        assert!(!paso.success);
        assert_eq!((paso.undone_count, paso.failed_count), (0, 1));
        assert!(paso.error.is_some());
        assert_eq!(
            profundidad(&rehacer),
            0,
            "no se ofrece rehacer lo que no pasó"
        );
        assert_eq!(profundidad(&deshacer), 0, "la entrada se consume igual");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn un_paso_que_no_hizo_nada_no_cuenta_como_exito_ni_apila_la_inversa() {
        let (deshacer, rehacer) = (con(mover(vec![])), pila());

        let paso = run_step(&deshacer, &rehacer, "x");

        assert!(!paso.success);
        assert_eq!((paso.undone_count, paso.failed_count), (0, 0));
        assert_eq!(profundidad(&rehacer), 0);
    }

    #[test]
    fn un_paso_a_medias_no_apila_la_inversa_pero_deja_hecho_lo_que_pudo() {
        let dir = temp_dir("paso-a-medias");
        let (bien, mal) = (dir.join("bien"), dir.join("mal"));
        fs::write(&bien, b"1").unwrap();
        let (deshacer, rehacer) = (
            con(mover(vec![
                (bien.clone(), dir.join("bien-original")),
                (mal, dir.join("mal-original")),
            ])),
            pila(),
        );

        let paso = run_step(&deshacer, &rehacer, "x");

        assert!(!paso.success);
        assert_eq!((paso.undone_count, paso.failed_count), (1, 1));
        assert!(dir.join("bien-original").exists());
        assert_eq!(profundidad(&rehacer), 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deshacer_y_rehacer_una_copia_pasa_por_la_papelera_y_vuelve() {
        let raiz = temp_dir("copia-papelera");
        let datos = raiz.join("datos");
        fs::create_dir_all(&datos).unwrap();
        let copia = raiz.join("copia.txt");
        fs::write(&copia, b"copiado").unwrap();

        let _papelera = PapeleraTemporal::nueva(&datos);
        let (deshacer, rehacer) = (
            con(UndoAction::RemoveCreated {
                paths: vec![(copia.clone(), None)],
            }),
            pila(),
        );

        // Deshacer la copia la manda a la papelera: no se destruye.
        let paso = run_step(&deshacer, &rehacer, "x");
        assert!(paso.success, "deshacer falló: {:?}", paso.error);
        assert!(!copia.exists());
        match tope(&rehacer) {
            UndoAction::RestoreFromTrash { paths, .. } => {
                assert_eq!(paths.as_slice(), std::slice::from_ref(&copia))
            }
            otra => panic!("se esperaba RestoreFromTrash, salió {otra:?}"),
        }

        // Rehacerla la saca de la papelera con su contenido.
        let paso = run_step(&rehacer, &deshacer, "y");
        assert!(paso.success, "rehacer falló: {:?}", paso.error);
        assert_eq!(fs::read(&copia).unwrap(), b"copiado");
        match tope(&deshacer) {
            UndoAction::RemoveCreated { paths } => assert_eq!(
                paths.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(),
                [copia.clone()]
            ),
            otra => panic!("se esperaba RemoveCreated, salió {otra:?}"),
        }

        drop(_papelera);
        let _ = fs::remove_dir_all(&raiz);
    }

    #[test]
    fn restaurar_algo_que_no_esta_en_la_papelera_falla_y_no_apila_nada() {
        let raiz = temp_dir("restaurar-fantasma");
        let datos = raiz.join("datos");
        fs::create_dir_all(&datos).unwrap();

        let _papelera = PapeleraTemporal::nueva(&datos);
        let (rehacer, deshacer) = (
            con(UndoAction::RestoreFromTrash {
                paths: vec![raiz.join("fantasma.txt")],
                deleted_after: 0,
            }),
            pila(),
        );

        let paso = run_step(&rehacer, &deshacer, "x");

        assert!(!paso.success);
        assert_eq!((paso.undone_count, paso.failed_count), (0, 1));
        assert!(paso.error.is_some());
        assert_eq!(profundidad(&deshacer), 0);

        drop(_papelera);
        let _ = fs::remove_dir_all(&raiz);
    }

    /// Las pilas globales, de punta a punta con los comandos. Es una sola prueba
    /// y toma el candado de las pilas: son del proceso y Rust corre en paralelo.
    #[test]
    fn los_comandos_deshacen_rehacen_y_una_operacion_nueva_borra_el_rehacer() {
        let _pilas = CANDADO_PILAS.lock().unwrap_or_else(|e| e.into_inner());
        clear_undo_history();
        assert!(get_redo_info().is_none());
        assert!(
            !redo_last_operation().success,
            "sin nada deshecho no hay qué rehacer"
        );

        let dir = temp_dir("comandos");
        let origen = dir.join("a.txt");
        let destino = dir.join("b.txt");
        fs::write(&destino, b"x").unwrap();
        push(
            ETIQUETA,
            "move",
            1,
            false,
            mover(vec![(destino.clone(), origen.clone())]),
        );

        assert!(undo_last_operation().success);
        assert!(get_undo_info().is_none());
        let rehacer = get_redo_info().expect("lo deshecho se puede rehacer");
        assert_eq!((rehacer.kind.as_str(), rehacer.item_count), ("move", 1));

        assert!(redo_last_operation().success);
        assert!(destino.exists() && !origen.exists());
        assert!(get_redo_info().is_none());
        assert!(get_undo_info().is_some(), "y se vuelve a poder deshacer");

        // Deshacer de nuevo y hacer algo nuevo: el rehacer ya no corresponde.
        assert!(undo_last_operation().success);
        assert!(get_redo_info().is_some());
        push(
            ETIQUETA,
            "move",
            1,
            false,
            mover(vec![(ruta("/n/a"), ruta("/n/b"))]),
        );
        assert!(get_redo_info().is_none());

        // Una acción vacía no es una operación nueva: no invalida el rehacer.
        clear_undo_history();
        push(
            ETIQUETA,
            "move",
            1,
            false,
            mover(vec![(origen.clone(), destino.clone())]),
        );
        assert!(undo_last_operation().success);
        push(
            ETIQUETA,
            "copy",
            0,
            false,
            UndoAction::RemoveCreated { paths: vec![] },
        );
        assert!(get_redo_info().is_some());

        // Vaciar el historial vacía las dos pilas.
        clear_undo_history();
        assert!(get_undo_info().is_none() && get_redo_info().is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    /// Cada ventana tiene su historial (multiventana, #213): lo que se hace en una
    /// no se deshace desde otra, ni vaciar una toca la otra.
    #[test]
    fn el_historial_de_deshacer_es_de_cada_ventana() {
        let _pilas = CANDADO_PILAS.lock().unwrap_or_else(|e| e.into_inner());
        let (a, b) = ("fm-9001", "fm-9002");
        clear_for(a);
        clear_for(b);

        let dir = temp_dir("por-ventana");
        let (orig_a, dest_a) = (dir.join("a-orig.txt"), dir.join("a-dest.txt"));
        let (orig_b, dest_b) = (dir.join("b-orig.txt"), dir.join("b-dest.txt"));
        fs::write(&dest_a, b"a").unwrap();
        fs::write(&dest_b, b"b").unwrap();
        push(
            a,
            "move",
            1,
            false,
            mover(vec![(dest_a.clone(), orig_a.clone())]),
        );
        push(
            b,
            "copy",
            2,
            false,
            mover(vec![(dest_b.clone(), orig_b.clone())]),
        );

        // Cada una ve sólo lo suyo.
        let info_a = undo_info_for(a).expect("A tiene su operación");
        let info_b = undo_info_for(b).expect("B tiene su operación");
        assert_eq!((info_a.kind.as_str(), info_a.item_count), ("move", 1));
        assert_eq!((info_b.kind.as_str(), info_b.item_count), ("copy", 2));
        assert!(
            undo_info_for("fm-9003").is_none(),
            "una ventana sin historial"
        );

        // Deshacer en A revierte lo de A y deja intacto lo de B.
        assert!(undo_for(a).success);
        assert!(orig_a.exists() && !dest_a.exists(), "se revirtió lo de A");
        assert!(dest_b.exists() && !orig_b.exists(), "lo de B sigue hecho");
        assert!(undo_info_for(a).is_none());
        assert_eq!(undo_info_for(b).unwrap().kind, "copy");
        assert!(redo_info_for(a).is_some(), "rehacer también es por ventana");
        assert!(redo_info_for(b).is_none());

        // Una operación nueva en B no invalida el rehacer de A.
        push(
            b,
            "move",
            1,
            false,
            mover(vec![(ruta("/n/a"), ruta("/n/b"))]),
        );
        assert!(redo_info_for(a).is_some());

        // Vaciar B no toca el historial de A.
        clear_for(b);
        assert!(undo_info_for(b).is_none());
        assert!(redo_info_for(a).is_some());

        clear_for(a);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Pone OTRO archivo en `ruta` sin reusar el inodo del que había: el nuevo se
    /// crea aparte (con el original todavía vivo) y se renombra encima.
    fn reemplazar_por_otro(ruta: &Path, contenido: &[u8]) {
        let aparte = ruta.with_extension("otro");
        fs::write(&aparte, contenido).unwrap();
        fs::rename(&aparte, ruta).unwrap();
    }

    #[test]
    fn deshacer_no_borra_el_archivo_que_otra_ventana_puso_en_la_misma_ruta() {
        let dir = temp_dir("identidad-otro-archivo");
        let ruta = dir.join("creado.txt");
        fs::write(&ruta, b"el de la operacion").unwrap();
        let identidad = FileIdentity::of(&ruta);
        assert!(identidad.is_some());

        reemplazar_por_otro(&ruta, b"el de otra ventana");

        assert!(matches!(
            remove_created(&ruta, identidad),
            RemoveOutcome::Skipped
        ));
        assert_eq!(
            fs::read(&ruta).unwrap(),
            b"el de otra ventana",
            "el archivo ajeno no se toca"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deshacer_borra_el_archivo_cuando_la_identidad_coincide() {
        let raiz = temp_dir("identidad-coincide");
        let datos = raiz.join("datos");
        fs::create_dir_all(&datos).unwrap();
        let ruta = raiz.join("creado.txt");
        fs::write(&ruta, b"x").unwrap();
        let identidad = FileIdentity::of(&ruta);

        let _papelera = PapeleraTemporal::nueva(&datos);
        let resultado = remove_created(&ruta, identidad);
        drop(_papelera);

        assert!(matches!(resultado, RemoveOutcome::Removed));
        assert!(!ruta.exists());
        let _ = fs::remove_dir_all(&raiz);
    }

    #[test]
    fn deshacer_una_ruta_ausente_es_un_no_op_y_no_un_salto() {
        let dir = temp_dir("identidad-ausente");
        let ruta = dir.join("no-esta.txt");
        fs::write(&ruta, b"x").unwrap();
        let identidad = FileIdentity::of(&ruta);
        fs::remove_file(&ruta).unwrap();

        assert!(matches!(
            remove_created(&ruta, identidad),
            RemoveOutcome::Removed
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn si_todas_las_rutas_se_saltan_el_deshacer_falla_con_mensaje_y_no_apila_la_inversa() {
        let dir = temp_dir("todas-saltadas");
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        let accion = UndoAction::remove_created_identified(vec![
            (a.clone(), FileIdentity::of(&a)),
            (b.clone(), FileIdentity::of(&b)),
        ]);
        reemplazar_por_otro(&a, b"ajeno a");
        reemplazar_por_otro(&b, b"ajeno b");
        let (deshacer, rehacer) = (con(accion), pila());

        let paso = run_step(&deshacer, &rehacer, "x");

        assert!(!paso.success);
        assert_eq!((paso.undone_count, paso.failed_count), (0, 0));
        assert!(paso.error.is_some(), "la UI necesita el motivo");
        assert_eq!(profundidad(&rehacer), 0, "no se apila la inversa");
        assert!(a.exists() && b.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn si_solo_algunas_rutas_se_saltan_el_deshacer_sigue_siendo_exitoso() {
        let raiz = temp_dir("saltadas-parcial");
        let datos = raiz.join("datos");
        fs::create_dir_all(&datos).unwrap();
        let (propia, ajena) = (raiz.join("propia.txt"), raiz.join("ajena.txt"));
        fs::write(&propia, b"p").unwrap();
        fs::write(&ajena, b"a").unwrap();
        let accion = UndoAction::remove_created_identified(vec![
            (propia.clone(), FileIdentity::of(&propia)),
            (ajena.clone(), FileIdentity::of(&ajena)),
        ]);
        reemplazar_por_otro(&ajena, b"de otra ventana");
        let (deshacer, rehacer) = (con(accion), pila());

        let _papelera = PapeleraTemporal::nueva(&datos);
        let paso = run_step(&deshacer, &rehacer, "x");
        drop(_papelera);

        assert!(paso.success, "falló: {:?}", paso.error);
        assert_eq!((paso.undone_count, paso.failed_count), (1, 0));
        assert!(!propia.exists());
        assert_eq!(fs::read(&ajena).unwrap(), b"de otra ventana");
        assert_eq!(profundidad(&rehacer), 1);

        let _ = fs::remove_dir_all(&raiz);
    }

    /// Fix A: lo que un deshacer saltó (archivo ajeno) no entra a la inversa.
    #[test]
    fn la_inversa_de_un_deshacer_parcial_restaura_solo_lo_que_se_quito() {
        let raiz = temp_dir("inversa-parcial");
        let datos = raiz.join("datos");
        fs::create_dir_all(&datos).unwrap();
        let (x, y) = (raiz.join("x.txt"), raiz.join("y.txt"));
        fs::write(&x, b"x").unwrap();
        fs::write(&y, b"y").unwrap();
        let accion = UndoAction::remove_created_identified(vec![
            (x.clone(), FileIdentity::of(&x)),
            (y.clone(), FileIdentity::of(&y)),
        ]);
        reemplazar_por_otro(&y, b"de otra ventana");
        let (deshacer, rehacer, vuelta) = (con(accion), pila(), pila());

        let _papelera = PapeleraTemporal::nueva(&datos);
        let paso = run_step(&deshacer, &rehacer, "x");
        assert!(paso.success, "falló: {:?}", paso.error);
        assert!(!x.exists());

        match tope(&rehacer) {
            UndoAction::RestoreFromTrash { paths, .. } => {
                assert_eq!(paths, [x.clone()], "la saltada no entra a la inversa")
            }
            otra => panic!("se esperaba RestoreFromTrash, salió {otra:?}"),
        }

        // Ciclo completo: rehacer restaura x, y la inversa de eso sólo nombra x.
        let paso = run_step(&rehacer, &vuelta, "x");
        assert!(paso.success, "falló el rehacer: {:?}", paso.error);
        match tope(&vuelta) {
            UndoAction::RemoveCreated { paths } => {
                assert_eq!(paths.iter().map(|(p, _)| p).collect::<Vec<_>>(), [&x])
            }
            otra => panic!("se esperaba RemoveCreated, salió {otra:?}"),
        }

        // Un deshacer posterior no borra el archivo ajeno que quedó en `y`.
        let siguiente = pila();
        let paso = run_step(&vuelta, &siguiente, "x");
        drop(_papelera);
        assert!(paso.success, "falló: {:?}", paso.error);
        assert_eq!(fs::read(&y).unwrap(), b"de otra ventana");

        let _ = fs::remove_dir_all(&raiz);
    }

    /// Fix A, a nivel de la función pura: la inversa toma sólo las rutas pasadas.
    #[test]
    fn la_inversa_de_crear_ignora_las_rutas_que_no_se_quitaron() {
        let accion = UndoAction::RemoveCreated {
            paths: vec![(ruta("/a"), None), (ruta("/b"), None)],
        };
        match inverse_action(&accion, 7, &[ruta("/a")]) {
            UndoAction::RestoreFromTrash { paths, .. } => assert_eq!(paths, [ruta("/a")]),
            otra => panic!("se esperaba RestoreFromTrash, salió {otra:?}"),
        }
    }

    /// Fix B: sin papelera, un directorio creado con contenido ajeno no se borra
    /// de forma recursiva. Se fuerza el fallo de `trash::delete` apuntando
    /// `XDG_DATA_HOME` a un archivo regular (no se puede crear la papelera ahí).
    #[test]
    fn sin_papelera_un_directorio_creado_con_contenido_ajeno_no_se_borra() {
        let raiz = temp_dir("dir-con-contenido");
        let datos_rotos = raiz.join("no-es-una-carpeta");
        fs::write(&datos_rotos, b"archivo").unwrap();
        let dir = raiz.join("creado");
        fs::create_dir(&dir).unwrap();
        let identidad = FileIdentity::of(&dir);
        let ajeno = dir.join("ajeno.txt");
        fs::write(&ajeno, b"de otra ventana").unwrap();

        let _papelera = PapeleraTemporal::nueva(&datos_rotos);
        let resultado = remove_created(&dir, identidad);
        drop(_papelera);

        assert!(
            matches!(resultado, RemoveOutcome::Failed(_)),
            "debía fallar (ENOTEMPTY)"
        );
        assert_eq!(fs::read(&ajeno).unwrap(), b"de otra ventana");

        let _ = fs::remove_dir_all(&raiz);
    }

    #[test]
    fn sin_papelera_un_directorio_creado_vacio_se_borra() {
        let raiz = temp_dir("dir-vacio");
        let datos_rotos = raiz.join("no-es-una-carpeta");
        fs::write(&datos_rotos, b"archivo").unwrap();
        let dir = raiz.join("creado");
        fs::create_dir(&dir).unwrap();
        let identidad = FileIdentity::of(&dir);

        let _papelera = PapeleraTemporal::nueva(&datos_rotos);
        let resultado = remove_created(&dir, identidad);
        drop(_papelera);

        assert!(matches!(resultado, RemoveOutcome::Removed));
        assert!(!dir.exists());

        let _ = fs::remove_dir_all(&raiz);
    }

    #[test]
    fn una_operacion_tardia_de_una_ventana_cerrada_no_la_hereda_una_superviviente() {
        use tauri::test::mock_app;
        use tauri::{WebviewUrl, WebviewWindowBuilder};
        let _pilas = CANDADO_PILAS.lock().unwrap_or_else(|e| e.into_inner());
        let muerta = "fm-cerrada-7001";
        clear_for("main");
        clear_for(muerta);

        let app = mock_app();
        WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
            .build()
            .unwrap();

        push_targeted(
            app.handle(),
            muerta,
            "copy",
            1,
            false,
            UndoAction::MoveBack {
                pairs: vec![(PathBuf::from("/x/a"), PathBuf::from("/x/b"))],
            },
        );

        let en_main = undo_info_for("main");
        let en_muerta = undo_info_for(muerta);
        clear_for("main");
        clear_for(muerta);
        assert!(
            en_main.is_none(),
            "la superviviente no debe heredar el deshacer de una ventana cerrada"
        );
        assert!(
            en_muerta.is_some(),
            "la entrada no se pierde: queda bajo el label muerto"
        );
    }

    #[test]
    fn la_duena_viva_conserva_su_entrada_de_deshacer() {
        use tauri::test::mock_app;
        use tauri::{WebviewUrl, WebviewWindowBuilder};
        let _pilas = CANDADO_PILAS.lock().unwrap_or_else(|e| e.into_inner());
        let duena = "fm-viva-7002";
        clear_for("main");
        clear_for(duena);

        let app = mock_app();
        for label in ["main", duena] {
            WebviewWindowBuilder::new(&app, label, WebviewUrl::default())
                .build()
                .unwrap();
        }

        push_targeted(
            app.handle(),
            duena,
            "copy",
            1,
            false,
            UndoAction::MoveBack {
                pairs: vec![(PathBuf::from("/x/a"), PathBuf::from("/x/b"))],
            },
        );

        let en_duena = undo_info_for(duena);
        let en_main = undo_info_for("main");
        clear_for("main");
        clear_for(duena);
        assert!(en_duena.is_some());
        assert!(en_main.is_none());
    }

    /// Mira el mapa directo: `undo_info_for` y compañía re-crean la entrada vacía
    /// con `.entry(..).or_insert_with(..)`, así que no sirven para saber si la
    /// clave sigue ahí.
    fn clave_en_mapa(stacks: &Stacks, label: &str) -> bool {
        stacks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(label)
    }

    #[test]
    fn al_cerrarse_una_ventana_se_da_de_baja_su_label_de_las_dos_pilas() {
        let _pilas = CANDADO_PILAS.lock().unwrap_or_else(|e| e.into_inner());
        let label = "fm-cerrada-218";
        push(
            label,
            "move",
            1,
            false,
            UndoAction::MoveBack {
                pairs: vec![(PathBuf::from("/x/a"), PathBuf::from("/x/b"))],
            },
        );
        assert!(clave_en_mapa(&UNDO_STACKS, label));
        assert!(clave_en_mapa(&REDO_STACKS, label));

        forget_window(label);

        let en_deshacer = clave_en_mapa(&UNDO_STACKS, label);
        let en_rehacer = clave_en_mapa(&REDO_STACKS, label);
        assert!(!en_deshacer, "el label sigue en la pila de deshacer");
        assert!(!en_rehacer, "el label sigue en la pila de rehacer");
    }

    #[test]
    fn al_cerrarse_una_ventana_se_olvida_tambien_lo_rehacible() {
        let _pilas = CANDADO_PILAS.lock().unwrap_or_else(|e| e.into_inner());
        let label = "fm-cerrada-rehacer-218";
        let dir = temp_dir("forget-window-redo");
        let original = dir.join("original.txt");
        let movido = dir.join("movido.txt");
        fs::write(&movido, b"contenido").unwrap();
        push(
            label,
            "move",
            1,
            false,
            UndoAction::MoveBack {
                pairs: vec![(movido.clone(), original.clone())],
            },
        );
        let resultado = undo_for(label);
        assert!(resultado.success, "deshacer falló: {:?}", resultado.error);
        assert!(
            redo_info_for(label).is_some(),
            "debía quedar algo rehacible"
        );

        forget_window(label);

        let en_deshacer = clave_en_mapa(&UNDO_STACKS, label);
        let en_rehacer = clave_en_mapa(&REDO_STACKS, label);
        let _ = fs::remove_dir_all(&dir);
        assert!(!en_deshacer);
        assert!(!en_rehacer);
    }

    #[test]
    fn olvidar_una_ventana_no_toca_las_pilas_de_las_demas() {
        let _pilas = CANDADO_PILAS.lock().unwrap_or_else(|e| e.into_inner());
        let (cerrada, viva) = ("fm-cerrada-218b", "fm-viva-218b");
        for label in [cerrada, viva] {
            push(
                label,
                "move",
                1,
                false,
                UndoAction::MoveBack {
                    pairs: vec![(PathBuf::from("/x/a"), PathBuf::from("/x/b"))],
                },
            );
        }

        forget_window(cerrada);

        let viva_intacta = clave_en_mapa(&UNDO_STACKS, viva) && undo_info_for(viva).is_some();
        clear_for(viva);
        forget_window(viva);
        assert!(viva_intacta);
    }

    #[test]
    fn olvidar_un_label_que_no_existe_no_rompe() {
        let _pilas = CANDADO_PILAS.lock().unwrap_or_else(|e| e.into_inner());
        forget_window("fm-nunca-existio-218");
        assert!(!clave_en_mapa(&UNDO_STACKS, "fm-nunca-existio-218"));
    }
}
