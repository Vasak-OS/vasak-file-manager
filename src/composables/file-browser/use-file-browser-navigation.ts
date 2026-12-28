// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

import { invoke } from '@tauri-apps/api/core';
import type { UnlistenFn } from '@tauri-apps/api/event';
import { basename, homeDir } from '@tauri-apps/api/path';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { openPath } from '@tauri-apps/plugin-opener';
import { computed, nextTick, onUnmounted, ref, watch } from 'vue';
import { useDirItemCountsStore } from '@/stores/runtime/dir-item-counts';
import { useDirSizesStore } from '@/stores/runtime/dir-sizes';
import { useUserStatsStore } from '@/stores/storage/user-stats';
import { useWorkspacesStore } from '@/stores/storage/workspaces';
import type { DirContents, DirEntry } from '@/types/dir-entry';
import type { Tab } from '@/types/workspaces';

interface DirChangePayload {
	watchedPath: string;
	changedPath: string;
	kind: string;
}

const DIRECTORY_DWELL_TIME_MS = 3000;
const WATCHER_DEBOUNCE_MS = 500;

function getParentOfPath(path: string): string | null {
	const parts = path.split('/').filter(Boolean);
	if (parts.length <= 1) return null;
	parts.pop();
	const parent = parts.join('/');
	return parent.includes(':') ? `${parent}/` : `/${parent}`;
}

import { replacePathPrefix } from '@/utils/path';

export function useFileBrowserNavigation(
	tab: () => Tab | undefined,
	onNavigationComplete?: (dirEntry: DirEntry | null) => void,
	onSelectionClear?: () => void
) {
	const workspacesStore = useWorkspacesStore();
	const userStatsStore = useUserStatsStore();
	const dirSizesStore = useDirSizesStore();
	const dirItemCountsStore = useDirItemCountsStore();
	const currentPath = ref('');
	const dirContents = ref<DirContents | null>(null);
	const isLoading = ref(false);
	const isRefreshing = ref(false);
	const error = ref<string | null>(null);
	const history = ref<string[]>([]);
	const historyIndex = ref(-1);
	const pathInput = ref('');
	let pendingDirectoryRecordTimer: ReturnType<typeof setTimeout> | null = null;
	let pendingDirectoryPath: string | null = null;

	let watchedPath: string | null = null;
	let dirChangeUnlisten: UnlistenFn | null = null;
	let watcherRefreshTimer: ReturnType<typeof setTimeout> | null = null;
	let watcherValidationTimer: ReturnType<typeof setTimeout> | null = null;

	// Avanza cada vez que la ventana navega a otra carpeta. La invalidación por
	// ancestro ata su redirección a este token: si la ventana navegó mientras la
	// validación estaba en vuelo, la redirección quedó vieja y se descarta (#221).
	let navigationToken = 0;

	function cancelPendingDirectoryRecord() {
		if (pendingDirectoryRecordTimer) {
			clearTimeout(pendingDirectoryRecordTimer);
			pendingDirectoryRecordTimer = null;
			pendingDirectoryPath = null;
		}
	}

	function schedulePendingDirectoryRecord(path: string) {
		cancelPendingDirectoryRecord();
		pendingDirectoryPath = path;
		pendingDirectoryRecordTimer = setTimeout(() => {
			if (pendingDirectoryPath === path) {
				void userStatsStore.recordItemOpen(path, false);
			}

			pendingDirectoryRecordTimer = null;
			pendingDirectoryPath = null;
		}, DIRECTORY_DWELL_TIME_MS);
	}

	async function startWatching(path: string) {
		const normalizedPath = path.endsWith('/') ? path : `${path}/`;

		if (watchedPath === normalizedPath) {
			return;
		}

		await stopWatching();

		try {
			await invoke('watch_directory', { path: normalizedPath });
			watchedPath = normalizedPath;

			if (!dirChangeUnlisten) {
				dirChangeUnlisten = await getCurrentWebviewWindow().listen<DirChangePayload>(
					'dir-change',
					(event) => {
						if (event.payload.watchedPath === watchedPath) {
							if (watcherRefreshTimer) {
								clearTimeout(watcherRefreshTimer);
							}

							watcherRefreshTimer = setTimeout(() => {
								if (currentPath.value && watchedPath === currentPath.value) {
									void silentRefresh();
								}

								watcherRefreshTimer = null;
							}, WATCHER_DEBOUNCE_MS);
						} else if (currentPath.value) {
							if (watcherValidationTimer) {
								clearTimeout(watcherValidationTimer);
							}

							watcherValidationTimer = setTimeout(() => {
								void validateCurrentPath();
								watcherValidationTimer = null;
							}, WATCHER_DEBOUNCE_MS);
						}
					}
				);
			}
		} catch (err) {
			console.error('Failed to start directory watcher:', err);
		}
	}

	async function stopWatching() {
		if (watcherRefreshTimer) {
			clearTimeout(watcherRefreshTimer);
			watcherRefreshTimer = null;
		}

		if (watcherValidationTimer) {
			clearTimeout(watcherValidationTimer);
			watcherValidationTimer = null;
		}

		if (watchedPath) {
			try {
				await invoke('unwatch_directory', { path: watchedPath });
			} catch (err) {
				console.error('Failed to stop directory watcher:', err);
			}

			watchedPath = null;
		}
	}

	onUnmounted(() => {
		cancelPendingDirectoryRecord();
		void stopWatching();

		if (dirChangeUnlisten) {
			dirChangeUnlisten();
			dirChangeUnlisten = null;
		}
	});

	const canGoBack = computed(() => historyIndex.value > 0);
	const canGoForward = computed(() => historyIndex.value < history.value.length - 1);

	async function silentRefresh(): Promise<void> {
		if (!currentPath.value) {
			return;
		}

		isRefreshing.value = true;

		try {
			const result = await invoke<DirContents>('read_dir', { path: currentPath.value });

			dirContents.value = result;

			const currentTab = tab();

			if (currentTab) {
				currentTab.dirEntries = result.entries;
			}

			const dirPaths = result.entries
				.filter((entry) => entry.is_dir)
				.slice(0, 50)
				.map((entry) => entry.path);

			if (dirPaths.length > 0) {
				void dirSizesStore.requestSizesBatch(dirPaths);
				void dirItemCountsStore.requestCountsBatch(dirPaths);
			}
		} catch {
			await navigateToNearestExistingAncestor();
		} finally {
			isRefreshing.value = false;
		}
	}

	async function navigateToNearestExistingAncestor(): Promise<void> {
		let pathToTry = getParentOfPath(currentPath.value);

		while (pathToTry) {
			try {
				await invoke<DirContents>('read_dir', { path: pathToTry });
				await readDir(pathToTry);
				return;
			} catch {
				pathToTry = getParentOfPath(pathToTry);
			}
		}

		await navigateToHome();
	}

	async function validateCurrentPath(): Promise<void> {
		if (!currentPath.value) return;

		// La validación la dispara el aviso de invalidación por ancestro, y es
		// asíncrona: entre que pregunta y contesta, la ventana puede navegar a
		// otra carpeta válida. Se ata la redirección al token de navegación: si
		// avanzó mientras la pregunta estaba en vuelo, la ventana ya se fue a otro
		// lado y la redirección apuntaría a un destino viejo —peor, al ancestro de
		// la carpeta nueva—, así que se descarta (#221).
		const tokenAtStart = navigationToken;

		// `path_exists` y no `read_dir`: para saber si la carpeta existe no hace
		// falta que el backend la liste entera con el `stat` de cada entrada, y
		// esto corre cada vez que el vigilante avisa de un cambio en otra ruta.
		//
		// El comando sólo mira si la ruta está —`Path::exists()`— y contesta
		// `false`, no un error, cuando no está: ese es el caso normal de que la
		// carpeta se haya borrado o renombrado, y navega al ancestro como antes.
		try {
			const exists = await invoke<boolean>('path_exists', { path: currentPath.value });

			if (navigationToken !== tokenAtStart) return;

			if (!exists) {
				await navigateToNearestExistingAncestor();
			}
		} catch {
			if (navigationToken !== tokenAtStart) return;

			// Si falla la invocación misma —el puente caído, el comando ausente—
			// tampoco hay forma de saber que la carpeta siga ahí: mismo camino
			// que antes, al ancestro existente más cercano.
			await navigateToNearestExistingAncestor();
		}
	}

	const parentPath = computed(() => {
		if (!currentPath.value) return null;
		return getParentOfPath(currentPath.value);
	});

	const currentDirEntry = computed<DirEntry | null>(() => {
		if (!dirContents.value) return null;
		const pathParts = currentPath.value.split('/').filter(Boolean);
		const name = pathParts[pathParts.length - 1] || currentPath.value;
		return {
			name,
			path: currentPath.value,
			is_dir: true,
			is_file: false,
			is_hidden: false,
			is_symlink: false,
			size: 0,
			created_time: 0,
			modified_time: 0,
			accessed_time: 0,
			item_count: dirContents.value.entries.length,
			ext: null,
			mime: null,
		};
	});

	async function readDir(path: string, addToHistory = true, forceLoading = false) {
		const normalizedPath = path.endsWith('/') ? path : `${path}/`;
		const isNewDirectory = normalizedPath !== currentPath.value;

		isLoading.value = forceLoading || isNewDirectory || !dirContents.value;
		error.value = null;

		onSelectionClear?.();

		if (watchedPath && watchedPath !== normalizedPath) {
			await stopWatching();
		}

		try {
			const result = await invoke<DirContents>('read_dir', { path: normalizedPath });

			dirContents.value = result;
			currentPath.value = result.path;
			pathInput.value = result.path;

			// La ventana cambió de carpeta: toda validación por ancestro en vuelo
			// quedó vieja y no debe redirigir este destino nuevo (#221).
			navigationToken += 1;

			const currentTab = tab();

			if (currentTab) {
				currentTab.path = result.path;

				try {
					currentTab.name = await basename(result.path);
				} catch {
					currentTab.name = result.path;
				}

				currentTab.dirEntries = result.entries;
			}

			if (addToHistory) {
				if (historyIndex.value < history.value.length - 1) {
					history.value.splice(historyIndex.value + 1);
				}

				history.value.push(result.path);
				historyIndex.value = history.value.length - 1;
			}

			await nextTick();
			onNavigationComplete?.(currentDirEntry.value);

			const dirPaths = result.entries
				.filter((entry) => entry.is_dir)
				.slice(0, 50)
				.map((entry) => entry.path);

			if (dirPaths.length > 0) {
				void dirSizesStore.requestSizesBatch(dirPaths);
				void dirItemCountsStore.requestCountsBatch(dirPaths);
			}

			await startWatching(result.path);
		} catch (err: unknown) {
			const errorMessage = err instanceof Error ? err.message : String(err);
			error.value = `${'notifications.cannotFetchDirectoryItems'}: ${errorMessage}`;
			console.error(err);
		} finally {
			isLoading.value = false;
		}
	}

	async function navigateToPath(path: string) {
		cancelPendingDirectoryRecord();
		await readDir(path);
		schedulePendingDirectoryRecord(path);
	}

	async function navigateToEntry(entry: DirEntry) {
		if (entry.is_dir) {
			cancelPendingDirectoryRecord();
			await readDir(entry.path);
			schedulePendingDirectoryRecord(entry.path);
		}
	}

	async function navigateToParent() {
		if (parentPath.value) {
			cancelPendingDirectoryRecord();
			await readDir(parentPath.value);
			schedulePendingDirectoryRecord(parentPath.value);
		}
	}

	async function navigateToHome() {
		cancelPendingDirectoryRecord();
		const homePath = await homeDir();
		await readDir(homePath);
		schedulePendingDirectoryRecord(homePath);
	}

	async function goBack() {
		if (canGoBack.value) {
			cancelPendingDirectoryRecord();
			historyIndex.value--;
			const targetPath = history.value[historyIndex.value];
			await readDir(targetPath, false);
			schedulePendingDirectoryRecord(targetPath);
		}
	}

	async function goForward() {
		if (canGoForward.value) {
			cancelPendingDirectoryRecord();
			historyIndex.value++;
			const targetPath = history.value[historyIndex.value];
			await readDir(targetPath, false);
			schedulePendingDirectoryRecord(targetPath);
		}
	}

	async function refresh() {
		cancelPendingDirectoryRecord();

		if (currentPath.value) {
			await readDir(currentPath.value, false, true);
		}
	}

	async function handlePathSubmit() {
		if (pathInput.value && pathInput.value !== currentPath.value) {
			cancelPendingDirectoryRecord();
			await readDir(pathInput.value);
			schedulePendingDirectoryRecord(pathInput.value);
		}
	}

	async function openFile(path: string) {
		try {
			await openPath(path);
			void userStatsStore.recordItemOpen(path, true);
		} catch (error) {
			console.error('Failed to open path:', error);
			// Silently fail - the file manager will display error UI if needed
		}
	}

	async function init() {
		const currentTab = tab();

		if (currentTab?.path) {
			await readDir(currentTab.path);

			if (error.value) {
				await navigateToHome();
			} else {
				schedulePendingDirectoryRecord(currentTab.path);
			}
		} else {
			await navigateToHome();
		}
	}

	watch(
		() => workspacesStore.lastRenamedPath,
		async (renamed) => {
			if (!renamed || !currentPath.value) return;

			const updatedPath = replacePathPrefix(currentPath.value, renamed.oldPath, renamed.newPath);

			if (updatedPath) {
				history.value = history.value.map((historyPath) => {
					return replacePathPrefix(historyPath, renamed.oldPath, renamed.newPath) ?? historyPath;
				});

				await readDir(updatedPath, false);
			}
		}
	);

	watch(
		() => workspacesStore.lastDeletedPaths,
		async (deletedPaths) => {
			if (!deletedPaths || !currentPath.value) return;

			const isAffected = deletedPaths.some(
				(deletedPath) =>
					currentPath.value === deletedPath || currentPath.value.startsWith(`${deletedPath}/`)
			);

			if (isAffected) {
				await navigateToHome();
			}
		}
	);

	return {
		currentPath,
		dirContents,
		isLoading,
		isRefreshing,
		error,
		history,
		historyIndex,
		pathInput,
		canGoBack,
		canGoForward,
		parentPath,
		currentDirEntry,
		readDir,
		silentRefresh,
		navigateToPath,
		navigateToEntry,
		navigateToParent,
		navigateToHome,
		goBack,
		goForward,
		refresh,
		handlePathSubmit,
		openFile,
		init,
	};
}
