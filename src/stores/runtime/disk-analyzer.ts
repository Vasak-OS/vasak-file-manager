// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

import { invoke } from '@tauri-apps/api/core';
import { defineStore } from 'pinia';
import { computed, ref, shallowRef } from 'vue';
import { useDirSizesStore } from '@/stores/runtime/dir-sizes';
import type { FileOperationResult } from '@/stores/runtime/file-operation-runner';
import type { DirContents } from '@/types/dir-entry';
import {
	type DirSize,
	type DiskUsageDeps,
	type DiskUsageNode,
	loadChildren,
	totalSize,
} from '@/utils/disk-usage-tree';

/**
 * El tope de cálculo que se le pasa a `get_dir_sizes_batch`. Amplio a propósito:
 * el analizador quiere el tamaño real, no el parcial de los 500 ms por omisión.
 */
const BATCH_TIMEOUT_MS = 30_000;

/** El resultado crudo de `get_dir_sizes_batch`, como lo serializa el backend. */
interface DirSizeResult {
	path: string;
	size: number;
	status: string;
	file_count: number;
	dir_count: number;
	error: string | null;
}

/**
 * El analizador de uso de disco como vista overlay, igual que la papelera: un
 * `isOpen` que `NavigatorBar` dibuja con `v-show`. Guarda la carpeta raíz del
 * análisis, la pila de carpetas en las que se fue entrando y los nodos del
 * nivel actual, que el treemap acomoda. No recalcula tamaños: se apoya en
 * `read_dir` y `get_dir_sizes_batch`, que comparten el caché del gestor.
 */
/**
 * Vacía el caché de tamaños de las rutas dadas: primero el del backend —con
 * `await`, porque la recarga pide tamaños con `useCache` y tiene que leerlo
 * limpio— y después el caché local del navegador de carpetas, cuyo valor
 * `Complete` se sirve sin volver a preguntar. `clearLocalCache` no vuelve a
 * invalidar el backend (ya se hizo). No cierra sobre el estado del store, así
 * que vive en el módulo.
 */
async function invalidateSizeCaches(paths: string[]) {
	try {
		await invoke('invalidate_dir_size_cache', { paths });
	} catch (invalidateError) {
		console.error('No se pudo invalidar el caché de tamaños:', invalidateError);
	}
	useDirSizesStore().clearLocalCache();
}

export const useDiskAnalyzerStore = defineStore('disk-analyzer', () => {
	const isOpen = ref(false);
	const isLoading = ref(false);
	/** La pila de carpetas: la primera es la raíz del análisis, la última la actual. */
	const stack = ref<string[]>([]);
	const nodes = shallowRef<DiskUsageNode[]>([]);
	const error = ref<string | null>(null);

	const currentPath = computed(() => stack.value[stack.value.length - 1] ?? null);
	const rootPath = computed(() => stack.value[0] ?? null);
	const canGoUp = computed(() => stack.value.length > 1);
	const currentTotal = computed(() => totalSize(nodes.value));
	/** Si algún nodo del nivel quedó incompleto, el total es una cota inferior. */
	const currentTotalIncomplete = computed(() => nodes.value.some((node) => node.incomplete));

	/**
	 * Las idas al backend. El tamaño de cada subcarpeta se toma por índice del
	 * pedido y no por la clave del resultado: así una ruta normalizada distinta
	 * (una barra final de más o de menos) no deja un tamaño sin aparear.
	 */
	const deps: DiskUsageDeps = {
		listDir: async (path) => {
			const contents = await invoke<DirContents>('read_dir', { path });
			return contents.entries;
		},
		batchSizes: async (paths) => {
			// `get_dir_sizes_batch` SIEMPRE aplica un tope —a diferencia de
			// `get_dir_size`, que con `null` calcula sin límite— y con el tope
			// amplio igual una carpeta enorme puede volver sin terminar
			// (`Partial`/`Timeout`): su tamaño queda corto y no hay que mostrarlo
			// como si fuera el real.
			const results = await invoke<DirSizeResult[]>('get_dir_sizes_batch', {
				paths,
				timeoutMs: BATCH_TIMEOUT_MS,
				useCache: true,
			});
			const sizes = new Map<string, DirSize>(
				paths.map((path, index) => [path, { size: results[index]?.size ?? 0 }])
			);

			// Los que no terminaron se recalculan sin tope con `get_dir_size`
			// (`null`), que sí calcula el total completo y lo deja cacheado; así
			// el analizador nunca presenta un parcial como el tamaño exacto.
			const unfinished = paths.filter((_, index) => {
				const status = results[index]?.status;
				return status !== undefined && status !== 'Complete';
			});
			if (unfinished.length > 0) {
				await Promise.all(
					unfinished.map(async (path) => {
						const full = await invoke<DirSizeResult>('get_dir_size', {
							path,
							timeoutMs: null,
						});
						// Si el recálculo sin tope termina, es el tamaño exacto. Si
						// no (lo cancelaron o falló), queda la cota del batch, pero
						// marcada `incomplete` para no presentarla como exacta.
						if (full?.status === 'Complete') {
							sizes.set(path, { size: full.size });
						} else {
							const size = Math.max(sizes.get(path)?.size ?? 0, full?.size ?? 0);
							sizes.set(path, { size, incomplete: true });
						}
					})
				);
			}

			return sizes;
		},
	};

	/**
	 * Un sello de secuencia para las cargas. `loadLevel` es asíncrono y no se
	 * cancela, así que una carga vieja puede terminar después de una nueva —al
	 * subir y volver a entrar rápido, o tras cerrar—. Sólo la última carga tiene
	 * derecho a escribir el estado; las demás terminan en silencio.
	 */
	let loadSeq = 0;

	async function loadLevel(path: string) {
		const mine = ++loadSeq;
		isLoading.value = true;
		error.value = null;
		try {
			const result = await loadChildren(path, deps);
			if (mine !== loadSeq) return;
			nodes.value = result;
		} catch (loadError) {
			if (mine !== loadSeq) return;
			nodes.value = [];
			error.value = String(loadError);
			console.error('No se pudo analizar la carpeta:', loadError);
		} finally {
			if (mine === loadSeq) isLoading.value = false;
		}
	}

	/** Abre el analizador sobre `path` y lo deja como raíz del análisis. */
	async function open(path: string) {
		isOpen.value = true;
		stack.value = [path];
		await loadLevel(path);
	}

	function close() {
		// Descarta cualquier carga en vuelo: su resultado no debe reponer nada.
		loadSeq++;
		isOpen.value = false;
		isLoading.value = false;
		stack.value = [];
		nodes.value = [];
		error.value = null;
	}

	/** Entra en una subcarpeta del nivel actual. */
	async function enter(path: string) {
		// Mientras un nivel carga no se entra a ningún bloque: los que se ven son
		// los del nivel anterior, así que activar uno con el teclado apilaría una
		// carpeta que no es hija de la actual (`['/r','/r/sub','/r/otra']`).
		if (isLoading.value) return;
		// Y, ya sin carga en vuelo, entrar a la carpeta en la que ya se está no
		// hace nada: evita que un doble Enter apile la misma ruta dos veces.
		if (path === currentPath.value) return;
		stack.value = [...stack.value, path];
		await loadLevel(path);
	}

	/** Sube un nivel. No hace nada en la raíz del análisis. */
	async function goUp() {
		if (!canGoUp.value) return;
		stack.value = stack.value.slice(0, -1);
		await loadLevel(currentPath.value as string);
	}

	/** Salta a una carpeta cualquiera de la pila (migas de pan). */
	async function goTo(index: number) {
		if (index < 0 || index >= stack.value.length - 1) return;
		stack.value = stack.value.slice(0, index + 1);
		await loadLevel(currentPath.value as string);
	}

	/**
	 * Vuelve a leer el nivel actual tras un borrado. Invalida el caché de la
	 * carpeta, de sus subcarpetas y de todos los ancestros de la pila: lo que se
	 * borró encoge también a las carpetas de arriba, así que las migas de pan no
	 * deben seguir mostrando el tamaño viejo al subir.
	 *
	 * Invalida con el store de tamaños del gestor —no sólo el backend—: el
	 * navegador de carpetas tiene su propio caché de tamaños `Complete` que
	 * `requestSize` sirve sin volver a preguntar, así que un borrado hecho desde
	 * acá tiene que vaciar también ese caché o la carpeta de arriba muestra el
	 * tamaño viejo. `invalidate` del store ya invalida el backend además.
	 */
	async function refresh() {
		const path = currentPath.value;
		if (!path) return;

		// La secuencia de navegación al empezar: si mientras se invalida el caché
		// (hay un `await`) alguien navega a otra carpeta, esta recarga quedó
		// vieja y no debe pisar el nivel nuevo con un `loadLevel` más reciente.
		const generation = loadSeq;

		const toInvalidate = [
			...stack.value,
			...nodes.value.filter((node) => node.isDir).map((node) => node.path),
		];
		await invalidateSizeCaches(toInvalidate);

		if (generation !== loadSeq || !isOpen.value || currentPath.value !== path) return;

		await loadLevel(path);
	}

	/**
	 * Manda un elemento a la papelera y refresca el nivel. `allowElevation: false`
	 * a propósito: el diálogo promete que se puede restaurar, así que no se cae a
	 * un borrado definitivo con autenticación si la papelera falla —en ese caso
	 * devuelve `false` y la vista avisa—. Devuelve si se borró.
	 */
	async function deleteToTrash(path: string): Promise<boolean> {
		// Se capturan las rutas afectadas ANTES del await: si el analizador se
		// cierra durante el borrado, la pila se vacía y `refresh` no invalidaría
		// nada. Lo borrado encoge a sus ancestros igual, así que esos tamaños hay
		// que invalidarlos sí o sí —esté abierto o no— o el navegador de carpetas
		// seguiría mostrando el tamaño viejo.
		const affected = [
			path,
			...stack.value,
			...nodes.value.filter((node) => node.isDir).map((node) => node.path),
		];
		// La secuencia de navegación al empezar: si el usuario navega durante el
		// borrado o la invalidación, su propia carga manda y esta recarga no debe
		// pisarla con un `loadLevel` más reciente del nivel viejo.
		const generation = loadSeq;

		const result = await invoke<FileOperationResult>('delete_items', {
			paths: [path],
			useTrash: true,
			allowElevation: false,
		});

		if (result.success) {
			await invalidateSizeCaches(affected);
			// Recargar sólo si sigue abierto en un nivel y nadie navegó mientras
			// tanto (si navegó, su carga ya muestra el nivel nuevo).
			if (generation === loadSeq && isOpen.value && currentPath.value) {
				await loadLevel(currentPath.value);
			}
		}

		return result.success;
	}

	return {
		isOpen,
		isLoading,
		stack,
		nodes,
		error,
		currentPath,
		rootPath,
		canGoUp,
		currentTotal,
		currentTotalIncomplete,
		open,
		close,
		enter,
		goUp,
		goTo,
		refresh,
		deleteToTrash,
	};
});
