// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

import { invoke } from '@tauri-apps/api/core';
import { basename } from '@tauri-apps/api/path';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { LazyStore } from '@tauri-apps/plugin-store';
import { useI18n } from '@vasakgroup/tauri-plugin-i18n';
import { defineStore } from 'pinia';
import type { ComputedRef } from 'vue';
import { computed, ref, watch } from 'vue';
import { DEFAULT_ICON_SCALE } from '@/composables/file-browser/icon-scale';
import { useNavigatorStore } from '@/stores/runtime/navigator';
import {
	migrateWorkspacesStorage,
	parseWorkspaces,
	WORKSPACES_SCHEMA_VERSION,
	WORKSPACES_SCHEMA_VERSION_KEY,
} from '@/stores/scheme/workspaces';
import { useUserPathsStore } from '@/stores/storage/user-paths';
import { interpolar } from '@/tools/interpolar';
import type { DirEntry } from '@/types/dir-entry';
import type { Tab, TabGroup, Workspace } from '@/types/workspaces';
import clone from '@/utils/clone';
import { useDebounceFn } from '@/utils/debounce';
import { replacePathPrefix } from '@/utils/path';
import uniqueId from '@/utils/unique-id';

export const useWorkspacesStore = defineStore('workspaces', () => {
	const { t } = useI18n();
	const userPathsStore = useUserPathsStore();
	const navigatorStore = useNavigatorStore();

	const workspacesStorage = ref<LazyStore | null>(null);
	const isInitialized = ref(false);
	const workspaces = ref<Workspace[]>(createDefaultWorkspaces());

	const primaryWorkspace: ComputedRef<Workspace | null> = computed(
		() => workspaces.value?.find((workspace) => workspace.isPrimary) || null
	);

	const currentWorkspace: ComputedRef<Workspace | null> = computed(
		() => workspaces.value?.find((workspace) => workspace.isCurrent) || null
	);

	const currentTabGroup: ComputedRef<TabGroup | null> = computed(
		() =>
			currentWorkspace?.value?.tabGroups[currentWorkspace?.value?.currentTabGroupIndex || 0] || null
	);

	const currentTab: ComputedRef<Tab | null> = computed(() => {
		const tabGroup = currentTabGroup?.value;
		if (!tabGroup?.length) {
			return null;
		}

		const index = currentWorkspace?.value?.currentTabIndex ?? 0;
		return tabGroup[index] ?? tabGroup[0] ?? null;
	});

	const tabGroupCount: ComputedRef<number> = computed(
		() => currentWorkspace.value?.tabGroups?.length || 0
	);

	const tabs: ComputedRef<Tab[]> = computed(() => currentWorkspace.value?.tabGroups?.flat() || []);

	watch(
		() => currentWorkspace?.value?.tabGroups?.length,
		(value) => {
			if (value === 0) {
				void preloadDefaultTab();
			}
		}
	);

	function getCurrentTabGroup(workspace: Workspace) {
		return workspace.tabGroups[workspace.currentTabGroupIndex || 0];
	}

	function getTabGroupIndex(workspace: Workspace | null, tabGroup: TabGroup): number | undefined {
		return workspace?.tabGroups?.findIndex((_tabGroup: TabGroup) =>
			_tabGroup.some((_tab: Tab) => _tab.id === tabGroup[0].id)
		);
	}

	function createDefaultWorkspaces(): Workspace[] {
		return [
			{
				id: 0,
				isPrimary: true,
				isCurrent: true,
				name: 'primary',
				actions: [],
				tabGroups: [],
				currentTabGroupIndex: 0,
				currentTabIndex: 0,
			},
		];
	}

	async function createNewTab(path?: string): Promise<Tab> {
		const tabPath = path || userPathsStore.userPaths.homeDir;
		let tabName: string;

		try {
			tabName = await basename(tabPath);
		} catch {
			tabName = tabPath;
		}

		return {
			id: uniqueId(),
			name: tabName,
			path: tabPath,
			type: 'directory',
			paneWidth: 100,
			filterQuery: '',
			iconScale: DEFAULT_ICON_SCALE,
			dirEntries: [],
			selectedDirEntries: [],
		};
	}

	async function preloadDefaultTab() {
		await addNewTabGroup();

		if (currentTabGroup.value) {
			void openTabGroup(currentTabGroup.value);
		}
	}

	function addTabGroup(tabGroup: Tab[]) {
		currentWorkspace.value?.tabGroups?.push(tabGroup);
	}

	async function closeTabGroup(tabGroup: Tab[]) {
		if (tabGroupCount.value <= 1) {
			await closeAllTabGroups();
			return;
		}

		const initialCurrentTabGroupIndex = currentWorkspace.value?.currentTabGroupIndex ?? -1;
		const isInitialClosingTabGroupCurrent = currentTabGroup.value?.[0]?.id === tabGroup[0].id;
		const initialClosingTabGroupIndex = currentWorkspace.value?.tabGroups?.findIndex(
			(_tabGroup) => _tabGroup[0].id === tabGroup[0].id
		);
		const initialLastTabIndex = tabGroupCount.value - 1;

		if (typeof initialClosingTabGroupIndex === 'number' && initialClosingTabGroupIndex !== -1) {
			const previousTabGroupIndex = Math.max(0, initialClosingTabGroupIndex);
			currentWorkspace.value?.tabGroups?.splice(initialClosingTabGroupIndex, 1);
			setCurrentTabGroupAfterClosing({
				initialCurrentTabGroupIndex,
				isInitialClosingTabGroupCurrent,
				initialLastTabIndex,
				previousTabGroupIndex,
				initialClosingTabGroupIndex,
			});
		}
	}

	async function closeAllTabGroups() {
		if (!currentWorkspace.value) {
			return;
		}

		const newTab = await createNewTab();
		const newTabGroup = [newTab];
		currentWorkspace.value.tabGroups = [newTabGroup];
		currentWorkspace.value.currentTabGroupIndex = 0;
		currentWorkspace.value.currentTabIndex = 0;
		try {
			await openTabGroup(newTabGroup);
		} catch (error) {
			const errorMessage = error instanceof Error ? error.message : String(error);
			console.error(`Failed to open new tab group: ${errorMessage}`);
		}
	}

	async function closeOtherTabGroups(keepTabGroup?: Tab[]) {
		if (!currentWorkspace.value) {
			return;
		}

		const tabGroupToKeep = keepTabGroup || currentTabGroup.value;

		if (!tabGroupToKeep) {
			return;
		}

		const tabGroupCopy = [...tabGroupToKeep];
		currentWorkspace.value.tabGroups = [tabGroupCopy];
		currentWorkspace.value.currentTabGroupIndex = 0;
		currentWorkspace.value.currentTabIndex = 0;
		try {
			await openTabGroup(tabGroupCopy);
		} catch (error) {
			const errorMessage = error instanceof Error ? error.message : String(error);
			console.error(`Failed to open kept tab group: ${errorMessage}`);
		}
	}

	function setCurrentTabGroupAfterClosing(params: {
		initialCurrentTabGroupIndex: number;
		isInitialClosingTabGroupCurrent: boolean;
		initialLastTabIndex: number;
		previousTabGroupIndex: number;
		initialClosingTabGroupIndex: number;
	}) {
		const {
			initialCurrentTabGroupIndex,
			isInitialClosingTabGroupCurrent,
			initialLastTabIndex,
			previousTabGroupIndex,
			initialClosingTabGroupIndex,
		} = params;

		if (isInitialClosingTabGroupCurrent) {
			if (initialClosingTabGroupIndex < tabGroupCount.value) {
				setCurrentTabGroupIndex(previousTabGroupIndex);
				setCurrentTabIndex(0);
			} else {
				setCurrentTabGroupIndex(previousTabGroupIndex - 1);
				setCurrentTabIndex(0);
			}
		} else {
			if (initialClosingTabGroupIndex < initialCurrentTabGroupIndex) {
				if (initialCurrentTabGroupIndex === initialLastTabIndex) {
					setCurrentTabGroupIndex(tabGroupCount.value - 1);
					setCurrentTabIndex(0);
				}
			}
		}
	}

	function closeTab(workspace: Workspace, tabGroupIndex: number, tabIndex: number) {
		const tabGroup = workspace.tabGroups[tabGroupIndex];

		if (tabGroup) {
			workspace.tabGroups[tabGroupIndex] = tabGroup.filter((_, i) => i !== tabIndex);
			setCurrentTabIndex(0);
		}
	}

	async function addNewTabGroup(path?: string) {
		const newTab = await createNewTab(path);
		const newTabGroup = [newTab];
		addTabGroup(newTabGroup);
		return newTabGroup;
	}

	async function openNewTabGroup(path?: string) {
		const newTabGroup = await addNewTabGroup(path);
		void openTabGroup(newTabGroup);
	}

	function setTabFilterQuery(tab: Tab, filterQuery: string) {
		tab.filterQuery = filterQuery;
	}

	function setCurrentTabGroupIndex(newTabGroupGroupIndex: number) {
		const index = Math.max(0, newTabGroupGroupIndex);

		if (currentWorkspace.value?.tabGroups[index]) {
			currentWorkspace.value.currentTabGroupIndex = index;
		}
	}

	function setCurrentTabIndex(newTabGroupIndex: number) {
		const index = Math.max(0, newTabGroupIndex);

		if (currentWorkspace.value) {
			currentWorkspace.value.currentTabIndex = index;
		}
	}

	async function setTabs(tabGroups: TabGroup[]) {
		let currentTabGroupId = '';

		if (!tabGroups.length) {
			return;
		}

		if (currentTabGroup.value) {
			currentTabGroupId = currentTab?.value?.id ?? '';
		}

		if (currentWorkspace.value) {
			currentWorkspace.value.tabGroups = tabGroups;
		}

		const newCurrentTabGroupIndex =
			currentWorkspace.value?.tabGroups?.findIndex((_tabGroup) =>
				_tabGroup.some((tab) => tab.id === currentTabGroupId)
			) ?? -1;
		setCurrentTabGroupIndex(newCurrentTabGroupIndex);
	}

	async function loadTabGroupDirEntries(tabGroup: TabGroup) {
		await Promise.all(
			tabGroup.map(async (tab: Tab) => {
				if (tab.type === 'directory') {
					const dirEntries = await getDirEntries({ path: tab.path });
					tab.dirEntries = dirEntries;
				}
			})
		);
	}

	async function openTabGroup(tabGroup: TabGroup) {
		try {
			const tabGroupIndex = getTabGroupIndex(currentWorkspace.value, tabGroup);

			if (
				typeof tabGroupIndex !== 'number' ||
				tabGroupIndex === -1 ||
				!checkTabGroupExists(tabGroup)
			) {
				throw Error(t('errors.tabMissing'));
			}

			setCurrentTabGroupIndex(tabGroupIndex);
			await loadTabGroupDirEntries(tabGroup);
			void updateInfoPanel(tabGroup);
		} catch (error) {
			// El envoltorio también va traducido: envolver un mensaje traducido en
			// un texto en inglés deja la mitad de la frase sin traducir, que es peor
			// que no traducir nada.
			const errorMessage = error instanceof Error ? error.message : String(error);
			throw Error(interpolar(t('errors.couldNotOpenTab'), errorMessage));
		}
	}

	async function updateInfoPanel(tabGroup: TabGroup) {
		const dirEntry = await getDirEntry({ path: tabGroup[0].path });
		await navigatorStore.updateInfoPanel(dirEntry);
	}

	function checkTabGroupExists(tabGroup: TabGroup) {
		return tabGroup.some((tab) => tabs.value.some((_tab: Tab) => _tab.id === tab.id));
	}

	async function getDirEntry(params: { path: string | null }): Promise<DirEntry | null> {
		try {
			if (!params.path) {
				return null;
			}

			const dirEntry = (await invoke('get_dir_entry', { path: params.path })) satisfies DirEntry;
			return dirEntry;
		} catch {
			return null;
		}
	}

	async function getDirEntries(params: { path: string }): Promise<DirEntry[]> {
		try {
			const dirEntries = (await invoke('get_dir_entries', {
				path: params.path,
			})) satisfies DirEntry[];
			return dirEntries;
		} catch {
			return [];
		}
	}

	function isTabGroupSplit(tabGroup: TabGroup | undefined): boolean {
		return (tabGroup?.length ?? 0) > 1;
	}

	function toggleSplitView() {
		if (!currentWorkspace.value) return;
		const workspace = currentWorkspace.value;
		const tabGroup = getCurrentTabGroup(workspace);
		if (!tabGroup) return;

		if (isTabGroupSplit(tabGroup)) {
			disableSplitView(workspace, tabGroup);
		} else {
			enableSplitView(workspace, tabGroup);
		}
	}

	function disableSplitView(workspace: Workspace, tabGroup: TabGroup) {
		closeTab(workspace, workspace.currentTabGroupIndex, tabGroup.length - 1);
		const remaining = workspace.tabGroups[workspace.currentTabGroupIndex || 0];
		if (remaining) adjustSplitViewPanes(remaining);
	}

	function enableSplitView(workspace: Workspace, tabGroup: TabGroup) {
		if (tabGroup.length >= 2) return;
		splitTabGroup(workspace, tabGroup);
		const updated = workspace.tabGroups[workspace.currentTabGroupIndex || 0];
		if (updated) adjustSplitViewPanes(updated);
	}

	function splitTabGroup(workspace: Workspace, tabGroup: TabGroup) {
		const source = tabGroup[0];
		const newTab: Tab = {
			...clone(source),
			id: uniqueId(),
			dirEntries: [],
			selectedDirEntries: [],
		};
		const index = workspace.currentTabGroupIndex || 0;
		workspace.tabGroups[index] = [...tabGroup, newTab];
	}

	function adjustSplitViewPanes(tabGroup: TabGroup) {
		tabGroup.forEach((tab: Tab) => {
			tab.paneWidth = Math.round(100 / (tabGroup.length || 1));
		});
	}

	const lastRenamedPath = ref<{
		oldPath: string;
		newPath: string;
	} | null>(null);
	const lastDeletedPaths = ref<string[] | null>(null);

	function handlePathRenamed(oldPath: string, newPath: string) {
		for (const workspace of workspaces.value) {
			for (const tabGroup of workspace.tabGroups) {
				for (const tab of tabGroup) {
					const updatedPath = replacePathPrefix(tab.path, oldPath, newPath);

					if (updatedPath !== null) {
						tab.path = updatedPath;
						const pathParts = updatedPath.split('/').filter(Boolean);
						tab.name = pathParts[pathParts.length - 1] || updatedPath;
					}
				}
			}
		}

		lastRenamedPath.value = {
			oldPath,
			newPath,
		};
	}

	function handlePathsDeleted(paths: string[]) {
		const homePath = userPathsStore.userPaths.homeDir;
		const homePathParts = homePath.split('/').filter(Boolean);
		const homeName = homePathParts[homePathParts.length - 1] || homePath;

		for (const workspace of workspaces.value) {
			for (const tabGroup of workspace.tabGroups) {
				for (const tab of tabGroup) {
					const isAffected = paths.some(
						(deletedPath) => tab.path === deletedPath || tab.path.startsWith(`${deletedPath}/`)
					);

					if (isAffected) {
						tab.path = homePath;
						tab.name = homeName;
					}
				}
			}
		}

		lastDeletedPaths.value = paths;
	}

	async function initStorage() {
		try {
			if (!workspacesStorage.value) {
				workspacesStorage.value = new LazyStore(
					userPathsStore.customPaths.appUserDataWorkspacesPath
				);
				await workspacesStorage.value.save();
			}
		} catch (error) {
			console.error('Failed to initialize workspaces storage:', error);
		}
	}

	// Sólo la ventana principal persiste y restaura el espacio de trabajo: las
	// ventanas `fm-*` pisarían la misma clave `workspaces`.
	const isMainWindow = () => getCurrentWindow().label === 'main';

	async function loadWorkspaces() {
		if (!isMainWindow()) {
			return false;
		}

		try {
			const storedWorkspacesValue = await workspacesStorage.value?.get<unknown>('workspaces');
			const storedCurrentTabGroupIndex =
				await workspacesStorage.value?.get<number>('currentTabGroupIndex');
			const storedWorkspaces = storedWorkspacesValue
				? parseWorkspaces(storedWorkspacesValue)
				: null;

			if (!storedWorkspaces) {
				return false;
			}

			workspaces.value = storedWorkspaces;

			if (
				typeof storedCurrentTabGroupIndex === 'number' &&
				Number.isFinite(storedCurrentTabGroupIndex)
			) {
				setCurrentTabGroupIndex(storedCurrentTabGroupIndex);
			}

			return true;
		} catch (error) {
			console.error('Failed to load workspaces:', error);
			return false;
		}
	}

	async function saveWorkspaces() {
		if (!isMainWindow()) {
			return;
		}

		try {
			if (workspacesStorage.value && isInitialized.value) {
				const workspacesToSave = workspaces.value.map((workspace) => ({
					...workspace,
					tabGroups: workspace.tabGroups.map((tabGroup) =>
						tabGroup.map((tab) => ({
							...tab,
							dirEntries: [],
							selectedDirEntries: [],
						}))
					),
				}));

				await workspacesStorage.value.set(WORKSPACES_SCHEMA_VERSION_KEY, WORKSPACES_SCHEMA_VERSION);
				await workspacesStorage.value.set('workspaces', workspacesToSave);
				await workspacesStorage.value.set(
					'currentTabGroupIndex',
					currentWorkspace.value?.currentTabGroupIndex ?? 0
				);
				await workspacesStorage.value.save();
			}
		} catch (error) {
			console.error('Failed to save workspaces:', error);
		}
	}

	const debouncedSaveWorkspaces = useDebounceFn(saveWorkspaces, 300);

	watch(
		() => workspaces.value,
		() => {
			debouncedSaveWorkspaces();
		},
		{ deep: true }
	);

	// Ventanas `fm-*`: arrancan con exactamente las pestañas pedidas (un grupo
	// por ruta; o una sola home si no hay), fijadas de una vez. Pasa de 0 a N
	// grupos en un paso, así el `watch` de `tabGroups.length` no agrega una home
	// de más ni hay orden de carrera con `preloadDefaultTab`.
	async function seedInitialTabGroups(paths: string[]) {
		const workspace = currentWorkspace.value;

		if (!workspace) {
			return;
		}

		const groups: TabGroup[] = [];

		for (const path of paths.length > 0 ? paths : [undefined]) {
			groups.push([await createNewTab(path)]);
		}

		workspace.tabGroups = groups;
		workspace.currentTabGroupIndex = 0;
		workspace.currentTabIndex = 0;
	}

	async function init(initialPaths?: string[]) {
		try {
			await initStorage();

			if (workspacesStorage.value) {
				await migrateWorkspacesStorage(workspacesStorage.value);
			}

			if (!initialPaths) {
				const loaded = await loadWorkspaces();

				if (!loaded) {
					await preloadDefaultTab();
				}
			}

			if (!currentWorkspace.value) {
				const firstWorkspace = workspaces.value[0];
				if (firstWorkspace) {
					firstWorkspace.isCurrent = true;
				}
			}

			if (initialPaths) {
				await seedInitialTabGroups(initialPaths);
			}

			if (!currentWorkspace.value?.tabGroups?.length) {
				await preloadDefaultTab();
			}

			if (
				currentWorkspace.value &&
				!currentTabGroup.value &&
				currentWorkspace.value.tabGroups.length > 0
			) {
				currentWorkspace.value.currentTabGroupIndex = 0;
				currentWorkspace.value.currentTabIndex = 0;
			}

			isInitialized.value = true;

			if (currentTabGroup.value) {
				await openTabGroup(currentTabGroup.value);
			}
		} catch (error) {
			console.error('Failed to initialize workspaces:', error);
			isInitialized.value = true;
		}
	}

	return {
		workspaces,
		primaryWorkspace,
		currentWorkspace,
		tabs,
		currentTabGroup,
		currentTab,
		init,
		addNewTabGroup,
		openNewTabGroup,
		preloadDefaultTab,
		getDirEntry,
		openTabGroup,
		closeTabGroup,
		setCurrentTabGroupIndex,
		closeAllTabGroups,
		closeOtherTabGroups,
		setTabs,
		toggleSplitView,
		setTabFilterQuery,
		lastRenamedPath,
		handlePathRenamed,
		lastDeletedPaths,
		handlePathsDeleted,
	};
});
