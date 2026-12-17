/**
 * Lo que comparten las vistas de archivos (`use-entry-view`): el mapa del
 * portapapeles, la barra espaciadora y el registro de desplazamiento de las
 * vistas lineales.
 */

import { beforeEach, describe, expect, test } from 'bun:test';
import { mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { defineComponent, h, nextTick, ref } from 'vue';
import {
	preventSpaceScroll,
	useClipboardPaths,
	useLinearEntryScroll,
} from '@/composables/file-browser/use-entry-view';
import {
	type FileBrowserContext,
	provideFileBrowserContext,
} from '@/composables/file-browser/use-file-browser-context';
import { useClipboardStore } from '@/stores/runtime/clipboard';
import type { DirEntry } from '@/types/dir-entry';
import { olvidarTodo } from './dobles';

const entrada = (name: string): DirEntry =>
	({ name, path: `/casa/${name}`, is_dir: false, is_file: true, size: 1 }) as DirEntry;

beforeEach(() => {
	setActivePinia(createPinia());
	olvidarTodo();
});

describe('preventSpaceScroll', () => {
	function tecla(code: string) {
		const evento = new KeyboardEvent('keydown', { code, cancelable: true });
		preventSpaceScroll(evento);
		return evento.defaultPrevented;
	}

	test('la barra espaciadora no desplaza la vista', () => {
		expect(tecla('Space')).toBe(true);
	});

	test('las demás teclas siguen con su comportamiento', () => {
		expect(tecla('Enter')).toBe(false);
		expect(tecla('ArrowDown')).toBe(false);
	});
});

describe('useClipboardPaths', () => {
	function mapa() {
		let resultado!: ReturnType<typeof useClipboardPaths>;
		mount(
			defineComponent({
				setup() {
					resultado = useClipboardPaths();
					return () => h('div');
				},
			})
		);
		return resultado.clipboardPathsMap;
	}

	test('sin nada en el portapapeles el mapa está vacío', () => {
		expect(mapa().value.size).toBe(0);
	});

	test('cada ruta copiada figura con el tipo de la operación', () => {
		const store = useClipboardStore();
		store.setClipboard('copy', [entrada('a'), entrada('b')]);
		const m = mapa();
		expect([...m.value.entries()]).toEqual([
			['/casa/a', 'copy'],
			['/casa/b', 'copy'],
		]);

		store.setClipboard('move', [entrada('c')]);
		expect([...m.value.entries()]).toEqual([['/casa/c', 'move']]);
	});

	test('con la barra suprimida el mapa queda vacío, y vuelve al reactivarla', () => {
		const store = useClipboardStore();
		store.setClipboard('copy', [entrada('a')]);
		const m = mapa();
		expect(m.value.size).toBe(1);

		store.isToolbarSuppressed = true;
		expect(m.value.size).toBe(0);

		store.isToolbarSuppressed = false;
		expect(m.value.size).toBe(1);
	});
});

describe('useLinearEntryScroll', () => {
	type Desplazar = (path: string) => boolean;
	let desplazar: Desplazar | null;
	let secciones: Array<Array<{ entradas: DirEntry[]; columnas: number }>>;

	function montar(entradas: { value: DirEntry[] }) {
		desplazar = null;
		secciones = [];
		const ctx = {
			registrarDesplazamiento: (fn: Desplazar) => {
				desplazar = fn;
			},
			registrarSeccionesVisuales: (s: (typeof secciones)[number]) => {
				secciones.push(s);
			},
		} as unknown as FileBrowserContext;
		let devuelto!: ReturnType<typeof useLinearEntryScroll>;
		const anfitrion = defineComponent({
			setup() {
				provideFileBrowserContext(ctx);
				return () => h(Hijo);
			},
		});
		const Hijo = defineComponent({
			setup() {
				devuelto = useLinearEntryScroll(() => entradas.value);
				return () => h('div');
			},
		});
		mount(anfitrion);
		return devuelto;
	}

	test('registra una sola sección de una columna con las entradas', () => {
		const lista = [entrada('a'), entrada('b')];
		montar(ref(lista));
		expect(secciones.length).toBeGreaterThan(0);
		expect(secciones.at(-1)).toEqual([{ entradas: lista, columnas: 1 }]);
	});

	test('si cambian las entradas, se vuelve a registrar la sección', async () => {
		const entradas = ref([entrada('a')]);
		montar(entradas);
		entradas.value = [entrada('a'), entrada('z')];
		await nextTick();
		expect(secciones.at(-1)?.[0].entradas.map((e) => e.name)).toEqual(['a', 'z']);
	});

	test('desplazar a una ruta que no está devuelve false y no toca el desplazador', () => {
		const llamadas: number[] = [];
		const { setDesplazador } = montar(ref([entrada('a')]));
		setDesplazador({ scrollToItem: (i: number) => llamadas.push(i) });
		expect(desplazar?.('/casa/no-existe')).toBe(false);
		expect(llamadas).toEqual([]);
	});

	test('desplazar a una ruta existente lleva el desplazador a su índice', () => {
		const llamadas: number[] = [];
		const { setDesplazador } = montar(ref([entrada('a'), entrada('b'), entrada('c')]));
		setDesplazador({ scrollToItem: (i: number) => llamadas.push(i) });
		expect(desplazar?.('/casa/c')).toBe(true);
		expect(desplazar?.('/casa/a')).toBe(true);
		expect(llamadas).toEqual([2, 0]);
	});

	test('sin desplazador (aún no montado) la ruta existente igual se da por atendida', () => {
		const { setDesplazador } = montar(ref([entrada('a')]));
		setDesplazador(null);
		expect(desplazar?.('/casa/a')).toBe(true);
	});
});
