// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

/**
 * El ensamblado del árbol de tamaños de una carpeta, como lógica pura.
 *
 * El analizador no recalcula nada: lista una carpeta con `read_dir` y pide los
 * tamaños recursivos de sus subcarpetas con `get_dir_sizes_batch`, que usa el
 * mismo caché que el resto del gestor. Acá se juntan las dos cosas en una lista
 * de nodos —cada archivo con su propio tamaño, cada carpeta con el recursivo— y
 * se ordena de mayor a menor. Las dependencias de IPC entran inyectadas para
 * poder probar el ensamblado contra `du` sobre un árbol sembrado, sin backend.
 */

/** Lo que `read_dir` devuelve de cada entrada, recortado a lo que hace falta. */
export interface DirEntryLike {
	name: string;
	path: string;
	size: number;
	is_dir: boolean;
	is_symlink?: boolean;
}

/**
 * El tamaño recursivo de una carpeta. `incomplete` marca que el backend no pudo
 * terminar el cálculo (lo canceló o falló), así que el número es una cota
 * inferior, no el tamaño exacto: el que lo use no debe presentarlo como exacto.
 */
export interface DirSize {
	size: number;
	incomplete?: boolean;
}

/** Un bloque del treemap: un archivo o una carpeta con su tamaño. */
export interface DiskUsageNode {
	name: string;
	path: string;
	size: number;
	isDir: boolean;
	/** El tamaño es una cota inferior: el cálculo recursivo no terminó. */
	incomplete?: boolean;
}

/** Las idas al backend, inyectadas para poder probar sin Tauri. */
export interface DiskUsageDeps {
	/** Lista las entradas directas de una carpeta. */
	listDir: (path: string) => Promise<DirEntryLike[]>;
	/** Tamaño recursivo de cada ruta; la clave es la ruta pedida tal cual. */
	batchSizes: (paths: string[]) => Promise<Map<string, DirSize>>;
}

/**
 * Arma los nodos de una carpeta a partir de sus entradas y de los tamaños
 * recursivos ya calculados de las subcarpetas.
 *
 * Un archivo lleva su propio tamaño; una carpeta, el recursivo del mapa (cero
 * si todavía no llegó). Un enlace simbólico no se recorre: conserva el `size`
 * que trae la entrada —el que `read_dir` ya resolvió para el destino, sin bajar
 * por el árbol— y por eso no entra en el pedido de tamaños recursivos. Así un
 * enlace a una carpeta no vuelve a sumar lo que esa carpeta ya aporta en su
 * lugar. El orden es de mayor a menor, con el nombre como desempate para que el
 * acomodado sea estable.
 */
export function assembleChildren(
	entries: DirEntryLike[],
	dirSizes: Map<string, DirSize>
): DiskUsageNode[] {
	const nodes = entries.map((entry): DiskUsageNode => {
		const isRecursiveDir = entry.is_dir && !entry.is_symlink;
		const dirSize = isRecursiveDir ? dirSizes.get(entry.path) : undefined;
		const size = isRecursiveDir ? (dirSize?.size ?? 0) : entry.size;

		const node: DiskUsageNode = {
			name: entry.name,
			path: entry.path,
			size,
			isDir: entry.is_dir,
		};
		// Sólo se marca cuando de veras quedó incompleto, para no ensuciar los
		// nodos comunes (y para que las comparaciones por igualdad sigan limpias).
		if (dirSize?.incomplete) node.incomplete = true;
		return node;
	});

	return nodes.sort((a, b) => b.size - a.size || a.name.localeCompare(b.name));
}

/**
 * Carga los hijos directos de una carpeta: lista, pide los tamaños de las
 * subcarpetas y ensambla. Es la orquestación que el store cablea a `invoke`.
 */
export async function loadChildren(path: string, deps: DiskUsageDeps): Promise<DiskUsageNode[]> {
	const entries = await deps.listDir(path);

	const dirPaths = entries
		.filter((entry) => entry.is_dir && !entry.is_symlink)
		.map((entry) => entry.path);

	const dirSizes =
		dirPaths.length > 0 ? await deps.batchSizes(dirPaths) : new Map<string, DirSize>();

	return assembleChildren(entries, dirSizes);
}

/** Suma de los tamaños de una lista de nodos. */
export function totalSize(nodes: DiskUsageNode[]): number {
	let total = 0;
	for (const node of nodes) total += node.size;
	return total;
}
