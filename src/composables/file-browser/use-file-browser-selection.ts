// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

import { invoke } from '@tauri-apps/api/core';
import { useI18n } from '@vasakgroup/tauri-plugin-i18n';
import { computed, type Ref, ref } from 'vue';
import { type ProgressToastData, toast } from '@/components/ui/toast/toaster';
import {
	type ConflictItem,
	type ConflictResolution,
	type FileOperationResult,
	useClipboardStore,
} from '@/stores/runtime/clipboard';
import { useDirSizesStore } from '@/stores/runtime/dir-sizes';
import { useDiskAnalyzerStore } from '@/stores/runtime/disk-analyzer';
import {
	runTrackedCompress,
	runTrackedFileOperation,
} from '@/stores/runtime/file-operation-runner';
import { useNavigatorStore } from '@/stores/runtime/navigator';
import { useUserStatsStore } from '@/stores/storage/user-stats';
import { useWorkspacesStore } from '@/stores/storage/workspaces';
import { claveSegunCantidad, interpolar } from '@/tools/interpolar';
import type { DirEntry } from '@/types/dir-entry';
import type { ArchiveFormat, ContextMenuAction } from '@/types/file-browser';

interface UndoInfo {
	id: string;
	kind: string;
	item_count: number;
	partial: boolean;
}

interface UndoResult {
	success: boolean;
	error?: string | null;
	kind?: string | null;
	undone_count: number;
	failed_count: number;
	affected_paths: string[];
}

/**
 * Traduce un glob (`*`, `?`) a una expresión regular anclada, sin distinguir
 * mayúsculas. El resto de los caracteres se escapan para que un nombre con `.` o
 * `(` no se interprete como regex.
 */
function patronAregex(patron: string): RegExp {
	const escapado = patron
		.replace(/[.+^${}()|[\]\\]/g, String.raw`\$&`)
		// `\*+` y no `\*`: varios `*` seguidos colapsan a un solo `.*`. Con
		// `.*.*…` anidados, un patrón como `**********z` tarda tiempo exponencial
		// en rechazar un nombre largo (ReDoS), y la coincidencia corre en el hilo
		// de la interfaz por cada entrada visible.
		.replace(/\*+/g, '.*')
		.replace(/\?/g, '.');
	return new RegExp(`^${escapado}$`, 'i');
}

export function useFileBrowserSelection(
	entriesRef: Ref<DirEntry[]>,
	currentPathRef: Ref<string>,
	onSelect: (entries: DirEntry[]) => void,
	onOpen: (entry: DirEntry) => void,
	onRefresh: () => void
) {
	const { t } = useI18n();
	const workspacesStore = useWorkspacesStore();
	const userStatsStore = useUserStatsStore();
	const clipboardStore = useClipboardStore();
	const dirSizesStore = useDirSizesStore();
	const diskAnalyzerStore = useDiskAnalyzerStore();
	const navigatorStore = useNavigatorStore();
	const selectedEntries = ref<DirEntry[]>([]);
	const lastSelectedEntry = ref<DirEntry | null>(null);

	const mouseDownState = ref({
		item: null as DirEntry | null,
		wasSelected: false,
		awaitsSecondClick: false,
		lastMouseUpTime: 0,
		ctrlKey: false,
		shiftKey: false,
	});

	const contextMenu = ref({
		targetEntry: null as DirEntry | null,
		selectedEntries: [] as DirEntry[],
	});

	const renameState = ref({
		isActive: false,
		entry: null as DirEntry | null,
	});

	const batchRenameState = ref({
		isActive: false,
		entries: [] as DirEntry[],
	});

	type PendingFocusRequest =
		| {
				type: 'path';
				targetPath: string;
				path: string;
		  }
		| {
				type: 'diff';
				targetPath: string;
				previousPaths: Set<string>;
		  };

	const pendingFocusRequest = ref<PendingFocusRequest | null>(null);

	function clearPendingFocusRequest() {
		pendingFocusRequest.value = null;
	}

	function clearSelection() {
		selectedEntries.value = [];
		lastSelectedEntry.value = null;
		onSelect([]);
	}

	/**
	 * Las rutas seleccionadas, para poder preguntar sin recorrer.
	 *
	 * `isEntrySelected` se llama **una vez por fila en cada dibujado** —dos en
	 * la vista de lista, para el atributo y para el icono—, así que un recorrido
	 * lineal adentro hace el total cuadrático. Con «seleccionar todo» en
	 * `/usr/bin`, que en una máquina común son 3585 entradas, eso son casi
	 * trece millones de comparaciones de cadenas por dibujado: medido, 46,9 ms
	 * contra 0,2 ms preguntándole a un `Set`.
	 *
	 * Es un `computed` y no un conjunto que se mantiene a mano porque la
	 * selección se reemplaza desde seis lugares distintos —limpiar, rango,
	 * sumar, sacar, elegir una, seleccionar todo— y cualquiera que se olvidara
	 * de actualizarlo dejaría filas mintiendo sobre su estado. Derivado no se
	 * puede desincronizar, y Vue lo recalcula sólo cuando la selección cambia.
	 */
	const rutasSeleccionadas = computed(
		() => new Set(selectedEntries.value.map((entrada) => entrada.path))
	);

	function isEntrySelected(entry: DirEntry): boolean {
		return rutasSeleccionadas.value.has(entry.path);
	}

	function getEntryIndex(entry: DirEntry): number {
		return entriesRef.value.findIndex((item) => item.path === entry.path);
	}

	function selectRange(fromEntry: DirEntry, toEntry: DirEntry) {
		const entries = entriesRef.value;
		let startIndex = getEntryIndex(fromEntry);
		let endIndex = getEntryIndex(toEntry);

		if (startIndex === -1 || endIndex === -1) return;

		if (startIndex > endIndex) {
			[startIndex, endIndex] = [endIndex, startIndex];
		}

		const rangeEntries = entries.slice(startIndex, endIndex + 1);
		selectedEntries.value = rangeEntries;
		onSelect(selectedEntries.value);
	}

	function addToSelection(entry: DirEntry) {
		if (!isEntrySelected(entry)) {
			selectedEntries.value = [...selectedEntries.value, entry];
			lastSelectedEntry.value = entry;
			onSelect(selectedEntries.value);
		}
	}

	function removeFromSelection(entry: DirEntry) {
		selectedEntries.value = selectedEntries.value.filter(
			(selectedEntry) => selectedEntry.path !== entry.path
		);

		if (lastSelectedEntry.value?.path === entry.path) {
			const lastEntry =
				selectedEntries.value.length > 0
					? selectedEntries.value[selectedEntries.value.length - 1]
					: null;
			lastSelectedEntry.value = lastEntry;
		}

		onSelect(selectedEntries.value);
	}

	function replaceSelection(entry: DirEntry) {
		selectedEntries.value = [entry];
		lastSelectedEntry.value = entry;
		onSelect(selectedEntries.value);
	}

	function selectEntryByPath(path: string): boolean {
		const targetEntry = entriesRef.value.find((entry) => entry.path === path);

		if (!targetEntry) {
			return false;
		}

		replaceSelection(targetEntry);
		return true;
	}

	function handleEntryMouseDown(entry: DirEntry, event: MouseEvent) {
		const wasSelected = isEntrySelected(entry);
		const ctrlKey = event.ctrlKey || event.metaKey;
		const shiftKey = event.shiftKey;

		mouseDownState.value.item = entry;
		mouseDownState.value.wasSelected = wasSelected;
		mouseDownState.value.ctrlKey = ctrlKey;
		mouseDownState.value.shiftKey = shiftKey;

		if (shiftKey && lastSelectedEntry.value) {
			selectRange(lastSelectedEntry.value, entry);
		} else if (ctrlKey) {
			// Ctrl+click handled in mouseup
		} else if (!wasSelected) {
			replaceSelection(entry);
		}
	}

	function handleEntryMouseUp(entry: DirEntry, event: MouseEvent) {
		// Ignore right-click (context menu) mouseup events
		if (event.button === 2) {
			return;
		}

		if (mouseDownState.value.item?.path !== entry.path) {
			return;
		}

		const { wasSelected, awaitsSecondClick, lastMouseUpTime, ctrlKey, shiftKey } =
			mouseDownState.value;
		const currentTime = Date.now();
		const timeSinceLastClick = currentTime - lastMouseUpTime;
		const isDoubleClick = awaitsSecondClick && timeSinceLastClick <= 300;

		if (isDoubleClick && !ctrlKey && !shiftKey) {
			mouseDownState.value.awaitsSecondClick = false;
			mouseDownState.value.lastMouseUpTime = 0;
			onOpen(entry);
			return;
		}

		mouseDownState.value.awaitsSecondClick = true;
		mouseDownState.value.lastMouseUpTime = currentTime;

		if (shiftKey) {
			// Already handled in mousedown
			return;
		}

		if (ctrlKey) {
			if (wasSelected) {
				removeFromSelection(entry);
			} else {
				addToSelection(entry);
			}

			return;
		}

		if (wasSelected) {
			if (selectedEntries.value.length > 1) {
				replaceSelection(entry);
			} else {
				clearSelection();
			}
		}
	}

	function handleEntryContextMenu(entry: DirEntry) {
		const isEntryAlreadySelected = isEntrySelected(entry);

		if (!isEntryAlreadySelected) {
			replaceSelection(entry);
		}

		contextMenu.value = {
			targetEntry: entry,
			selectedEntries: [...selectedEntries.value],
		};
	}

	function closeContextMenu() {
		contextMenu.value.selectedEntries = [];
	}

	async function openEntriesInNewTabs(entries: DirEntry[]) {
		const directoryEntries = entries.filter((entry) => entry.is_dir);

		for (const entry of directoryEntries) {
			await workspacesStore.openNewTabGroup(entry.path);
		}
	}

	function copyItems(entries: DirEntry[]) {
		clipboardStore.setClipboard('copy', entries);
	}

	function cutItems(entries: DirEntry[]) {
		clipboardStore.setClipboard('move', entries);
	}

	const conflictDialogState = ref({
		isOpen: false,
		conflicts: [] as ConflictItem[],
		operationType: '' as 'copy' | 'move',
		pendingResolve: null as ((resolution: ConflictResolution | null) => void) | null,
	});

	function showConflictDialog(
		conflicts: ConflictItem[],
		operationType: 'copy' | 'move'
	): Promise<ConflictResolution | null> {
		return new Promise((resolve) => {
			conflictDialogState.value = {
				isOpen: true,
				conflicts,
				operationType,
				pendingResolve: resolve,
			};
		});
	}

	function handleConflictResolution(resolution: ConflictResolution) {
		if (conflictDialogState.value.pendingResolve) {
			conflictDialogState.value.pendingResolve(resolution);
			conflictDialogState.value.pendingResolve = null;
		}

		conflictDialogState.value.isOpen = false;
	}

	function handleConflictCancel() {
		if (conflictDialogState.value.pendingResolve) {
			conflictDialogState.value.pendingResolve(null);
			conflictDialogState.value.pendingResolve = null;
		}

		conflictDialogState.value.isOpen = false;
	}

	const compressDialogState = ref({
		isOpen: false,
		entries: [] as DirEntry[],
		defaultName: '',
	});

	function basename(path: string): string {
		return path.split('/').filter(Boolean).pop() ?? 'archive';
	}

	/** Name proposed in the dialog: the item itself, or the folder holding them. */
	function suggestArchiveName(entries: DirEntry[]): string {
		if (entries.length === 1) {
			const entry = entries[0];

			if (entry.is_dir || !entry.ext) {
				return entry.name;
			}

			return entry.name.slice(0, -(entry.ext.length + 1)) || entry.name;
		}

		return basename(currentPathRef.value);
	}

	function openCompressDialog(entries: DirEntry[]) {
		if (entries.length === 0) return;

		compressDialogState.value = {
			isOpen: true,
			entries: [...entries],
			defaultName: suggestArchiveName(entries),
		};
	}

	function closeCompressDialog() {
		compressDialogState.value.isOpen = false;
		compressDialogState.value.entries = [];
	}

	async function handleCompressConfirm(name: string, format: ArchiveFormat, password?: string) {
		const entries = [...compressDialogState.value.entries];
		closeCompressDialog();

		if (entries.length === 0) return;

		const result = await runTrackedCompress(
			{
				sourcePaths: entries.map((entry) => entry.path),
				destinationDir: currentPathRef.value,
				archiveName: name,
				format,
				// Sólo 7z cifra; la clave va al backend y no se registra en ningún lado.
				...(format === '7z' && password ? { password } : {}),
			},
			{
				type: 'compress',
				label: `Compressing ${entries.length} item${entries.length === 1 ? '' : 's'}`,
				path: currentPathRef.value,
			}
		);

		if (result.cancelled) {
			return;
		}

		if (result.success) {
			dirSizesStore.invalidate([currentPathRef.value]);
			onRefresh();
		}

		toast[result.success ? 'success' : 'error']({
			title: result.success ? 'notifications.archiveCreated' : 'notifications.archiveCreateFailed',
			description: result.success ? '' : String(result.error ?? ''),
		});
	}

	function handleCompressCancel() {
		closeCompressDialog();
	}

	/**
	 * Aplica un paso del historial. Deshacer y rehacer son lo mismo: preguntar qué
	 * hay en la pila, aplicarlo, refrescar y avisar. `commands` elige la pila y
	 * `labels` los avisos.
	 */
	async function applyHistoryStep(
		commands: {
			info: 'get_undo_info' | 'get_redo_info';
			apply: 'undo_last_operation' | 'redo_last_operation';
		},
		labels: { nothing: string; done: string; failed: string }
	) {
		const info = await invoke<UndoInfo | null>(commands.info);

		if (!info) {
			toast.success({ title: labels.nothing });
			return;
		}

		const result = await invoke<UndoResult>(commands.apply);

		if (result.affected_paths.length > 0) {
			dirSizesStore.invalidate([currentPathRef.value, ...result.affected_paths]);
		}

		clearSelection();
		onRefresh();

		toast[result.success ? 'success' : 'error']({
			title: result.success ? labels.done : labels.failed,
			description: result.success ? '' : String(result.error ?? ''),
		});
	}

	/** Reverses the most recent undoable operation performed in this session. */
	function undoLastOperation() {
		return applyHistoryStep(
			{ info: 'get_undo_info', apply: 'undo_last_operation' },
			{
				nothing: 'notifications.nothingToUndo',
				done: 'notifications.undone',
				failed: 'notifications.undoFailed',
			}
		);
	}

	/** Re-aplica la última operación deshecha en esta sesión. */
	function redoLastOperation() {
		return applyHistoryStep(
			{ info: 'get_redo_info', apply: 'redo_last_operation' },
			{
				nothing: 'notifications.nothingToRedo',
				done: 'notifications.redone',
				failed: 'notifications.redoFailed',
			}
		);
	}

	async function pasteItems(destinationPath?: string): Promise<boolean> {
		if (!clipboardStore.hasItems) {
			return false;
		}

		const isCopy = clipboardStore.isCopyOperation;
		const itemCount = clipboardStore.itemCount;
		const operationType = isCopy ? 'copy' : 'move';
		const targetPath = destinationPath || currentPathRef.value;

		const conflicts = await clipboardStore.checkConflicts(targetPath);

		let conflictResolution: ConflictResolution | undefined;

		if (conflicts.length > 0) {
			const resolution = await showConflictDialog(conflicts, operationType);

			if (resolution === null) {
				return false;
			}

			conflictResolution = resolution;
		}

		const shouldFocusPaste = targetPath === currentPathRef.value;
		const previousPaths = shouldFocusPaste
			? new Set(entriesRef.value.map((entry) => entry.path))
			: null;

		const toastData = ref<ProgressToastData & { timer: number }>({
			id: '' as string | number,
			title: isCopy ? 'notifications.copyingItems' : 'notifications.movingItems',
			description: '',
			progress: 0,
			timer: 0,
			actionText: 'cancel',
			cleanup: () => {},
			operationType: operationType as 'copy' | 'move' | 'delete' | '',
			itemCount: itemCount,
		});

		toastData.value.id = toast.progress(toastData.value, () => {
			if (autoDismissTimeout) {
				clearTimeout(autoDismissTimeout);
				autoDismissTimeout = null;
			}

			toast.dismiss(toastData.value.id);
		});

		let autoDismissTimeout: ReturnType<typeof setTimeout> | null = null;
		let progressInterval: ReturnType<typeof setInterval> | null = setInterval(() => {
			if (toastData.value.progress < 90) {
				toastData.value.progress += 5;
			}
		}, 100);

		toastData.value.cleanup = () => {
			if (progressInterval) {
				clearInterval(progressInterval);
				progressInterval = null;
			}

			if (autoDismissTimeout) {
				clearTimeout(autoDismissTimeout);
				autoDismissTimeout = null;
			}
		};

		const result = await clipboardStore.pasteItems(targetPath, conflictResolution);

		toastData.value.cleanup();
		toastData.value.progress = 100;

		if (result.success) {
			const successCount = result.copied_count ?? 0;
			const skippedCount = result.skipped_count ?? 0;
			const allSkipped = successCount === 0 && skippedCount > 0;

			if (allSkipped) {
				toastData.value.title = 'notifications.skippedAll';
				toastData.value.itemCount = skippedCount;
			} else if (skippedCount > 0) {
				toastData.value.title = isCopy ? 'notifications.copied' : 'notifications.moved';
				toastData.value.itemCount = successCount;
				toastData.value.description = interpolar(
					t(claveSegunCantidad('notifications.skippedCount', skippedCount)),
					skippedCount
				);
			} else {
				toastData.value.title = isCopy ? 'notifications.copied' : 'notifications.moved';
				toastData.value.itemCount = successCount;
			}

			toastData.value.actionText = 'close';

			const pathsToInvalidate = [targetPath];

			if (targetPath !== currentPathRef.value) {
				pathsToInvalidate.push(currentPathRef.value);
			}

			if (clipboardStore.sourceDirectory) {
				pathsToInvalidate.push(clipboardStore.sourceDirectory);
			}

			dirSizesStore.invalidate(pathsToInvalidate);

			clipboardStore.clearClipboard();

			if (shouldFocusPaste && previousPaths) {
				pendingFocusRequest.value = {
					type: 'diff',
					targetPath,
					previousPaths,
				};
			}

			onRefresh();

			autoDismissTimeout = setTimeout(() => {
				toast.dismiss(toastData.value.id);
			}, 2500);
		} else {
			let errorMessage = result.error || '';

			if (errorMessage.includes('same directory')) {
				errorMessage = 'fileBrowser.cannotMoveToSameDirectory';
			} else if (errorMessage.includes('into itself')) {
				errorMessage = 'fileBrowser.cannotPasteIntoItself';
			}

			toastData.value.failed = true;
			toastData.value.title = isCopy ? 'fileBrowser.copyFailed' : 'fileBrowser.moveFailed';
			toastData.value.description = errorMessage;
			toastData.value.actionText = 'close';
			toastData.value.progress = 0;
			toastData.value.itemCount = 0;

			setTimeout(() => {
				toast.dismiss(toastData.value.id);
			}, 5000);
		}

		return result.success;
	}

	async function handleExternalDrop(
		sourcePaths: string[],
		targetPath: string,
		operation: 'copy' | 'move' = 'copy'
	): Promise<boolean> {
		if (sourcePaths.length === 0) {
			return false;
		}

		const isCopy = operation === 'copy';

		const conflicts = await invoke<ConflictItem[]>('check_conflicts', {
			sourcePaths,
			destinationPath: targetPath,
		});

		let conflictResolution: ConflictResolution | undefined;

		if (conflicts.length > 0) {
			const resolution = await showConflictDialog(conflicts, operation);

			if (resolution === null) {
				return false;
			}

			conflictResolution = resolution;
		}

		const shouldFocusPaste = targetPath === currentPathRef.value;
		const previousPaths = shouldFocusPaste
			? new Set(entriesRef.value.map((entry) => entry.path))
			: null;

		const toastData = ref<ProgressToastData & { timer: number }>({
			id: '' as string | number,
			title: isCopy ? 'notifications.copyingItems' : 'notifications.movingItems',
			description: '',
			progress: 0,
			timer: 0,
			actionText: 'cancel',
			cleanup: () => {},
			operationType: operation as 'copy' | 'move' | 'delete' | '',
			itemCount: sourcePaths.length,
		});

		toastData.value.id = toast.progress(toastData.value, () => {
			if (autoDismissTimeout) {
				clearTimeout(autoDismissTimeout);
				autoDismissTimeout = null;
			}

			toast.dismiss(toastData.value.id);
		});

		let autoDismissTimeout: ReturnType<typeof setTimeout> | null = null;
		let progressInterval: ReturnType<typeof setInterval> | null = setInterval(() => {
			if (toastData.value.progress < 90) {
				toastData.value.progress += 5;
			}
		}, 100);

		toastData.value.cleanup = () => {
			if (progressInterval) {
				clearInterval(progressInterval);
				progressInterval = null;
			}

			if (autoDismissTimeout) {
				clearTimeout(autoDismissTimeout);
				autoDismissTimeout = null;
			}
		};

		try {
			const tauriCommand = isCopy ? 'copy_items' : 'move_items';
			const result = await runTrackedFileOperation(
				tauriCommand,
				{
					sourcePaths,
					destinationPath: targetPath,
					conflictResolution: conflictResolution || null,
				},
				{
					type: isCopy ? 'copy' : 'move',
					label: interpolar(
						t(
							claveSegunCantidad(
								isCopy ? 'operations.copying' : 'operations.moving',
								sourcePaths.length
							)
						),
						sourcePaths.length
					),
					path: targetPath,
				}
			);

			toastData.value.cleanup();
			toastData.value.progress = 100;

			if (result.success) {
				const successCount = result.copied_count ?? 0;
				const skippedCount = result.skipped_count ?? 0;
				const allSkipped = successCount === 0 && skippedCount > 0;

				if (allSkipped) {
					toastData.value.title = 'notifications.skippedAll';
					toastData.value.itemCount = skippedCount;
				} else if (skippedCount > 0) {
					toastData.value.title = isCopy ? 'notifications.copied' : 'notifications.moved';
					toastData.value.itemCount = successCount;
					toastData.value.description = interpolar(
						t(claveSegunCantidad('notifications.skippedCount', skippedCount)),
						skippedCount
					);
				} else {
					toastData.value.title = isCopy ? 'notifications.copied' : 'notifications.moved';
					toastData.value.itemCount = successCount;
				}

				toastData.value.actionText = 'close';

				dirSizesStore.invalidate([targetPath, currentPathRef.value]);

				if (shouldFocusPaste && previousPaths) {
					pendingFocusRequest.value = {
						type: 'diff',
						targetPath,
						previousPaths,
					};
				}

				onRefresh();

				autoDismissTimeout = setTimeout(() => {
					toast.dismiss(toastData.value.id);
				}, 2500);

				return true;
			} else {
				toastData.value.failed = true;
				toastData.value.title = isCopy ? 'fileBrowser.copyFailed' : 'fileBrowser.moveFailed';
				toastData.value.description = result.error || '';
				toastData.value.actionText = 'close';
				toastData.value.progress = 0;
				toastData.value.itemCount = 0;

				setTimeout(() => {
					toast.dismiss(toastData.value.id);
				}, 5000);

				return false;
			}
		} catch (error) {
			toastData.value.cleanup();
			toastData.value.failed = true;
			toastData.value.title = isCopy ? 'fileBrowser.copyFailed' : 'fileBrowser.moveFailed';
			toastData.value.description = String(error);
			toastData.value.actionText = 'close';
			toastData.value.progress = 0;
			toastData.value.itemCount = 0;

			setTimeout(() => {
				toast.dismiss(toastData.value.id);
			}, 5000);

			return false;
		}
	}

	function startRename(entry: DirEntry) {
		renameState.value = {
			isActive: true,
			entry,
		};
	}

	function cancelRename() {
		renameState.value = {
			isActive: false,
			entry: null,
		};
	}

	/** Crea enlaces simbólicos a `entries` dentro de `destinationPath`. Va directo
	 *  a `link_items` y no por el portapapeles ni por el corredor de operaciones:
	 *  no hay «enlazar» en ninguno, y es una sola operación deshacible. */
	async function linkItems(entries: DirEntry[], destinationPath: string): Promise<boolean> {
		if (entries.length === 0) return false;

		try {
			const result = await invoke<FileOperationResult>('link_items', {
				sourcePaths: entries.map((entry) => entry.path),
				destinationPath,
				// Un enlace nunca pisa nada: si el nombre está ocupado, se le busca otro.
				conflictResolution: 'auto-rename' satisfies ConflictResolution,
			});

			if (result.success) {
				const count = result.copied_count ?? entries.length;

				toast.success({
					title: 'notifications.linkedItems',
					description: interpolar(t(claveSegunCantidad('notifications.linkedCount', count)), count),
				});

				dirSizesStore.invalidate([destinationPath, currentPathRef.value]);

				clearSelection();
				onRefresh();
				return true;
			}

			// Fallo parcial: `link_items_core` sigue tras un fallo y devuelve
			// `success:false` con `copied_count>0` cuando creó algunos enlaces (y los
			// apila para deshacer). Sin refrescar quedarían ocultos y seleccionados,
			// igual que en `deleteItems`. Se refresca cuando hubo algún éxito.
			if ((result.copied_count ?? 0) > 0) {
				dirSizesStore.invalidate([destinationPath, currentPathRef.value]);
				clearSelection();
				onRefresh();
			}

			toast.error({
				title: 'notifications.failedToLinkItems',
				description: result.error || '',
			});
			return false;
		} catch (error) {
			toast.error({
				title: 'notifications.failedToLinkItems',
				description: String(error),
			});
			return false;
		}
	}

	async function confirmRename(newName: string): Promise<boolean> {
		if (!renameState.value.entry || !newName.trim()) {
			cancelRename();
			return false;
		}

		const entry = renameState.value.entry;
		const trimmedName = newName.trim();

		if (trimmedName === entry.name) {
			cancelRename();
			return true;
		}

		try {
			const result = await invoke<FileOperationResult>('rename_item', {
				sourcePath: entry.path,
				newName: trimmedName,
			});

			if (result.success) {
				toast.success({
					title: 'notifications.renamed',
					description: '',
				});

				const oldPath = entry.path;
				const parentDir = oldPath.substring(0, oldPath.lastIndexOf('/'));
				const newPath = `${parentDir}/${trimmedName}`;

				workspacesStore.handlePathRenamed(oldPath, newPath);
				void userStatsStore.handlePathRenamed(oldPath, newPath);

				dirSizesStore.invalidate([entry.path, currentPathRef.value]);

				cancelRename();
				clearSelection();
				onRefresh();
				return true;
			} else {
				toast.error({
					title: 'notifications.failedToRenameItem',
					description: result.error || '',
				});
				return false;
			}
		} catch (error) {
			toast.error({
				title: 'notifications.failedToRenameItem',
				description: String(error),
			});
			return false;
		}
	}

	function startBatchRename(entries: DirEntry[]) {
		if (entries.length === 0) return;

		batchRenameState.value = {
			isActive: true,
			entries: [...entries],
		};
	}

	function cancelBatchRename() {
		batchRenameState.value = {
			isActive: false,
			entries: [],
		};
	}

	/** Aplica el lote como una sola operación (un solo deshacer en el historial). */
	async function confirmBatchRename(
		renames: { sourcePath: string; newName: string }[]
	): Promise<boolean> {
		if (renames.length === 0) {
			cancelBatchRename();
			return false;
		}

		try {
			const result = await invoke<FileOperationResult>('rename_items', { renames });

			if (result.success) {
				toast.success({
					title: 'notifications.renamedItems',
					description: interpolar(
						t(claveSegunCantidad('notifications.renamedCount', renames.length)),
						renames.length
					),
				});

				for (const { sourcePath, newName } of renames) {
					const newPath = `${sourcePath.substring(0, sourcePath.lastIndexOf('/'))}/${newName}`;

					workspacesStore.handlePathRenamed(sourcePath, newPath);
					void userStatsStore.handlePathRenamed(sourcePath, newPath);
				}

				dirSizesStore.invalidate([...renames.map((r) => r.sourcePath), currentPathRef.value]);

				cancelBatchRename();
				clearSelection();
				onRefresh();
				return true;
			}

			toast.error({
				title: 'notifications.failedToRenameItems',
				description: result.error || '',
			});
			return false;
		} catch (error) {
			toast.error({
				title: 'notifications.failedToRenameItems',
				description: String(error),
			});
			return false;
		}
	}

	async function createNewItem(
		name: string,
		itemType: 'directory' | 'file',
		templatePath?: string
	): Promise<boolean> {
		const trimmedName = name.trim();

		if (!trimmedName) {
			return false;
		}

		// biome-ignore lint/suspicious/noControlCharactersInRegex: <Particular Case>
		const invalidChars = /[<>:"/\\|?*\x00-\x1f]/;

		if (invalidChars.test(trimmedName)) {
			return false;
		}

		if (trimmedName === '.' || trimmedName === '..') {
			return false;
		}

		try {
			const result = await invoke<FileOperationResult>('create_item', {
				directoryPath: currentPathRef.value,
				name: trimmedName,
				isDirectory: itemType === 'directory',
				// Cuando hay plantilla, el backend copia ese archivo en vez de crear vacío.
				templatePath: templatePath ?? null,
			});

			if (result.success) {
				toast.success({
					title:
						itemType === 'directory'
							? 'dialogs.newDirItemDialog.newDirectoryCreated'
							: 'dialogs.newDirItemDialog.newFileCreated',
					description: '',
				});

				dirSizesStore.invalidate([currentPathRef.value]);
				pendingFocusRequest.value = {
					type: 'path',
					targetPath: currentPathRef.value,
					path: `${currentPathRef.value}/${trimmedName}`,
				};
				onRefresh();
				return true;
			} else {
				toast.error({
					title:
						itemType === 'directory'
							? 'dialogs.newDirItemDialog.failedToCreateNewDirectory'
							: 'dialogs.newDirItemDialog.failedToCreateNewFile',
					description: result.error || '',
				});
				return false;
			}
		} catch (error) {
			toast.error({
				title:
					itemType === 'directory'
						? 'dialogs.newDirItemDialog.failedToCreateNewDirectory'
						: 'dialogs.newDirItemDialog.failedToCreateNewFile',
				description: String(error),
			});
			return false;
		}
	}

	function handleContextMenuAction(action: ContextMenuAction) {
		const entries = contextMenu.value.selectedEntries;

		switch (action) {
			case 'rename':
				if (entries.length === 1) {
					startRename(entries[0]);
				}

				break;
			case 'batch-rename':
				if (entries.length > 1) {
					startBatchRename(entries);
				}

				break;
			case 'copy':
				if (entries.length > 0) {
					copyItems(entries);
				}

				break;
			case 'cut':
				if (entries.length > 0) {
					cutItems(entries);
				}

				break;

			case 'paste': {
				const targetDir = entries.length === 1 && !entries[0].is_file ? entries[0].path : undefined;
				void pasteItems(targetDir);
				break;
			}

			case 'delete':
				if (entries.length > 0) {
					void deleteItems(entries, true);
				}

				break;
			case 'delete-permanently':
				if (entries.length > 0) {
					void deleteItems(entries, false);
				}

				break;
			case 'open-in-new-tab':
				if (entries.length > 0) {
					void openEntriesInNewTabs(entries);
				}

				break;
			case 'open-in-new-window':
				if (entries.length === 1 && entries[0].is_dir) {
					invoke('open_new_window', { path: entries[0].path }).catch((error) => {
						toast.error({
							title: 'notifications.failedToOpenNewWindow',
							description: String(error),
						});
					});
				}

				break;
			case 'analyze-folder':
				if (entries.length === 1 && entries[0].is_dir) {
					void diskAnalyzerStore.open(entries[0].path);
				}

				break;
			case 'toggle-favorite':
				if (entries.length > 0) {
					void toggleFavorites(entries);
				}

				break;
			case 'extract-here':
				if (entries.length === 1) {
					void extractArchive(entries[0], currentPathRef.value);
				}

				break;
			case 'list-archive':
				if (entries.length === 1) {
					void listArchive(entries[0]);
				}

				break;
			case 'compress':
				if (entries.length > 0) {
					openCompressDialog(entries);
				}

				break;
			case 'copy-path':
				void copyPaths(entries);

				break;
			case 'properties':
				navigatorStore.requestOpenInfoPanel();

				break;
		}

		closeContextMenu();
	}

	async function toggleFavorites(entries: DirEntry[]) {
		const allAreFavorites = entries.every((entry) => userStatsStore.isFavorite(entry.path));

		for (const entry of entries) {
			if (allAreFavorites) {
				await userStatsStore.removeFromFavorites(entry.path);
			} else if (!userStatsStore.isFavorite(entry.path)) {
				await userStatsStore.addToFavorites(entry.path, entry.is_file);
			}
		}

		const message = allAreFavorites
			? 'notifications.removedFromFavorites'
			: 'notifications.addedToFavorites';

		toast.success({
			title: message,
			description: '',
		});
	}

	/** Qué dijo el backend de la clave: los centinelas `ENCRYPTED` / `WRONG_PASSWORD`. */
	function archivePasswordIssue(error: unknown): 'ENCRYPTED' | 'WRONG_PASSWORD' | null {
		const message = error instanceof Error ? error.message : String(error);

		if (message.includes('WRONG_PASSWORD')) return 'WRONG_PASSWORD';
		if (message.includes('ENCRYPTED')) return 'ENCRYPTED';

		return null;
	}

	/** Diálogo de clave de un archivo cifrado, para extraerlo o para listarlo. */
	const archivePasswordState = ref({
		isOpen: false,
		mode: 'extract' as 'extract' | 'list',
		entry: null as DirEntry | null,
		destDir: '',
		password: '',
	});

	function askArchivePassword(mode: 'extract' | 'list', entry: DirEntry, destDir: string) {
		archivePasswordState.value = { isOpen: true, mode, entry, destDir, password: '' };
	}

	function closeArchivePasswordDialog() {
		archivePasswordState.value = {
			isOpen: false,
			mode: 'extract',
			entry: null,
			destDir: '',
			password: '',
		};
	}

	async function handleArchivePasswordConfirm(password: string) {
		const { mode, entry, destDir } = archivePasswordState.value;
		// La clave no queda en el estado mientras corre el backend.
		closeArchivePasswordDialog();

		if (!entry) return;

		if (mode === 'extract') {
			await extractArchive(entry, destDir, password);
		} else {
			await listArchive(entry, password);
		}
	}

	function handleArchivePasswordCancel() {
		closeArchivePasswordDialog();
	}

	/**
	 * Resuelve el error de un archivo cifrado: pide la clave (una vez más si la
	 * dada no sirvió). Devuelve `false` si el error era otro y lo maneja quien llama.
	 */
	function handleArchivePasswordError(
		error: unknown,
		mode: 'extract' | 'list',
		entry: DirEntry,
		destDir: string
	): boolean {
		const issue = archivePasswordIssue(error);

		if (!issue) return false;

		if (issue === 'WRONG_PASSWORD') {
			toast.error({ title: 'notifications.archiveWrongPassword', description: '' });
		}

		askArchivePassword(mode, entry, destDir);

		return true;
	}

	async function extractArchive(entry: DirEntry, destDir: string, password?: string) {
		try {
			await invoke('extract_archive', {
				archivePath: entry.path,
				destDir,
				...(password ? { password } : {}),
			});
			toast.success({
				title: 'notifications.archiveExtracted',
				description: '',
			});
		} catch (error) {
			if (handleArchivePasswordError(error, 'extract', entry, destDir)) return;

			toast.error({
				title: 'notifications.archiveExtractFailed',
				description: String(error),
			});
		}
	}

	/** Contenido de un archivo, para verlo antes de extraer. */
	const archiveContentState = ref({
		isOpen: false,
		name: '',
		items: [] as string[],
	});

	async function listArchive(entry: DirEntry, password?: string) {
		try {
			const items = await invoke<string[]>('list_archive', {
				archivePath: entry.path,
				...(password ? { password } : {}),
			});
			archiveContentState.value = { isOpen: true, name: entry.name, items };
		} catch (error) {
			if (handleArchivePasswordError(error, 'list', entry, '')) return;

			toast.error({
				title: 'notifications.archiveListFailed',
				description: String(error),
			});
		}
	}

	function resetMouseState() {
		mouseDownState.value.awaitsSecondClick = false;
		mouseDownState.value.lastMouseUpTime = 0;
	}

	function selectAll() {
		selectedEntries.value = [...entriesRef.value];
		const lastEntry =
			selectedEntries.value.length > 0
				? selectedEntries.value[selectedEntries.value.length - 1]
				: null;
		lastSelectedEntry.value = lastEntry;
		onSelect(selectedEntries.value);
	}

	/** Fija la selección a `entries`, como `selectAll` pero con un conjunto dado. */
	function setSelection(entries: DirEntry[]) {
		selectedEntries.value = [...entries];
		lastSelectedEntry.value = entries.length > 0 ? entries[entries.length - 1] : null;
		onSelect(selectedEntries.value);
	}

	/** Invierte la selección sobre lo visible (lo mismo que recorre `selectAll`). */
	function invertSelection() {
		const seleccionadas = new Set(rutasSeleccionadas.value);
		setSelection(entriesRef.value.filter((entrada) => !seleccionadas.has(entrada.path)));
	}

	/** Selecciona las entradas visibles cuyo nombre coincide con el glob. */
	function selectByPattern(patron: string) {
		const texto = patron.trim();
		if (!texto) return;

		const regex = patronAregex(texto);
		setSelection(entriesRef.value.filter((entrada) => regex.test(entrada.name)));
	}

	/** Copia al portapapeles las rutas absolutas de `entries`, una por línea. */
	async function copyPaths(entries: DirEntry[]) {
		if (entries.length === 0) return;

		try {
			await navigator.clipboard.writeText(entries.map((entrada) => entrada.path).join('\n'));
			toast.success({ title: 'notifications.pathCopied', description: '' });
		} catch (error) {
			toast.error({ title: 'notifications.pathCopyFailed', description: String(error) });
		}
	}

	/** Copia la ruta de la selección actual (para el atajo). */
	function copySelectedPaths() {
		void copyPaths(selectedEntries.value);
	}

	/**
	 * @param allowElevation Si la papelera falla por permisos, se pide
	 *   autenticación y se borra definitivo. Se pasa `false` cuando el borrado no
	 *   lo pidió la persona explícitamente —un arrastre a otra aplicación que
	 *   negoció mover—, porque ahí un borrado no recuperable sería perder un
	 *   archivo por una decisión del programa de destino.
	 */
	async function deleteItems(
		entries: DirEntry[],
		useTrash: boolean = true,
		allowElevation: boolean = true
	): Promise<boolean> {
		if (entries.length === 0) {
			return false;
		}

		const itemCount = entries.length;

		const toastData = ref<ProgressToastData & { timer: number }>({
			id: '' as string | number,
			title: useTrash ? 'notifications.trashingItems' : 'notifications.deletingItems',
			description: '',
			progress: 0,
			timer: 0,
			actionText: 'cancel',
			cleanup: () => {},
			operationType: 'delete' as 'copy' | 'move' | 'delete' | '',
			itemCount: itemCount,
		});

		toastData.value.id = toast.progress(toastData.value, () => {
			if (autoDismissTimeout) {
				clearTimeout(autoDismissTimeout);
				autoDismissTimeout = null;
			}

			toast.dismiss(toastData.value.id);
		});

		let autoDismissTimeout: ReturnType<typeof setTimeout> | null = null;
		let progressInterval: ReturnType<typeof setInterval> | null = setInterval(() => {
			if (toastData.value.progress < 90) {
				toastData.value.progress += 5;
			}
		}, 100);

		toastData.value.cleanup = () => {
			if (progressInterval) {
				clearInterval(progressInterval);
				progressInterval = null;
			}

			if (autoDismissTimeout) {
				clearTimeout(autoDismissTimeout);
				autoDismissTimeout = null;
			}
		};

		const paths = entries.map((entry) => entry.path);

		try {
			const result = await runTrackedFileOperation(
				'delete_items',
				{ paths, useTrash, allowElevation },
				{
					type: 'delete',
					label: interpolar(
						t(
							claveSegunCantidad(
								useTrash ? 'operations.trashing' : 'operations.deleting',
								paths.length
							)
						),
						paths.length
					),
					path: currentPathRef.value,
				}
			);

			toastData.value.cleanup();
			toastData.value.progress = 100;

			if (result.success) {
				const successCount = result.copied_count ?? itemCount;
				toastData.value.title = useTrash ? 'notifications.trashed' : 'notifications.deleted';
				toastData.value.itemCount = successCount;
				toastData.value.actionText = 'close';

				workspacesStore.handlePathsDeleted(paths);
				void userStatsStore.handlePathsDeleted(paths);

				dirSizesStore.invalidate([currentPathRef.value, ...paths]);

				clearSelection();
				onRefresh();

				autoDismissTimeout = setTimeout(() => {
					toast.dismiss(toastData.value.id);
				}, 2500);
			} else {
				// `delete_items` puede haber movido algunos a la papelera y fallar en
				// otro: devuelve `success: false` igual. Sin refrescar, los que sí se
				// borraron siguen a la vista y seleccionados hasta la próxima
				// actualización, y en un arrastre de varios archivos eso es exactamente
				// lo que pasa.
				//
				// Se refresca en lugar de avisarle a los stores qué se borró: en un
				// fallo parcial no sabemos **cuáles** de `paths` se fueron, y decirles
				// que se borraron todos sería mentirles. Volver a leer el directorio
				// muestra la verdad.
				dirSizesStore.invalidate([currentPathRef.value, ...paths]);
				clearSelection();
				onRefresh();

				toastData.value.failed = true;
				toastData.value.title = useTrash
					? 'notifications.errorTrashItems'
					: 'notifications.errorDeleteItems';
				toastData.value.description = result.error || '';
				toastData.value.actionText = 'close';
				toastData.value.progress = 0;
				toastData.value.itemCount = 0;

				setTimeout(() => {
					toast.dismiss(toastData.value.id);
				}, 5000);
			}

			return result.success;
		} catch (error) {
			toastData.value.cleanup();
			toastData.value.failed = true;
			toastData.value.title = useTrash
				? 'notifications.errorTrashItems'
				: 'notifications.errorDeleteItems';
			toastData.value.description = String(error);
			toastData.value.actionText = 'close';
			toastData.value.progress = 0;
			toastData.value.itemCount = 0;

			setTimeout(() => {
				toast.dismiss(toastData.value.id);
			}, 5000);

			return false;
		}
	}

	return {
		selectedEntries,
		lastSelectedEntry,
		mouseDownState,
		contextMenu,
		renameState,
		clearSelection,
		isEntrySelected,
		replaceSelection,
		handleEntryMouseDown,
		handleEntryMouseUp,
		handleEntryContextMenu,
		closeContextMenu,
		handleContextMenuAction,
		resetMouseState,
		selectAll,
		invertSelection,
		selectByPattern,
		copySelectedPaths,
		selectEntryByPath,
		removeFromSelection,
		copyItems,
		cutItems,
		pasteItems,
		linkItems,
		handleExternalDrop,
		deleteItems,
		startRename,
		cancelRename,
		confirmRename,
		batchRenameState,
		startBatchRename,
		cancelBatchRename,
		confirmBatchRename,
		createNewItem,
		pendingFocusRequest,
		clearPendingFocusRequest,
		conflictDialogState,
		handleConflictResolution,
		handleConflictCancel,
		compressDialogState,
		openCompressDialog,
		handleCompressConfirm,
		handleCompressCancel,
		archivePasswordState,
		handleArchivePasswordConfirm,
		handleArchivePasswordCancel,
		archiveContentState,
		undoLastOperation,
		redoLastOperation,
	};
}
