/**
 * El acomodado del treemap (#194): reparte un marco entre archivos y carpetas
 * con área proporcional al tamaño. Se prueba la función pura, sin Vue.
 */

import { describe, expect, test } from 'bun:test';
import { type Rect, squarify } from '@/utils/treemap-layout';

const EPS = 1e-6;
const FRAME: Rect = { x: 10, y: 20, width: 800, height: 500 };

function items(sizes: number[]) {
	return sizes.map((size, index) => ({ name: `n${index}`, size }));
}

function area(rect: Rect): number {
	return rect.width * rect.height;
}

function overlaps(a: Rect, b: Rect): boolean {
	const w = Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x);
	const h = Math.min(a.y + a.height, b.y + b.height) - Math.max(a.y, b.y);
	return w > EPS && h > EPS;
}

/** Generador determinista para no depender de Math.random. */
function seeded(seed: number) {
	let state = seed;
	return () => {
		state = (state * 1664525 + 1013904223) % 4294967296;
		return state / 4294967296;
	};
}

const CASES: Record<string, number[]> = {
	'tamaños parejos': [10, 10, 10, 10, 10, 10],
	'tamaños muy dispares': [1_000_000, 500, 40, 3, 2, 1],
	'un gigante y muchos chicos': [9000, ...new Array(30).fill(7)],
	'tamaños de la lista del issue': [6, 6, 4, 3, 2, 2, 1],
	'cien elementos pseudoaleatorios': (() => {
		const next = seeded(42);
		return Array.from({ length: 100 }, () => 1 + Math.floor(next() * 100_000));
	})(),
};

describe('squarify: proporcionalidad, sin solapes y dentro del marco', () => {
	for (const [label, sizes] of Object.entries(CASES)) {
		describe(label, () => {
			const tiles = squarify(items(sizes), FRAME);
			const total = sizes.reduce((a, b) => a + b, 0);

			test('devuelve un bloque por elemento', () => {
				expect(tiles.length).toBe(sizes.length);
			});

			test('el área de cada bloque es proporcional a su tamaño', () => {
				for (const tile of tiles) {
					const expected = (tile.item.size / total) * area(FRAME);
					expect(Math.abs(area(tile.rect) - expected)).toBeLessThan(
						Math.max(EPS, expected * 1e-9) + 1e-6
					);
				}
			});

			test('la suma de las áreas es el área del marco', () => {
				const sum = tiles.reduce((acc, tile) => acc + area(tile.rect), 0);
				expect(Math.abs(sum - area(FRAME))).toBeLessThan(1e-4);
			});

			test('ningún par de bloques se superpone', () => {
				for (let i = 0; i < tiles.length; i++) {
					for (let j = i + 1; j < tiles.length; j++) {
						expect(overlaps(tiles[i].rect, tiles[j].rect)).toBe(false);
					}
				}
			});

			test('cada bloque cae dentro del marco', () => {
				for (const { rect } of tiles) {
					expect(rect.x).toBeGreaterThanOrEqual(FRAME.x - EPS);
					expect(rect.y).toBeGreaterThanOrEqual(FRAME.y - EPS);
					expect(rect.x + rect.width).toBeLessThanOrEqual(FRAME.x + FRAME.width + EPS);
					expect(rect.y + rect.height).toBeLessThanOrEqual(FRAME.y + FRAME.height + EPS);
					expect(rect.width).toBeGreaterThan(0);
					expect(rect.height).toBeGreaterThan(0);
				}
			});

			test('los bloques salen de mayor a menor tamaño', () => {
				for (let i = 1; i < tiles.length; i++) {
					expect(tiles[i - 1].item.size).toBeGreaterThanOrEqual(tiles[i].item.size);
				}
			});
		});
	}
});

describe('squarify: la forma de los bloques', () => {
	test('con tamaños parejos los bloques quedan casi cuadrados', () => {
		const tiles = squarify(items([1, 1, 1, 1]), { x: 0, y: 0, width: 100, height: 100 });
		for (const { rect } of tiles) {
			expect(rect.width / rect.height).toBeCloseTo(1, 6);
		}
	});

	test('un marco apaisado no degenera en tiras finísimas', () => {
		const tiles = squarify(items([5, 5, 5, 5, 5, 5, 5, 5]), {
			x: 0,
			y: 0,
			width: 1000,
			height: 100,
		});
		for (const { rect } of tiles) {
			const ratio = Math.max(rect.width / rect.height, rect.height / rect.width);
			expect(ratio).toBeLessThan(4);
		}
	});

	test('el acomodado no cambia con el orden de entrada', () => {
		const a = squarify(items([3, 9, 1, 5]), FRAME).map((t) => [t.item.size, t.rect]);
		const b = squarify(items([9, 5, 3, 1]), FRAME).map((t) => [t.item.size, t.rect]);
		expect(a).toEqual(b);
	});
});

describe('squarify: casos de borde', () => {
	test('un solo elemento ocupa todo el marco', () => {
		const tiles = squarify(items([42]), FRAME);
		expect(tiles.length).toBe(1);
		const { rect } = tiles[0];
		expect(rect.x).toBeCloseTo(FRAME.x, 6);
		expect(rect.y).toBeCloseTo(FRAME.y, 6);
		expect(rect.width).toBeCloseTo(FRAME.width, 6);
		expect(rect.height).toBeCloseTo(FRAME.height, 6);
	});

	test('una lista vacía devuelve una lista vacía', () => {
		expect(squarify([], FRAME)).toEqual([]);
	});

	test('si todos los tamaños son cero no hay nada que ubicar', () => {
		expect(squarify(items([0, 0, 0]), FRAME)).toEqual([]);
	});

	test('un marco sin ancho devuelve una lista vacía', () => {
		expect(squarify(items([1, 2]), { x: 0, y: 0, width: 0, height: 100 })).toEqual([]);
	});

	test('un marco sin alto devuelve una lista vacía', () => {
		expect(squarify(items([1, 2]), { x: 0, y: 0, width: 100, height: 0 })).toEqual([]);
	});

	test('un marco de 0 por 0 devuelve una lista vacía', () => {
		expect(squarify(items([1, 2]), { x: 5, y: 5, width: 0, height: 0 })).toEqual([]);
	});

	test('los elementos de tamaño cero o negativo se descartan', () => {
		const tiles = squarify(items([0, 8, -3, 2, 0]), FRAME);
		expect(tiles.map((t) => t.item.size)).toEqual([8, 2]);
		const sum = tiles.reduce((acc, t) => acc + area(t.rect), 0);
		expect(Math.abs(sum - area(FRAME))).toBeLessThan(1e-4);
	});

	test('conserva el elemento original dentro de cada bloque', () => {
		const input = [{ name: 'a', size: 3, extra: 'x' }];
		const tiles = squarify(input, FRAME);
		expect(tiles[0].item).toBe(input[0]);
	});
});
