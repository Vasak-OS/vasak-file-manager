/**
 * El ensamblado del árbol de tamaños del analizador de disco (#194).
 *
 * La prueba central siembra un árbol real en un directorio temporal y compara
 * lo que arma `loadChildren` contra `du` de verdad, como pide el issue.
 */

import { afterAll, beforeAll, describe, expect, test } from 'bun:test';
import { spawnSync } from 'node:child_process';
import {
	lstatSync,
	mkdirSync,
	mkdtempSync,
	readdirSync,
	rmSync,
	statSync,
	symlinkSync,
	writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
	assembleChildren,
	type DirEntryLike,
	type DiskUsageDeps,
	loadChildren,
	totalSize,
} from '@/utils/disk-usage-tree';

function file(name: string, size: number): DirEntryLike {
	return { name, path: `/r/${name}`, size, is_dir: false };
}

function dir(name: string, size = 4096): DirEntryLike {
	return { name, path: `/r/${name}`, size, is_dir: true };
}

describe('assembleChildren', () => {
	test('un archivo lleva su propio tamaño', () => {
		const nodes = assembleChildren([file('a.txt', 123)], new Map());
		expect(nodes).toEqual([{ name: 'a.txt', path: '/r/a.txt', size: 123, isDir: false }]);
	});

	test('una carpeta lleva el tamaño recursivo del mapa, no el de su entrada', () => {
		const nodes = assembleChildren([dir('d', 4096)], new Map([['/r/d', { size: 9999 }]]));
		expect(nodes[0]).toEqual({ name: 'd', path: '/r/d', size: 9999, isDir: true });
	});

	test('una carpeta sin entrada en el mapa vale cero', () => {
		const nodes = assembleChildren([dir('d', 4096)], new Map());
		expect(nodes[0].size).toBe(0);
	});

	test('un enlace simbólico a carpeta no se recorre: lleva su propio tamaño', () => {
		const link: DirEntryLike = { ...dir('lnk', 11), is_symlink: true };
		const nodes = assembleChildren([link], new Map([['/r/lnk', { size: 777_777 }]]));
		expect(nodes[0].size).toBe(11);
	});

	test('ordena de mayor a menor tamaño', () => {
		const nodes = assembleChildren(
			[file('chico', 1), dir('carpeta'), file('medio', 50)],
			new Map([['/r/carpeta', { size: 500 }]])
		);
		expect(nodes.map((n) => n.name)).toEqual(['carpeta', 'medio', 'chico']);
	});

	test('desempata por nombre cuando el tamaño es igual', () => {
		const nodes = assembleChildren([file('b', 5), file('c', 5), file('a', 5)], new Map());
		expect(nodes.map((n) => n.name)).toEqual(['a', 'b', 'c']);
	});

	test('una lista vacía da una lista vacía', () => {
		expect(assembleChildren([], new Map())).toEqual([]);
	});
});

describe('assembleChildren: tamaños incompletos', () => {
	test('una carpeta cuyo tamaño vino incompleto sale marcada como incompleta', () => {
		const nodes = assembleChildren(
			[dir('d')],
			new Map([['/r/d', { size: 321, incomplete: true }]])
		);
		expect(nodes[0].size).toBe(321);
		expect(nodes[0].incomplete).toBe(true);
	});

	test('una carpeta con tamaño normal no lleva la marca', () => {
		const nodes = assembleChildren([dir('d')], new Map([['/r/d', { size: 321 }]]));
		expect(nodes[0].incomplete).toBeUndefined();
		expect('incomplete' in nodes[0]).toBe(false);
	});

	test('sólo se marca la carpeta incompleta, no sus hermanas', () => {
		const nodes = assembleChildren(
			[dir('a'), dir('b'), file('f', 1)],
			new Map([
				['/r/a', { size: 10, incomplete: true }],
				['/r/b', { size: 20 }],
			])
		);
		expect(nodes.filter((n) => n.incomplete).map((n) => n.name)).toEqual(['a']);
	});

	test('totalSize suma el tamaño aunque el nodo esté incompleto', () => {
		const nodes = assembleChildren(
			[dir('a'), file('f', 5)],
			new Map([['/r/a', { size: 10, incomplete: true }]])
		);
		expect(totalSize(nodes)).toBe(15);
	});
});

describe('totalSize', () => {
	test('suma los tamaños de los nodos', () => {
		const nodes = [10, 20, 12].map((size, i) => ({
			name: `n${i}`,
			path: `/n${i}`,
			size,
			isDir: false,
		}));
		expect(totalSize(nodes)).toBe(42);
	});

	test('una lista vacía suma cero', () => {
		expect(totalSize([])).toBe(0);
	});
});

describe('loadChildren con dependencias simuladas', () => {
	test('pide tamaños recursivos sólo de las subcarpetas que no son enlaces', async () => {
		const entries: DirEntryLike[] = [
			file('f', 3),
			dir('real'),
			{ ...dir('lnk', 9), is_symlink: true },
			{ ...file('lf', 4), is_symlink: true },
		];
		const asked: string[][] = [];
		const deps: DiskUsageDeps = {
			listDir: async () => entries,
			batchSizes: async (paths) => {
				asked.push(paths);
				return new Map(paths.map((p) => [p, { size: 100 }]));
			},
		};

		const nodes = await loadChildren('/r', deps);

		expect(asked).toEqual([['/r/real']]);
		expect(nodes.find((n) => n.name === 'real')?.size).toBe(100);
		expect(nodes.find((n) => n.name === 'lnk')?.size).toBe(9);
	});

	test('sin subcarpetas no pide tamaños al backend', async () => {
		let calls = 0;
		const deps: DiskUsageDeps = {
			listDir: async () => [file('a', 1), file('b', 2)],
			batchSizes: async () => {
				calls += 1;
				return new Map();
			},
		};
		const nodes = await loadChildren('/r', deps);
		expect(calls).toBe(0);
		expect(nodes.map((n) => n.name)).toEqual(['b', 'a']);
	});
});

describe('loadChildren sobre un árbol real, con la métrica del backend', () => {
	let root = '';

	/**
	 * El tamaño recursivo como lo suma el backend (`dir_size.rs`): sólo los
	 * archivos regulares, sin la metadata de las carpetas ni los enlaces. Es el
	 * que inyecta el adaptador; el esperado sale de los tamaños sembrados.
	 */
	function regularFilesBytes(path: string): number {
		let total = 0;
		for (const name of readdirSync(path)) {
			const full = join(path, name);
			const st = lstatSync(full);
			if (st.isFile()) total += st.size;
			else if (st.isDirectory()) total += regularFilesBytes(full);
		}
		return total;
	}

	/** Una referencia ajena al adaptador: `find` suma los archivos regulares. */
	function findBytes(path: string): number {
		const out = spawnSync('find', [path, '-type', 'f', '-printf', '%s\\n'], { encoding: 'utf8' });
		if (out.status !== 0) throw new Error(`find falló: ${out.stderr}`);
		return out.stdout
			.split('\n')
			.filter(Boolean)
			.reduce((acc, linea) => acc + Number(linea), 0);
	}

	const deps: DiskUsageDeps = {
		listDir: async (path) =>
			readdirSync(path).map((name) => {
				const full = join(path, name);
				const st = lstatSync(full);
				return {
					name,
					path: full,
					size: st.size,
					is_dir: st.isDirectory() || (st.isSymbolicLink() && lstatDir(full)),
					is_symlink: st.isSymbolicLink(),
				};
			}),
		batchSizes: async (paths) => new Map(paths.map((p) => [p, { size: regularFilesBytes(p) }])),
	};

	/** Un enlace a carpeta se reporta como carpeta, igual que `read_dir`. */
	function lstatDir(path: string): boolean {
		try {
			return statSync(path).isDirectory();
		} catch {
			return false;
		}
	}

	// Los tamaños sembrados: de acá salen todos los esperados, a mano.
	const FOTOS = 20_000 + 50_000 + 7_000;
	const DOCS = 1234;

	beforeAll(() => {
		root = mkdtempSync(join(tmpdir(), 'vfm-treemap-'));
		writeFileSync(join(root, 'raiz.bin'), Buffer.alloc(3000));
		writeFileSync(join(root, 'chico.txt'), Buffer.alloc(10));
		mkdirSync(join(root, 'fotos', 'viaje', 'dia1'), { recursive: true });
		writeFileSync(join(root, 'fotos', 'a.jpg'), Buffer.alloc(20_000));
		writeFileSync(join(root, 'fotos', 'viaje', 'b.jpg'), Buffer.alloc(50_000));
		writeFileSync(join(root, 'fotos', 'viaje', 'dia1', 'c.jpg'), Buffer.alloc(7_000));
		mkdirSync(join(root, 'docs'));
		writeFileSync(join(root, 'docs', 'x.md'), Buffer.alloc(DOCS));
		mkdirSync(join(root, 'vacia'));
		// Enlace a una carpeta pesada: no debe sumar el tamaño del destino.
		symlinkSync(join(root, 'fotos'), join(root, 'enlace-a-fotos'));
	});

	afterAll(() => {
		if (root) rmSync(root, { recursive: true, force: true });
	});

	test('cada carpeta lleva la suma de los archivos sembrados dentro, anidados incluidos', async () => {
		const nodes = await loadChildren(root, deps);
		const size = (name: string) => nodes.find((n) => n.name === name)?.size;

		expect(size('fotos')).toBe(FOTOS);
		expect(size('docs')).toBe(DOCS);
	});

	test('una carpeta vacía vale 0, sin la metadata de la carpeta', async () => {
		const nodes = await loadChildren(root, deps);
		expect(nodes.find((n) => n.name === 'vacia')?.size).toBe(0);
	});

	test('los tamaños coinciden con una referencia ajena al adaptador (find -type f)', async () => {
		const nodes = await loadChildren(root, deps);
		for (const folder of nodes.filter((n) => n.isDir && n.name !== 'enlace-a-fotos')) {
			expect(folder.size).toBe(findBytes(join(root, folder.name)));
		}
	});

	test('los archivos llevan el tamaño exacto con el que se sembraron', async () => {
		const nodes = await loadChildren(root, deps);
		expect(nodes.find((n) => n.name === 'raiz.bin')?.size).toBe(3000);
		expect(nodes.find((n) => n.name === 'chico.txt')?.size).toBe(10);
	});

	test('el total es la suma de lo sembrado más el enlace', async () => {
		const nodes = await loadChildren(root, deps);
		const enlace = lstatSync(join(root, 'enlace-a-fotos')).size;
		expect(totalSize(nodes)).toBe(3000 + 10 + FOTOS + DOCS + 0 + enlace);
	});

	test('el enlace a carpeta lleva el tamaño del enlace y no el del destino', async () => {
		const nodes = await loadChildren(root, deps);
		const link = nodes.find((n) => n.name === 'enlace-a-fotos');
		expect(link?.size).toBe(lstatSync(join(root, 'enlace-a-fotos')).size);
		expect(link?.size).toBeLessThan(1000);
	});

	test('los hijos salen ordenados de mayor a menor', async () => {
		const nodes = await loadChildren(root, deps);
		for (let i = 1; i < nodes.length; i++) {
			expect(nodes[i - 1].size).toBeGreaterThanOrEqual(nodes[i].size);
		}
	});
});
