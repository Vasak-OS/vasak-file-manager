<!-- SPDX-License-Identifier: GPL-3.0-or-later
License: GNU GPLv3 or later. See the license file in the project root for more information.
Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.
-->

<script lang="ts" setup>
import { invoke } from '@tauri-apps/api/core';
import { computed, onMounted, ref, watch } from 'vue';
import SelectByPatternDialogComponent from '@/components/dialogs/SelectByPatternDialogComponent.vue';
import FileBrowserComponent from '@/components/filebrowser/FileBrowserComponent.vue';
import ClipboardToolbarComponent from '@/components/navigator/ClipboardToolbarComponent.vue';
import ResizableHandle from '@/components/ui/ResizableHandle.vue';
import ResizablePanel from '@/components/ui/ResizablePanel.vue';
import ResizablePanelGroup from '@/components/ui/ResizablePanelGroup.vue';
import { toast } from '@/components/ui/toast/toaster';
import { useWindowColumns } from '@/composables/use-window-columns';
import { useClipboardStore } from '@/stores/runtime/clipboard';
import { useDirSizesStore } from '@/stores/runtime/dir-sizes';
import { useDiskAnalyzerStore } from '@/stores/runtime/disk-analyzer';
import { useDismissalLayerStore } from '@/stores/runtime/dismissal-layer';
import { useGlobalSearchStore } from '@/stores/runtime/global-search';
import { useNavigatorStore } from '@/stores/runtime/navigator';
import { useQuickViewStore } from '@/stores/runtime/quick-view';
import { useShortcutsStore } from '@/stores/runtime/shortcuts';
import { useTerminalsStore } from '@/stores/runtime/terminals';
import { useTrashStore } from '@/stores/runtime/trash';
import { useUserLayoutStore } from '@/stores/storage/user-layout';
import { useUserSettingsStore } from '@/stores/storage/user-settings';
import { useUserStatsStore } from '@/stores/storage/user-stats';
import { useWorkspacesStore } from '@/stores/storage/workspaces';
import type { DirEntry } from '@/types/dir-entry';
import type { Layout } from '@/types/navigator';
import DiskAnalyzerView from '@/views/DiskAnalyzerView.vue';
import GlobalSearchView from '@/views/GlobalSearchView.vue';
import SettingsView from '@/views/SettingsView.vue';
import TrashView from '@/views/TrashView.vue';

type FileBrowserInstance = InstanceType<typeof FileBrowserComponent> & {
	navigateToPath?: (path: string) => Promise<void>;
	openFile?: (path: string) => Promise<void>;
	startRename?: (entry: DirEntry) => void;
	startBatchRename?: (entries: DirEntry[]) => void;
	selectFirstEntry?: () => Promise<void>;
	navigateUp?: () => void;
	navigateDown?: () => void;
	navigateLeft?: () => void;
	navigateRight?: () => void;
	openSelected?: () => void;
	navigateBack?: () => void;
	zoomIn?: () => void;
	zoomOut?: () => void;
	zoomReset?: () => void;
};

type GlobalSearchViewInstance = InstanceType<typeof GlobalSearchView> & {
	getActiveFileBrowser?: () => FileBrowserInstance | undefined;
	clearSelections?: () => void;
};

const emit = defineEmits<{
	'update:selected-entries': [entries: DirEntry[]];
	'update:current-dir-entry': [entry: DirEntry | null];
}>();

const workspacesStore = useWorkspacesStore();
const clipboardStore = useClipboardStore();
const dismissalLayerStore = useDismissalLayerStore();
const globalSearchStore = useGlobalSearchStore();
const navigatorStore = useNavigatorStore();
const quickViewStore = useQuickViewStore();
const shortcutsStore = useShortcutsStore();
const userStatsStore = useUserStatsStore();
const trashStore = useTrashStore();
const diskAnalyzerStore = useDiskAnalyzerStore();
const userSettingsStore = useUserSettingsStore();
const isSelectByPatternOpen = ref(false);
const terminalsStore = useTerminalsStore();
const dirSizesStore = useDirSizesStore();
const userLayoutStore = useUserLayoutStore();
const paneRefsMap = ref<Map<string, FileBrowserInstance>>(new Map());
const singlePaneRef = ref<FileBrowserInstance | null>(null);
const globalSearchViewRef = ref<GlobalSearchViewInstance | null>(null);
const isSearchSelectionActive = ref(false);
const selectedEntries = ref<DirEntry[]>([]);
const currentDirEntry = ref<DirEntry | null>(null);
const activeTabId = ref<string | null>(null);

watch(
	() => workspacesStore.currentTabGroup,
	() => {
		const currentTabIds = new Set(workspacesStore.currentTabGroup?.map((tab) => tab.id) || []);

		for (const tabId of paneRefsMap.value.keys()) {
			if (!currentTabIds.has(tabId)) {
				paneRefsMap.value.delete(tabId);
			}
		}
	}
);

const currentLayout = computed<Layout>(() => {
	return userLayoutStore.layout;
});

const isSplitView = computed(() => {
	return (workspacesStore.currentTabGroup?.length ?? 0) > 1;
});

/**
 * En una columna por vez los dos paneles de la vista dividida no entran uno
 * al lado del otro —quedaban dos tiras de 120 píxeles—: se apilan, uno arriba
 * del otro, con el mismo tirador para repartir el alto.
 */
const { isOneColumn } = useWindowColumns();
const panesDirection = computed(() => (isOneColumn.value ? 'vertical' : 'horizontal'));

// Cuando una vista overlay (búsqueda, papelera, ajustes) tapa los paneles, se
// los marca `inert`: así el Tab desde el overlay no se cuela a los paneles
// ocultos de abajo y los lectores de pantalla no los anuncian.
const anyOverlayOpen = computed(
	() =>
		globalSearchStore.isOpen ||
		trashStore.isOpen ||
		diskAnalyzerStore.isOpen ||
		userSettingsStore.isOpen
);

const currentActivePath = computed(() => {
	return currentDirEntry.value?.path;
});

const wasSplitViewBeforeSearch = ref(false);

watch(
	() => globalSearchStore.isOpen,
	(isOpen) => {
		if (isOpen) {
			// Las vistas overlay no conviven: abrir la búsqueda cierra las otras.
			trashStore.close();
			userSettingsStore.close();
			diskAnalyzerStore.close();
			wasSplitViewBeforeSearch.value = isSplitView.value;

			if (isSplitView.value) {
				workspacesStore.toggleSplitView();
			}
		} else {
			if (wasSplitViewBeforeSearch.value && !isSplitView.value) {
				workspacesStore.toggleSplitView();
			}

			if (isSearchSelectionActive.value) {
				isSearchSelectionActive.value = false;
				selectedEntries.value = [];
			}
		}
	}
);

// Y al revés: abrir la papelera cierra la búsqueda global.
watch(
	() => trashStore.isOpen,
	(isOpen) => {
		if (isOpen) {
			globalSearchStore.close();
			userSettingsStore.close();
			diskAnalyzerStore.close();
		}
	}
);

// Abrir los ajustes cierra la búsqueda y la papelera: son el mismo overlay.
watch(
	() => userSettingsStore.isOpen,
	(isOpen) => {
		if (isOpen) {
			globalSearchStore.close();
			trashStore.close();
			diskAnalyzerStore.close();
		}
	}
);

// El analizador de disco es otra vista overlay: abrirlo cierra las demás.
watch(
	() => diskAnalyzerStore.isOpen,
	(isOpen) => {
		if (isOpen) {
			globalSearchStore.close();
			trashStore.close();
			userSettingsStore.close();
		}
	}
);

function handleSelectionChange(entries: DirEntry[], tabId?: string) {
	if (entries.length > 0) {
		isSearchSelectionActive.value = false;
		globalSearchViewRef.value?.clearSelections?.();
		selectedEntries.value = entries;
		emit('update:selected-entries', entries);

		if (tabId) {
			activeTabId.value = tabId;

			paneRefsMap.value.forEach((pane, paneTabId) => {
				if (paneTabId !== tabId) {
					pane.clearSelection();
				}
			});
		}
	} else if (!isSearchSelectionActive.value && (!tabId || tabId === activeTabId.value)) {
		selectedEntries.value = [];
		emit('update:selected-entries', []);
	}
}

function handleSearchSelectionChange(entries: DirEntry[]) {
	if (entries.length > 0) {
		isSearchSelectionActive.value = true;
		selectedEntries.value = entries;
		emit('update:selected-entries', entries);

		paneRefsMap.value.forEach((pane) => {
			pane.clearSelection();
		});

		if (singlePaneRef.value) {
			singlePaneRef.value.clearSelection();
		}
	} else {
		isSearchSelectionActive.value = false;
		selectedEntries.value = [];
		emit('update:selected-entries', []);
	}
}

function handleCurrentDirChange(entry: DirEntry | null) {
	currentDirEntry.value = entry;
	emit('update:current-dir-entry', entry);
}

function handlePaneFocus(tabId: string) {
	activeTabId.value = tabId;
}

function setPaneRef(element: FileBrowserInstance | null, tabId: string) {
	if (element) {
		paneRefsMap.value.set(tabId, element);
	} else {
		paneRefsMap.value.delete(tabId);
	}
}

function getFilterState(pane: FileBrowserInstance): boolean {
	const state = pane.isFilterOpen;

	if (typeof state === 'object' && state !== null && 'value' in state) {
		return Boolean((state as { value: boolean }).value);
	}

	return Boolean(state);
}

function getActivePaneRef(): FileBrowserInstance | undefined {
	if (isSearchSelectionActive.value && globalSearchStore.isOpen) {
		const searchFileBrowser = globalSearchViewRef.value?.getActiveFileBrowser?.();

		if (searchFileBrowser) {
			return searchFileBrowser;
		}
	}

	if (!isSplitView.value) {
		const currentTabId = workspacesStore.currentTabGroup?.[0]?.id;

		if (currentTabId && paneRefsMap.value.has(currentTabId)) {
			return paneRefsMap.value.get(currentTabId);
		}

		return singlePaneRef.value || undefined;
	}

	if (activeTabId.value && paneRefsMap.value.has(activeTabId.value)) {
		return paneRefsMap.value.get(activeTabId.value);
	}

	const firstCurrentTabId = workspacesStore.currentTabGroup?.[0]?.id;

	if (firstCurrentTabId && paneRefsMap.value.has(firstCurrentTabId)) {
		return paneRefsMap.value.get(firstCurrentTabId);
	}

	return undefined;
}

function getPasteTargetPath(): string | undefined {
	if (isSplitView.value && activeTabId.value) {
		const activeTab = workspacesStore.currentTabGroup?.find((tab) => tab.id === activeTabId.value);

		if (activeTab?.path) {
			return activeTab.path;
		}
	}

	return workspacesStore.currentTabGroup?.[0]?.path;
}

async function handleGlobalSearchOpenEntry(entry: DirEntry) {
	const pane = getActivePaneRef();
	if (!pane) return;

	if (entry.is_dir && pane.navigateToPath) {
		await pane.navigateToPath(entry.path);
	} else if (entry.is_file && pane.openFile) {
		await pane.openFile(entry.path);
	}

	globalSearchStore.close();
}

function handleHiddenFilesShortcut() {
	if (isSplitView.value) {
		const tabGroup = workspacesStore.currentTabGroup;

		if (tabGroup) {
			for (const tab of tabGroup) {
				paneRefsMap.value.get(tab.id)?.toggleHiddenFiles?.();
			}

			return;
		}
	}

	const pane = getActivePaneRef() || singlePaneRef.value;
	pane?.toggleHiddenFiles?.();
}

function handleFilterShortcut() {
	if (!isSplitView.value) {
		const pane = singlePaneRef.value || Array.from(paneRefsMap.value.values())[0];

		if (pane) {
			pane.toggleFilter();
		}

		return;
	}

	const tabGroup = workspacesStore.currentTabGroup;

	if (!tabGroup || tabGroup.length < 2) return;

	const firstPane = paneRefsMap.value.get(tabGroup[0].id);
	const secondPane = paneRefsMap.value.get(tabGroup[1].id);

	if (!firstPane || !secondPane) return;

	const firstOpen = getFilterState(firstPane);
	const secondOpen = getFilterState(secondPane);

	if (!firstOpen && !secondOpen) {
		firstPane.openFilter();
	} else if (firstOpen && !secondOpen) {
		firstPane.closeFilter();
		setTimeout(() => {
			secondPane.openFilter();
		}, 50);
	} else {
		secondPane.closeFilter();
	}
}

function handleCopyShortcut() {
	const pane = getActivePaneRef();
	if (!pane) return;

	if (selectedEntries.value.length > 0) {
		pane.copyItems(selectedEntries.value);
	}
}

function handleCutShortcut() {
	const pane = getActivePaneRef();
	if (!pane) return;

	if (selectedEntries.value.length > 0) {
		pane.cutItems(selectedEntries.value);
	}
}

async function handlePasteShortcut() {
	const pane = getActivePaneRef();

	if (pane && clipboardStore.hasItems) {
		await pane.pasteItems(getPasteTargetPath());
	}
}

async function handlePasteToPane(paneIndex: number) {
	const tabGroup = workspacesStore.currentTabGroup;
	if (!tabGroup || !clipboardStore.hasItems) return;

	const tab = tabGroup[paneIndex];
	if (!tab) return;

	const pane = paneRefsMap.value.get(tab.id);

	if (pane) {
		await pane.pasteItems(tab.path);
	}
}

function handleSelectAllShortcut() {
	const pane = getActivePaneRef();

	if (pane) {
		pane.selectAll();
	}
}

function handleInvertSelectionShortcut() {
	getActivePaneRef()?.invertSelection();
}

function handleCopyPathShortcut() {
	getActivePaneRef()?.copySelectedPaths();
}

function handleShowPropertiesShortcut() {
	navigatorStore.requestOpenInfoPanel();
}

// Ancla la carpeta actual al sidebar. `currentActivePath` es la carpeta que se
// está viendo, siempre un directorio, así que `isFile` es `false`.
async function handleAddBookmarkShortcut() {
	if (currentActivePath.value) {
		await userStatsStore.addToFavorites(currentActivePath.value, false);
	}
}

function handleSelectByPatternShortcut() {
	isSelectByPatternOpen.value = true;
}

function handleSelectByPatternConfirm(pattern: string) {
	isSelectByPatternOpen.value = false;
	getActivePaneRef()?.selectByPattern(pattern);
}

async function handleUndoShortcut() {
	const pane = getActivePaneRef();

	if (pane) {
		await pane.undoLastOperation();
	}
}

async function handleRedoShortcut() {
	const pane = getActivePaneRef();

	if (pane) {
		await pane.redoLastOperation();
	}
}

async function handleDeleteShortcut() {
	// Con los ajustes o el analizador abiertos el overlay tapa los paneles: Supr
	// no debe ir a la selección oculta de abajo (mandarla a la papelera es
	// destructivo). `inert` no alcanza: el atajo escucha en el documento.
	if (userSettingsStore.isOpen || diskAnalyzerStore.isOpen) return;

	const pane = getActivePaneRef();
	if (!pane) return;

	if (selectedEntries.value.length > 0) {
		await pane.deleteItems(selectedEntries.value, true);
	}
}

async function handleDeletePermanentlyShortcut() {
	// Igual que arriba, y acá el borrado es permanente: más razón para no tocar
	// la selección oculta mientras un overlay tapa los paneles.
	if (userSettingsStore.isOpen || diskAnalyzerStore.isOpen) return;

	const pane = getActivePaneRef();
	if (!pane) return;

	if (selectedEntries.value.length > 0) {
		await pane.deleteItems(selectedEntries.value, false);
	}
}

function clearAllSelections() {
	selectedEntries.value = [];
	paneRefsMap.value.forEach((pane) => {
		pane.clearSelection();
	});

	if (singlePaneRef.value) {
		singlePaneRef.value.clearSelection();
	}
}

function handleEscapeKey(): boolean {
	const hasRekaDismissableLayers = document.querySelectorAll('[data-dismissable-layer]').length > 0;

	if (hasRekaDismissableLayers) {
		return false;
	}

	if (dismissalLayerStore.hasLayers) {
		return dismissalLayerStore.dismissTopLayer();
	}

	if (clipboardStore.hasItems) {
		clipboardStore.clearClipboard();
		return true;
	}

	if (selectedEntries.value.length > 0) {
		clearAllSelections();
		return true;
	}

	// La búsqueda global, última: Escape va sacando una capa por vez, y la
	// selección hecha dentro de la búsqueda tiene que poder limpiarse sin que
	// el panel se cierre de paso. Va acá porque el panel tapa el contenido
	// entero y salir tenía una sola puerta, la cruz de adentro.
	if (userSettingsStore.isOpen) {
		userSettingsStore.close();
		return true;
	}

	if (trashStore.isOpen) {
		trashStore.close();
		return true;
	}

	if (globalSearchStore.isOpen) {
		globalSearchStore.close();
		return true;
	}

	return false;
}

function hasSelectedItems(): boolean {
	return selectedEntries.value.length > 0;
}

async function openTerminalWithOptions(asAdmin: boolean) {
	if (!currentActivePath.value) return;

	const defaultTerminal = terminalsStore.terminals[0];
	if (!defaultTerminal) return;

	await terminalsStore.openTerminal(currentActivePath.value, defaultTerminal.id, asAdmin);
}

async function handleOpenNewTabShortcut() {
	await workspacesStore.openNewTabGroup(currentActivePath.value);
}

// Ruta de la pestaña enfocada: en vista dividida `currentActivePath` es la de la
// última navegación, no la del panel enfocado.
function getFocusedPanePath(): string | undefined {
	if (isSplitView.value && activeTabId.value) {
		const activeTab = workspacesStore.currentTabGroup?.find((tab) => tab.id === activeTabId.value);

		if (activeTab?.path) {
			return activeTab.path;
		}
	}

	return currentActivePath.value;
}

async function handleOpenNewWindowShortcut() {
	try {
		await invoke('open_new_window', { path: getFocusedPanePath() });
	} catch (error) {
		toast.error({
			title: 'notifications.failedToOpenNewWindow',
			description: String(error),
		});
	}
}

async function handleOpenTerminalShortcut() {
	await openTerminalWithOptions(false);
}

async function handleOpenTerminalAdminShortcut() {
	await openTerminalWithOptions(true);
}

function switchToPane(paneIndex: number): boolean {
	if (!isSplitView.value) return false;

	const tabGroup = workspacesStore.currentTabGroup;

	if (!tabGroup?.[paneIndex]) return false;

	const targetTab = tabGroup[paneIndex];
	activeTabId.value = targetTab.id;

	paneRefsMap.value.forEach((pane, tabId) => {
		if (tabId !== targetTab.id) {
			pane.clearSelection();
		}
	});

	const targetPane = paneRefsMap.value.get(targetTab.id);

	if (targetPane?.selectFirstEntry) {
		targetPane.selectFirstEntry();
	}

	return true;
}

function callActivePaneMethod(
	method: keyof Pick<
		FileBrowserInstance,
		| 'navigateUp'
		| 'navigateDown'
		| 'navigateLeft'
		| 'navigateRight'
		| 'openSelected'
		| 'navigateBack'
		| 'zoomIn'
		| 'zoomOut'
		| 'zoomReset'
	>
): boolean {
	// Con el analizador abierto los paneles están tapados pero su selección sigue
	// viva: no hay que mandarles navegación ni «abrir» desde el documento, o
	// Enter sobre un bloque del analizador terminaría abriendo la selección
	// oculta del navegador en vez de entrar a la carpeta del bloque.
	if (diskAnalyzerStore.isOpen) return false;

	if (dismissalLayerStore.hasLayers) return false;

	const hasRekaDismissableLayers = document.querySelectorAll('[data-dismissable-layer]').length > 0;

	if (hasRekaDismissableLayers) return false;

	const pane = getActivePaneRef();

	if (pane?.[method]) {
		pane[method]?.();
		return true;
	}

	return false;
}

function switchTabGroup(step: 1 | -1): boolean {
	const workspace = workspacesStore.currentWorkspace;
	const count = workspace?.tabGroups?.length ?? 0;

	if (!workspace || count < 2) return false;

	const current = workspace.currentTabGroupIndex || 0;
	workspacesStore.setCurrentTabGroupIndex((current + step + count) % count);

	return true;
}

function closeCurrentTab(): boolean {
	const tabGroup = workspacesStore.currentTabGroup;

	// Con una sola pestaña, cerrarla la reabriría en el inicio: no se hace nada.
	if (!tabGroup || (workspacesStore.currentWorkspace?.tabGroups?.length ?? 0) < 2) return false;

	void workspacesStore.closeTabGroup(tabGroup);

	return true;
}

function runOnActivePane(
	method: 'refresh' | 'navigateToParent' | 'goBack' | 'goForward' | 'navigateToHome'
) {
	void getActivePaneRef()?.[method]();
}

function registerShortcutHandlers() {
	// `toggleGlobalSearch` estaba **definido** —Ctrl+Shift+F, con su etiqueta
	// traducida y editable desde los ajustes de atajos— y nunca se le registró
	// un manejador, así que la tecla no hacía nada. Es la misma mitad que
	// faltaba del botón de la barra: la búsqueda global tenía todo salvo algo
	// que la llamara.
	shortcutsStore.registerHandler('toggleGlobalSearch', () => {
		globalSearchStore.toggle();
	});
	shortcutsStore.registerHandler('toggleHiddenFiles', handleHiddenFilesShortcut);
	shortcutsStore.registerHandler('toggleFilter', handleFilterShortcut);
	shortcutsStore.registerHandler('copy', handleCopyShortcut);
	shortcutsStore.registerHandler('cut', handleCutShortcut);
	shortcutsStore.registerHandler('paste', handlePasteShortcut);
	shortcutsStore.registerHandler('selectAll', handleSelectAllShortcut);
	shortcutsStore.registerHandler('invertSelection', handleInvertSelectionShortcut);
	shortcutsStore.registerHandler('selectByPattern', handleSelectByPatternShortcut);
	shortcutsStore.registerHandler('copyPath', handleCopyPathShortcut, {
		checkItemSelected: hasSelectedItems,
	});
	shortcutsStore.registerHandler('showProperties', handleShowPropertiesShortcut);
	shortcutsStore.registerHandler('addBookmark', handleAddBookmarkShortcut);
	shortcutsStore.registerHandler('undo', handleUndoShortcut);
	shortcutsStore.registerHandler('redo', handleRedoShortcut);
	shortcutsStore.registerHandler('zoomIn', () => callActivePaneMethod('zoomIn'));
	shortcutsStore.registerHandler('zoomOut', () => callActivePaneMethod('zoomOut'));
	shortcutsStore.registerHandler('zoomReset', () => callActivePaneMethod('zoomReset'));
	shortcutsStore.registerHandler('delete', handleDeleteShortcut);
	shortcutsStore.registerHandler('deletePermanently', handleDeletePermanentlyShortcut);
	shortcutsStore.registerHandler(
		'rename',
		() => {
			const pane = getActivePaneRef();

			if (pane && selectedEntries.value.length > 1) {
				pane.startBatchRename?.(selectedEntries.value);
			} else if (pane && selectedEntries.value.length > 0) {
				pane.startRename(selectedEntries.value[0]);
			}
		},
		{ checkItemSelected: hasSelectedItems }
	);
	shortcutsStore.registerHandler('escape', handleEscapeKey);
	shortcutsStore.registerHandler('openNewTab', handleOpenNewTabShortcut);
	shortcutsStore.registerHandler('openNewWindow', handleOpenNewWindowShortcut);
	shortcutsStore.registerHandler('openTerminal', handleOpenTerminalShortcut);
	shortcutsStore.registerHandler('openTerminalAdmin', handleOpenTerminalAdminShortcut);
	shortcutsStore.registerHandler('navigateUp', () => callActivePaneMethod('navigateUp'));
	shortcutsStore.registerHandler('navigateDown', () => callActivePaneMethod('navigateDown'));
	shortcutsStore.registerHandler('navigateLeft', () => callActivePaneMethod('navigateLeft'));
	shortcutsStore.registerHandler('navigateRight', () => callActivePaneMethod('navigateRight'));
	shortcutsStore.registerHandler('openSelected', () => callActivePaneMethod('openSelected'), {
		checkItemSelected: hasSelectedItems,
	});
	shortcutsStore.registerHandler('navigateBack', () => callActivePaneMethod('navigateBack'));
	shortcutsStore.registerHandler('switchToLeftPane', () => switchToPane(0));
	shortcutsStore.registerHandler('switchToRightPane', () => switchToPane(1));
	shortcutsStore.registerHandler('toggleSplitView', () => {
		workspacesStore.toggleSplitView();
	});
	shortcutsStore.registerHandler(
		'toggleQuickView',
		() => {
			const entry = selectedEntries.value[selectedEntries.value.length - 1];

			if (entry?.is_file) {
				void quickViewStore.toggleQuickView(entry.path);
			}
		},
		{ checkItemSelected: hasSelectedItems }
	);
	shortcutsStore.registerHandler('newFolder', () => {
		getActivePaneRef()?.openNewItemDialog('directory');
	});
	shortcutsStore.registerHandler('closeTab', closeCurrentTab);
	shortcutsStore.registerHandler('nextTab', () => switchTabGroup(1));
	shortcutsStore.registerHandler('previousTab', () => switchTabGroup(-1));
	shortcutsStore.registerHandler('reload', () => runOnActivePane('refresh'));
	shortcutsStore.registerHandler('goUp', () => runOnActivePane('navigateToParent'));
	shortcutsStore.registerHandler('goBackHistory', () => runOnActivePane('goBack'));
	shortcutsStore.registerHandler('goForwardHistory', () => runOnActivePane('goForward'));
	shortcutsStore.registerHandler('goHome', () => runOnActivePane('navigateToHome'));
}

onMounted(() => {
	registerShortcutHandlers();

	// Recover any in-progress directory size calculations from backend
	dirSizesStore.recoverActiveCalculations();
});
</script>

<template>
	
  <div class="h-full min-h-0 w-full flex flex-col">
		<!-- Los dos envoltorios llevaban sólo el nombre: no hay ninguna regla en
		     la hoja que los toque, así que eran bloques de alto automático y la
		     cadena de altos se cortaba acá. Todo lo de abajo —el grupo de
		     paneles, cada panel, el navegador, su `ScrollArea`— pide su alto con
		     `h-full`, y contra un `auto` eso vuelve a ser `auto`: el que
		     desplaza crecía hasta el alto de su contenido y se quedaba sin nada
		     que desplazar. De ahí salieron los `calc(100vh - …)` de las dos
		     vistas, que son el alto de la ventana menos lo que alguien contó a
		     mano que ocupa lo de alrededor.
		     Con el alto repartido por `flex`, el número deja de hacer falta.
		     El contenedor **no** es `flex`: adentro conviven la búsqueda global
		     y los paneles, y hoy la búsqueda tapa a los paneles por flujo
		     normal más el recorte de `overflow-hidden`. Volverlo columna los
		     pondría a repartirse el alto, que es otro cambio. -->
		<div class="navigator-page__panes-wrapper flex min-h-0 flex-1 flex-col">
			<div class="navigator-page__panes-container min-h-0 flex-1 overflow-hidden">
				<GlobalSearchView ref="globalSearchViewRef" v-show="globalSearchStore.isOpen"
					class="flex-1" @close="globalSearchStore.close()"
					@open-entry="handleGlobalSearchOpenEntry" @update:selected-entries="handleSearchSelectionChange" />
				<TrashView v-show="trashStore.isOpen" class="flex-1" @close="trashStore.close()" />
				<DiskAnalyzerView v-show="diskAnalyzerStore.isOpen" class="flex-1" @close="diskAnalyzerStore.close()" />
				<SettingsView v-show="userSettingsStore.isOpen" class="flex-1" @close="userSettingsStore.close()" />
				<ResizablePanelGroup :direction="panesDirection" class="navigator-page__panes"
					:inert="anyOverlayOpen">
					<template v-if="workspacesStore.currentTabGroup && isSplitView">
						<template v-for="(tab, index) in workspacesStore.currentTabGroup" :key="tab.id">
							<ResizablePanel :default-size="50" :min-size="15" @mousedown="handlePaneFocus(tab.id)">
								<FileBrowserComponent :ref="(el) => setPaneRef(el as FileBrowserInstance, tab.id)" :tab="tab"
									:pane-index="index" :layout="currentLayout" class="navigator-page__pane rounded-corner-l border border-ui-line bg-ui-surface/70 overflow-hidden"
									@update:selected-entries="(entries) => handleSelectionChange(entries, tab.id)"
									@update:current-dir-entry="handleCurrentDirChange" />
							</ResizablePanel>
							<ResizableHandle v-if="index === 0" with-handle />
						</template>
					</template>
					<template v-else-if="workspacesStore.currentTabGroup">
						<ResizablePanel :default-size="100">
							<FileBrowserComponent :key="workspacesStore.currentTabGroup[0].id"
								:ref="(el) => setPaneRef(el as FileBrowserInstance, workspacesStore.currentTabGroup![0].id)"
								:tab="workspacesStore.currentTabGroup[0]" :pane-index="0" :layout="currentLayout"
								toolbar-teleport-target=".window-path-teleport-target"
								class="navigator-page__pane rounded-corner-l border border-ui-line bg-ui-surface/70 overflow-hidden"
								@update:selected-entries="(entries) => handleSelectionChange(entries, workspacesStore.currentTabGroup![0].id)"
								@update:current-dir-entry="handleCurrentDirChange" />
						</ResizablePanel>
					</template>
					<ResizablePanel v-else :default-size="100">
						<FileBrowserComponent ref="singlePaneRef" :layout="currentLayout"
							toolbar-teleport-target=".window-path-teleport-target" class="navigator-page__pane rounded-corner-l border border-ui-line bg-ui-surface/70 overflow-hidden"
							@update:selected-entries="(entries) => handleSelectionChange(entries)"
							@update:current-dir-entry="handleCurrentDirChange" />
					</ResizablePanel>
				</ResizablePanelGroup>
			</div>
			<ClipboardToolbarComponent :current-path="currentActivePath" :is-split-view="isSplitView"
				:pane1-path="workspacesStore.currentTabGroup?.[0]?.path"
				:pane2-path="workspacesStore.currentTabGroup?.[1]?.path" @paste="handlePasteShortcut"
				@paste-to-pane="handlePasteToPane" />
		</div>
		<SelectByPatternDialogComponent v-model:open="isSelectByPatternOpen"
			@confirm="handleSelectByPatternConfirm" />
  </div>
</template>