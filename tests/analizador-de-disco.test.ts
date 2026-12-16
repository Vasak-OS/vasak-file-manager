/**
 * El store del analizador de disco (#194): la pila de carpetas, las cargas que
 * se pisan, el refresco del caché y el borrado a la papelera.
 *
 * El backend se simula en el borde de `invoke`; el store es el de verdad.
 */

import { beforeEach, describe, expect, spyOn, test } from 'bun:test';
import { createPinia, setActivePinia } from 'pinia';
import { useDirSizesStore } from '@/stores/runtime/dir-sizes';
import { useDiskAnalyzerStore } from '@/stores/runtime/disk-analyzer';
import { olvidarTodo, pedidos, responder } from './dobles';

interface Entrada {
	name: string;
	path: string;
	size: number;
	is_dir: boolean;
}

const archivo = (dir: string, name: string, size: number): Entrada => ({
	name,
	path: `${dir}/${name}`,
	size,
	is_dir: false,
});
const carpeta = (dir: string, name: string): Entrada => ({
	name,
	path: `${dir}/${name}`,
	size: 4096,
	is_dir: true,
});

/** Un árbol: ruta de carpeta -> sus entradas. Los tamaños recursivos salen del mapa `recursivos`. */
let arbol: Record<string, Entrada[]>;
let recursivos: Record<string, number>;

function prepararBackend() {
	responder('read_dir', ({ path }: Record<string, unknown>) => ({
		entries: arbol[path as string] ?? [],
	}));
	responder('get_dir_sizes_batch', ({ paths }: Record<string, unknown>) =>
		(paths as string[]).map((path) => ({ path, size: recursivos[path] ?? 0 }))
	);
	responder('invalidate_dir_size_cache', () => undefined);
}

/** Una promesa que se resuelve a mano, para elegir el orden de llegada. */
function diferida<T>() {
	let resolver!: (valor: T) => void;
	let rechazar!: (razon: unknown) => void;
	const promesa = new Promise<T>((ok, mal) => {
		resolver = ok;
		rechazar = mal;
	});
	return { promesa, resolver, rechazar };
}

const vaciar = async () => {
	for (let i = 0; i < 6; i++) await new Promise((sigue) => setTimeout(sigue, 0));
};

beforeEach(() => {
	olvidarTodo();
	setActivePinia(createPinia());
	arbol = {
		'/r': [archivo('/r', 'a.txt', 10), carpeta('/r', 'sub'), carpeta('/r', 'otra')],
		'/r/sub': [archivo('/r/sub', 'b.bin', 500), carpeta('/r/sub', 'hondo')],
		'/r/sub/hondo': [archivo('/r/sub/hondo', 'c.bin', 7)],
		'/r/otra': [archivo('/r/otra', 'd.bin', 3)],
	};
	recursivos = { '/r/sub': 600, '/r/otra': 50, '/r/sub/hondo': 70 };
	prepararBackend();
});

describe('analizador de disco: abrir y cerrar', () => {
	test('abrir carga los nodos del nivel con los tamaños recursivos y deja la pila en la raíz', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');

		expect(store.isOpen).toBe(true);
		expect(store.isLoading).toBe(false);
		expect(store.stack).toEqual(['/r']);
		expect(store.currentPath).toBe('/r');
		expect(store.rootPath).toBe('/r');
		expect(store.nodes.map((n) => [n.name, n.size, n.isDir])).toEqual([
			['sub', 600, true],
			['otra', 50, true],
			['a.txt', 10, false],
		]);
		expect(store.currentTotal).toBe(660);
		expect(store.error).toBeNull();
	});

	test('cerrar deja todo en blanco', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		store.close();

		expect(store.isOpen).toBe(false);
		expect(store.stack).toEqual([]);
		expect(store.nodes).toEqual([]);
		expect(store.isLoading).toBe(false);
		expect(store.error).toBeNull();
		expect(store.currentPath).toBeNull();
	});

	test('cerrar con una carga en vuelo: al resolver no repone los nodos', async () => {
		const lectura = diferida<{ entries: Entrada[] }>();
		responder('read_dir', () => lectura.promesa);
		const store = useDiskAnalyzerStore();

		const carga = store.open('/r');
		await vaciar();
		expect(store.isLoading).toBe(true);

		store.close();
		lectura.resolver({ entries: arbol['/r'] });
		await carga;
		await vaciar();

		expect(store.nodes).toEqual([]);
		expect(store.stack).toEqual([]);
		expect(store.isLoading).toBe(false);
		expect(store.isOpen).toBe(false);
	});
});

describe('analizador de disco: moverse por la pila', () => {
	test('entrar agrega la carpeta a la pila y recarga sus nodos', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.enter('/r/sub');

		expect(store.stack).toEqual(['/r', '/r/sub']);
		expect(store.canGoUp).toBe(true);
		expect(store.nodes.map((n) => n.name)).toEqual(['b.bin', 'hondo']);
		expect(pedidos('read_dir').map((p) => p.argumentos.path)).toEqual(['/r', '/r/sub']);
	});

	test('subir quita el último nivel y recarga el anterior', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.enter('/r/sub');
		await store.goUp();

		expect(store.stack).toEqual(['/r']);
		expect(store.canGoUp).toBe(false);
		expect(store.nodes.map((n) => n.name)).toEqual(['sub', 'otra', 'a.txt']);
	});

	test('subir en la raíz no hace nada ni vuelve a leer', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		const lecturas = pedidos('read_dir').length;
		await store.goUp();

		expect(store.stack).toEqual(['/r']);
		expect(pedidos('read_dir').length).toBe(lecturas);
	});

	test('ir a un nivel anterior recorta la pila hasta él y recarga', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.enter('/r/sub');
		await store.enter('/r/sub/hondo');
		await store.goTo(1);

		expect(store.stack).toEqual(['/r', '/r/sub']);
		expect(store.currentPath).toBe('/r/sub');
		expect(store.nodes.map((n) => n.name)).toEqual(['b.bin', 'hondo']);
	});

	test('ir a la raíz por índice 0 deja sólo la raíz', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.enter('/r/sub');
		await store.goTo(0);

		expect(store.stack).toEqual(['/r']);
	});

	test('ir a un índice negativo no hace nada', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.enter('/r/sub');
		const lecturas = pedidos('read_dir').length;
		await store.goTo(-1);

		expect(store.stack).toEqual(['/r', '/r/sub']);
		expect(pedidos('read_dir').length).toBe(lecturas);
	});

	test('ir al nivel actual (el último) no hace nada', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.enter('/r/sub');
		const lecturas = pedidos('read_dir').length;
		await store.goTo(1);
		await store.goTo(7);

		expect(store.stack).toEqual(['/r', '/r/sub']);
		expect(pedidos('read_dir').length).toBe(lecturas);
	});
});

describe('analizador de disco: cargas que se pisan', () => {
	test('una carga vieja que termina después de una nueva no pisa los nodos', async () => {
		const lecturaA = diferida<{ entries: Entrada[] }>();
		const lecturaB = diferida<{ entries: Entrada[] }>();
		responder('read_dir', ({ path }: Record<string, unknown>) =>
			path === '/a' ? lecturaA.promesa : lecturaB.promesa
		);
		const store = useDiskAnalyzerStore();

		const cargaA = store.open('/a');
		await vaciar();
		const cargaB = store.open('/b');
		await vaciar();

		lecturaB.resolver({ entries: [archivo('/b', 'de-b', 5)] });
		await cargaB;
		expect(store.nodes.map((n) => n.name)).toEqual(['de-b']);
		expect(store.isLoading).toBe(false);

		lecturaA.resolver({ entries: [archivo('/a', 'de-a', 99)] });
		await cargaA;
		await vaciar();

		expect(store.nodes.map((n) => n.name)).toEqual(['de-b']);
		expect(store.isLoading).toBe(false);
		expect(store.error).toBeNull();
		expect(store.currentPath).toBe('/b');
	});

	test('mientras la nueva carga sigue en vuelo, la vieja que termina no apaga isLoading', async () => {
		const lecturaA = diferida<{ entries: Entrada[] }>();
		const lecturaB = diferida<{ entries: Entrada[] }>();
		responder('read_dir', ({ path }: Record<string, unknown>) =>
			path === '/a' ? lecturaA.promesa : lecturaB.promesa
		);
		const store = useDiskAnalyzerStore();

		const cargaA = store.open('/a');
		await vaciar();
		const cargaB = store.open('/b');
		await vaciar();

		lecturaA.resolver({ entries: [archivo('/a', 'de-a', 99)] });
		await cargaA;
		await vaciar();

		expect(store.isLoading).toBe(true);
		expect(store.nodes).toEqual([]);

		lecturaB.resolver({ entries: [archivo('/b', 'de-b', 5)] });
		await cargaB;
		expect(store.isLoading).toBe(false);
		expect(store.nodes.map((n) => n.name)).toEqual(['de-b']);
	});

	test('el error de una carga vieja no pisa los nodos de la nueva', async () => {
		const consola = spyOn(console, 'error').mockImplementation(() => {});
		const lecturaA = diferida<{ entries: Entrada[] }>();
		responder('read_dir', ({ path }: Record<string, unknown>) =>
			path === '/a' ? lecturaA.promesa : { entries: [archivo('/b', 'de-b', 5)] }
		);
		const store = useDiskAnalyzerStore();

		const cargaA = store.open('/a');
		await vaciar();
		await store.open('/b');

		lecturaA.rechazar(new Error('tarde y mal'));
		await cargaA;
		await vaciar();

		expect(store.error).toBeNull();
		expect(store.nodes.map((n) => n.name)).toEqual(['de-b']);
		consola.mockRestore();
	});
});

describe('analizador de disco: errores de carga', () => {
	test('si read_dir falla deja el error, sin nodos y sin cargando', async () => {
		const consola = spyOn(console, 'error').mockImplementation(() => {});
		responder('read_dir', () => {
			throw new Error('permiso denegado');
		});
		const store = useDiskAnalyzerStore();
		await store.open('/r');

		expect(store.error).toContain('permiso denegado');
		expect(store.nodes).toEqual([]);
		expect(store.isLoading).toBe(false);
		consola.mockRestore();
	});

	test('si get_dir_sizes_batch falla deja el error y sin nodos', async () => {
		const consola = spyOn(console, 'error').mockImplementation(() => {});
		responder('get_dir_sizes_batch', () => {
			throw new Error('sin caché');
		});
		const store = useDiskAnalyzerStore();
		await store.open('/r');

		expect(store.error).toContain('sin caché');
		expect(store.nodes).toEqual([]);
		expect(store.isLoading).toBe(false);
		consola.mockRestore();
	});

	test('una carga que sale bien después de un error borra el error', async () => {
		const consola = spyOn(console, 'error').mockImplementation(() => {});
		responder('read_dir', () => {
			throw new Error('roto');
		});
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		expect(store.error).not.toBeNull();

		prepararBackend();
		await store.refresh();

		expect(store.error).toBeNull();
		expect(store.nodes.length).toBe(3);
		consola.mockRestore();
	});
});

describe('analizador de disco: refrescar', () => {
	test('invalida el caché de la ruta actual, las subcarpetas y los ancestros, y recarga', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.enter('/r/sub');
		const lecturas = pedidos('read_dir').length;

		await store.refresh();

		const invalidaciones = pedidos('invalidate_dir_size_cache');
		expect(invalidaciones.length).toBe(1);
		const rutas = invalidaciones[0].argumentos.paths as string[];
		expect(rutas).toContain('/r/sub');
		expect(rutas).toContain('/r');
		expect(rutas).toContain('/r/sub/hondo');
		expect(rutas).not.toContain('/r/sub/b.bin');
		expect(pedidos('read_dir').length).toBe(lecturas + 1);
	});

	test('si invalidar el caché falla, igual recarga', async () => {
		const consola = spyOn(console, 'error').mockImplementation(() => {});
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		responder('invalidate_dir_size_cache', () => {
			throw new Error('no se pudo');
		});
		const lecturas = pedidos('read_dir').length;
		await store.refresh();

		expect(pedidos('read_dir').length).toBe(lecturas + 1);
		expect(store.error).toBeNull();
		consola.mockRestore();
	});

	test('sin análisis abierto no hace nada', async () => {
		const store = useDiskAnalyzerStore();
		await store.refresh();

		expect(pedidos('invalidate_dir_size_cache').length).toBe(0);
		expect(pedidos('read_dir').length).toBe(0);
	});
});

describe('analizador de disco: mandar a la papelera', () => {
	test('pide la papelera sin permitir la elevación, para no caer en borrado definitivo', async () => {
		responder('delete_items', () => ({ success: true }));
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.deleteToTrash('/r/a.txt');

		const borrados = pedidos('delete_items');
		expect(borrados.length).toBe(1);
		expect(borrados[0].argumentos).toEqual({
			paths: ['/r/a.txt'],
			useTrash: true,
			allowElevation: false,
		});
		expect(borrados[0].argumentos.allowElevation).toBe(false);
	});

	test('si se borró, refresca el nivel y devuelve true', async () => {
		responder('delete_items', () => ({ success: true }));
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		const lecturas = pedidos('read_dir').length;

		const resultado = await store.deleteToTrash('/r/a.txt');

		expect(resultado).toBe(true);
		expect(pedidos('read_dir').length).toBe(lecturas + 1);
		expect(pedidos('invalidate_dir_size_cache').length).toBe(1);
	});

	test('si el analizador se cierra durante el borrado, igual se invalida el caché y no se recarga', async () => {
		const borrado = diferida<{ success: boolean }>();
		responder('delete_items', () => borrado.promesa);
		const store = useDiskAnalyzerStore();
		const tamanos = useDirSizesStore();
		responder('get_dir_size', ({ path }: Record<string, unknown>) => ({
			path,
			size: 5,
			status: 'Complete',
			file_count: 1,
			dir_count: 0,
			error: null,
		}));
		await store.open('/r');
		await store.enter('/r/sub');
		await tamanos.requestSize('/r/sub');
		const lecturas = pedidos('read_dir').length;

		const pendiente = store.deleteToTrash('/r/sub/b.bin');
		await vaciar();
		store.close();
		borrado.resolver({ success: true });
		const resultado = await pendiente;

		expect(resultado).toBe(true);
		const invalidaciones = pedidos('invalidate_dir_size_cache');
		expect(invalidaciones.length).toBe(1);
		const rutas = invalidaciones[0].argumentos.paths as string[];
		expect(rutas).toContain('/r/sub/b.bin');
		expect(rutas).toContain('/r');
		expect(rutas).toContain('/r/sub');
		expect(rutas).toContain('/r/sub/hondo');
		expect(tamanos.getSize('/r/sub')).toBeUndefined();
		expect(pedidos('read_dir').length).toBe(lecturas);
		expect(store.nodes).toEqual([]);
		expect(store.isOpen).toBe(false);
	});

	test('si se navega durante el borrado, el borrado invalida el caché pero no recarga encima', async () => {
		const borrado = diferida<{ success: boolean }>();
		responder('delete_items', () => borrado.promesa);
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.enter('/r/sub');

		const pendiente = store.deleteToTrash('/r/sub/b.bin');
		await vaciar();
		await store.goUp();
		const lecturas = pedidos('read_dir').length;
		const lotes = pedidos('get_dir_sizes_batch').length;

		borrado.resolver({ success: true });
		const resultado = await pendiente;
		await vaciar();

		expect(resultado).toBe(true);
		const invalidaciones = pedidos('invalidate_dir_size_cache');
		expect(invalidaciones.length).toBe(1);
		const rutas = invalidaciones[0].argumentos.paths as string[];
		expect(rutas).toContain('/r/sub/b.bin');
		expect(rutas).toContain('/r');
		expect(rutas).toContain('/r/sub');
		expect(pedidos('read_dir').length).toBe(lecturas);
		expect(pedidos('get_dir_sizes_batch').length).toBe(lotes);
		expect(store.stack).toEqual(['/r']);
		expect(store.nodes.map((n) => n.name)).toEqual(['sub', 'otra', 'a.txt']);
		expect(store.isLoading).toBe(false);
	});

	test('si el borrado falla no refresca y devuelve false', async () => {
		responder('delete_items', () => ({ success: false }));
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		const lecturas = pedidos('read_dir').length;

		const resultado = await store.deleteToTrash('/r/a.txt');

		expect(resultado).toBe(false);
		expect(pedidos('read_dir').length).toBe(lecturas);
		expect(pedidos('invalidate_dir_size_cache').length).toBe(0);
	});
});

describe('analizador de disco: entrar a la carpeta actual', () => {
	test('un segundo enter sobre la misma carpeta no apila ni vuelve a leer', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.enter('/r/sub');
		const lecturas = pedidos('read_dir').length;

		await store.enter('/r/sub');

		expect(store.stack).toEqual(['/r', '/r/sub']);
		expect(pedidos('read_dir').length).toBe(lecturas);
	});

	test('después de un doble enter, subir sí vuelve a la carpeta anterior', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.enter('/r/sub');
		await store.enter('/r/sub');
		await store.goUp();

		expect(store.stack).toEqual(['/r']);
		expect(store.currentPath).toBe('/r');
	});

	test('entrar a una subcarpeta distinta sigue apilando', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.enter('/r/sub');
		await store.enter('/r/sub/hondo');

		expect(store.stack).toEqual(['/r', '/r/sub', '/r/sub/hondo']);
	});
});

describe('analizador de disco: refrescar y el caché local de tamaños', () => {
	const resultado = (path: string, size: number) => ({
		path,
		size,
		status: 'Complete' as const,
		file_count: 1,
		dir_count: 0,
		error: null,
	});

	test('vacía el caché local del navegador de carpetas', async () => {
		responder('get_dir_size', ({ path }: Record<string, unknown>) =>
			resultado(path as string, 999)
		);
		const store = useDiskAnalyzerStore();
		const tamanos = useDirSizesStore();
		await store.open('/r');
		await tamanos.requestSize('/r/sub');
		await tamanos.requestSize('/otra/ruta');
		expect(tamanos.getSize('/r/sub')?.size).toBe(999);

		await store.refresh();

		expect(tamanos.getSize('/r/sub')).toBeUndefined();
		expect(tamanos.getSize('/otra/ruta')).toBeUndefined();
	});

	test('invalida el caché del backend una sola vez', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.refresh();

		const invalidaciones = pedidos('invalidate_dir_size_cache');
		expect(invalidaciones.length).toBe(1);
		expect(invalidaciones[0].argumentos.paths).toEqual(['/r', '/r/sub', '/r/otra']);
	});
});

describe('analizador de disco: refrescar no pisa una navegación posterior', () => {
	test('si se navega mientras se invalida, el refresco viejo no recarga', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		const invalidacion = diferida<undefined>();
		responder('invalidate_dir_size_cache', () => invalidacion.promesa);

		const refresco = store.refresh();
		await vaciar();
		await store.enter('/r/sub');
		const lecturas = pedidos('read_dir').length;

		invalidacion.resolver(undefined);
		await refresco;
		await vaciar();

		expect(pedidos('read_dir').length).toBe(lecturas);
		expect(store.stack).toEqual(['/r', '/r/sub']);
		expect(store.nodes.map((n) => n.name)).toEqual(['b.bin', 'hondo']);
		expect(store.isLoading).toBe(false);
	});

	test('si se cierra mientras se invalida, el refresco no reabre ni repone nada', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		const invalidacion = diferida<undefined>();
		responder('invalidate_dir_size_cache', () => invalidacion.promesa);

		const refresco = store.refresh();
		await vaciar();
		store.close();
		const lecturas = pedidos('read_dir').length;

		invalidacion.resolver(undefined);
		await refresco;
		await vaciar();

		expect(pedidos('read_dir').length).toBe(lecturas);
		expect(store.nodes).toEqual([]);
		expect(store.stack).toEqual([]);
		expect(store.isOpen).toBe(false);
	});
});

describe('analizador de disco: entrar mientras un nivel carga', () => {
	test('con una carga en vuelo, enter no apila una carpeta que no es hija de la actual', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		const tamanos = diferida<Array<{ path: string; size: number }>>();
		responder('get_dir_sizes_batch', () => tamanos.promesa);

		const carga = store.enter('/r/sub');
		await vaciar();
		expect(store.isLoading).toBe(true);
		const lecturas = pedidos('read_dir').length;

		await store.enter('/r/otra');

		expect(store.stack).toEqual(['/r', '/r/sub']);
		expect(pedidos('read_dir').length).toBe(lecturas);

		tamanos.resolver([{ path: '/r/sub/hondo', size: 70 }]);
		await carga;
		expect(store.stack).toEqual(['/r', '/r/sub']);
		expect(store.isLoading).toBe(false);
	});

	test('cuando la carga termina, enter vuelve a funcionar', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		await store.enter('/r/sub');
		await store.enter('/r/sub/hondo');

		expect(store.stack).toEqual(['/r', '/r/sub', '/r/sub/hondo']);
	});
});

describe('analizador de disco: tamaños que volvieron sin terminar', () => {
	const tamano = (path: string, size: number, status: string) => ({
		path,
		size,
		status,
		file_count: 1,
		dir_count: 0,
		error: null,
	});

	function prepararParcial(estadoParcial: string, completoFinal = 'Complete') {
		responder('get_dir_sizes_batch', ({ paths }: Record<string, unknown>) =>
			(paths as string[]).map((path) =>
				path === '/r/sub' ? tamano(path, 100, estadoParcial) : tamano(path, 500, 'Complete')
			)
		);
		responder('get_dir_size', ({ path }: Record<string, unknown>) =>
			tamano(path as string, 999, completoFinal)
		);
	}

	test('la subcarpeta parcial se completa con get_dir_size y la completa se deja como vino', async () => {
		prepararParcial('Partial');
		const store = useDiskAnalyzerStore();
		await store.open('/r');

		expect(store.nodes.find((n) => n.name === 'sub')?.size).toBe(999);
		expect(store.nodes.find((n) => n.name === 'otra')?.size).toBe(500);
	});

	test('get_dir_size se pide sin tope y sólo para la ruta que no terminó', async () => {
		prepararParcial('Partial');
		const store = useDiskAnalyzerStore();
		await store.open('/r');

		const pedidosCompletos = pedidos('get_dir_size');
		expect(pedidosCompletos.length).toBe(1);
		expect(pedidosCompletos[0].argumentos).toEqual({ path: '/r/sub', timeoutMs: null });
	});

	test('un resultado Timeout también se completa', async () => {
		prepararParcial('Timeout');
		const store = useDiskAnalyzerStore();
		await store.open('/r');

		expect(store.nodes.find((n) => n.name === 'sub')?.size).toBe(999);
	});

	test('si el recálculo no termina y devolvió más, queda ese tamaño y el nodo incompleto', async () => {
		prepararParcial('Partial', 'Timeout');
		const store = useDiskAnalyzerStore();
		await store.open('/r');

		const sub = store.nodes.find((n) => n.name === 'sub');
		expect(sub?.size).toBe(999);
		expect(sub?.incomplete).toBe(true);
	});

	test('si el recálculo falla con Error, queda el parcial del batch y el nodo incompleto', async () => {
		prepararParcial('Partial', 'Error');
		responder('get_dir_size', ({ path }: Record<string, unknown>) =>
			tamano(path as string, 0, 'Error')
		);
		const store = useDiskAnalyzerStore();
		await store.open('/r');

		const sub = store.nodes.find((n) => n.name === 'sub');
		expect(sub?.size).toBe(100);
		expect(sub?.incomplete).toBe(true);
	});

	test('si el recálculo se cancela, el nodo queda incompleto', async () => {
		prepararParcial('Partial', 'Cancelled');
		const store = useDiskAnalyzerStore();
		await store.open('/r');

		expect(store.nodes.find((n) => n.name === 'sub')?.incomplete).toBe(true);
	});

	test('la carpeta que sí terminó no lleva la marca de incompleta', async () => {
		prepararParcial('Partial', 'Error');
		const store = useDiskAnalyzerStore();
		await store.open('/r');

		expect(store.nodes.find((n) => n.name === 'otra')?.incomplete).toBeUndefined();
	});

	for (const [parcial, recalculo] of [
		['Partial', 'Error'],
		['Error', 'Cancelled'],
	] as const) {
		test(`una carpeta de tamaño 0 que no se pudo calcular (${parcial} y luego ${recalculo}) da total 0 incompleto`, async () => {
			arbol['/z'] = [carpeta('/z', 'ilegible')];
			responder('get_dir_sizes_batch', ({ paths }: Record<string, unknown>) =>
				(paths as string[]).map((path) => tamano(path, 0, parcial))
			);
			responder('get_dir_size', ({ path }: Record<string, unknown>) =>
				tamano(path as string, 0, recalculo)
			);
			const store = useDiskAnalyzerStore();
			await store.open('/z');

			expect(store.currentTotal).toBe(0);
			expect(store.currentTotalIncomplete).toBe(true);
			expect(store.nodes.length).toBe(1);
			expect(store.nodes[0].size).toBe(0);
			expect(store.nodes[0].incomplete).toBe(true);
			expect(store.error).toBeNull();
		});
	}

	test('una carpeta vacía de verdad da total 0 sin marca de incompleto', async () => {
		arbol['/z'] = [carpeta('/z', 'vacia')];
		responder('get_dir_sizes_batch', ({ paths }: Record<string, unknown>) =>
			(paths as string[]).map((path) => tamano(path, 0, 'Complete'))
		);
		const store = useDiskAnalyzerStore();
		await store.open('/z');

		expect(store.currentTotal).toBe(0);
		expect(store.currentTotalIncomplete).toBe(false);
	});

	test('si el recálculo termina, el nodo no queda marcado', async () => {
		prepararParcial('Partial');
		const store = useDiskAnalyzerStore();
		await store.open('/r');

		expect(store.nodes.find((n) => n.name === 'sub')?.incomplete).toBeUndefined();
		expect(store.currentTotalIncomplete).toBe(false);
	});

	test('el total del nivel se marca incompleto cuando algún nodo lo está', async () => {
		prepararParcial('Partial', 'Error');
		const store = useDiskAnalyzerStore();
		await store.open('/r');

		expect(store.currentTotalIncomplete).toBe(true);
	});

	test('el total del nivel no se marca si todo vino completo', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');

		expect(store.currentTotalIncomplete).toBe(false);
	});

	test('si todo vino completo no se llama a get_dir_size', async () => {
		const store = useDiskAnalyzerStore();
		await store.open('/r');
		responder('get_dir_sizes_batch', ({ paths }: Record<string, unknown>) =>
			(paths as string[]).map((path) => tamano(path, 5, 'Complete'))
		);
		await store.refresh();

		expect(pedidos('get_dir_size').length).toBe(0);
	});
});
