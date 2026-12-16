// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

/**
 * El acomodado «squarify» del treemap, como función pura.
 *
 * Es el algoritmo de Bruls, Huizing y van Wijk: reparte un rectángulo entre
 * una lista de elementos de modo que el área de cada bloque sea proporcional a
 * su tamaño y las proporciones de los bloques queden lo más cuadradas posible.
 * No dibuja nada ni sabe de Vue: entra una lista de `{ name, size }` y un marco,
 * sale un rectángulo ubicado por elemento. Toda la lógica que se prueba del
 * treemap vive acá, fuera del `.vue` (que la cobertura de Sonar excluye).
 */

export interface TreemapItem {
	name: string;
	size: number;
}

export interface Rect {
	x: number;
	y: number;
	width: number;
	height: number;
}

export interface TreemapTile<T extends TreemapItem = TreemapItem> {
	item: T;
	rect: Rect;
}

/** Suma de un arreglo de áreas. */
function sum(values: number[]): number {
	let total = 0;
	for (const value of values) total += value;
	return total;
}

/**
 * La peor proporción (lado mayor sobre lado menor) de una fila tendida a lo
 * largo de `length`, a partir de la suma, el mínimo y el máximo de sus áreas.
 * Cuanto más cerca de 1, más cuadrados los bloques. Toma los acumulados en vez
 * de recorrer la fila entera: así hacer crecer una fila de N bloques cuesta N y
 * no N², que importa en una carpeta con decenas de miles de entradas.
 */
function worstRatio(rowSum: number, rowMin: number, rowMax: number, length: number): number {
	if (rowSum <= 0 || length <= 0) return Number.POSITIVE_INFINITY;

	const side2 = length * length;
	const sum2 = rowSum * rowSum;
	return Math.max((side2 * rowMax) / sum2, sum2 / (side2 * rowMin));
}

/**
 * Ubica una fila de bloques dentro del rectángulo libre y devuelve el
 * rectángulo que queda para las filas siguientes.
 *
 * La fila se tiende a lo largo del lado más corto del rectángulo libre: así la
 * tira que se desprende es la más cuadrada posible. El último bloque de la fila
 * se estira hasta el borde para que el error de coma flotante no deje una
 * rendija ni haga que un bloque se pase del marco.
 */
function placeRow<T extends TreemapItem>(
	entries: Array<{ item: T; area: number }>,
	free: Rect,
	tiles: TreemapTile<T>[]
): Rect {
	const rowSum = sum(entries.map((entry) => entry.area));

	if (free.width <= free.height) {
		// La fila va horizontal, repartiendo el ancho (el lado más corto).
		const stripHeight = rowSum / free.width;
		const edge = free.x + free.width;
		let x = free.x;

		entries.forEach((entry, index) => {
			const isLast = index === entries.length - 1;
			const width = isLast ? edge - x : entry.area / stripHeight;
			tiles.push({
				item: entry.item,
				rect: { x, y: free.y, width, height: stripHeight },
			});
			x += width;
		});

		return {
			x: free.x,
			y: free.y + stripHeight,
			width: free.width,
			height: free.height - stripHeight,
		};
	}

	// La fila va vertical, repartiendo el alto (el lado más corto).
	const stripWidth = rowSum / free.height;
	const edge = free.y + free.height;
	let y = free.y;

	entries.forEach((entry, index) => {
		const isLast = index === entries.length - 1;
		const height = isLast ? edge - y : entry.area / stripWidth;
		tiles.push({
			item: entry.item,
			rect: { x: free.x, y, width: stripWidth, height },
		});
		y += height;
	});

	return {
		x: free.x + stripWidth,
		y: free.y,
		width: free.width - stripWidth,
		height: free.height,
	};
}

/**
 * Reparte `container` entre `items`, con área proporcional al tamaño.
 *
 * Devuelve un rectángulo por elemento, en el mismo orden de mayor a menor
 * tamaño. Una lista vacía, un marco sin área o un tamaño total nulo devuelven
 * una lista vacía: no hay nada que ubicar. Los elementos de tamaño cero se
 * descartan —ocuparían área cero y sólo ensuciarían el acomodado—.
 */
export function squarify<T extends TreemapItem>(items: T[], container: Rect): TreemapTile<T>[] {
	const positives = items.filter((item) => item.size > 0 && Number.isFinite(item.size));
	const total = sum(positives.map((item) => item.size));

	if (positives.length === 0 || total <= 0 || container.width <= 0 || container.height <= 0) {
		return [];
	}

	// El tamaño se lleva a área: la suma de las áreas es el área del marco.
	const scale = (container.width * container.height) / total;
	const scaled = positives
		.map((item) => ({ item, area: item.size * scale }))
		.sort((a, b) => b.area - a.area);

	const tiles: TreemapTile<T>[] = [];
	let free: Rect = { ...container };
	let index = 0;

	while (index < scaled.length) {
		const shorter = Math.min(free.width, free.height);
		const row: Array<{ item: T; area: number }> = [];
		let rowSum = 0;
		let rowMin = Number.POSITIVE_INFINITY;
		let rowMax = 0;

		// Se agregan bloques a la fila mientras no empeore la peor proporción.
		while (index < scaled.length) {
			const { area } = scaled[index];
			const nextSum = rowSum + area;
			const nextMin = Math.min(rowMin, area);
			const nextMax = Math.max(rowMax, area);

			if (
				row.length > 0 &&
				worstRatio(nextSum, nextMin, nextMax, shorter) > worstRatio(rowSum, rowMin, rowMax, shorter)
			) {
				break;
			}

			row.push(scaled[index]);
			rowSum = nextSum;
			rowMin = nextMin;
			rowMax = nextMax;
			index += 1;
		}

		free = placeRow(row, free, tiles);
	}

	return tiles;
}
