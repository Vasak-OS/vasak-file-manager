/**
 * Los modos de vista del gestor: lista, lista compacta, cuadrícula y galería.
 *
 * Tres cosas que tienen que valer:
 * - la tabla de opciones (`LAYOUT_OPTIONS`) es la fuente única y ofrece los
 *   cuatro modos en orden;
 * - un modo guardado que esta versión no conoce no deja la vista en blanco:
 *   cae en el de reserva (`normalizeLayout`, y por ahí el store);
 * - el contenido elige la vista según el modo, y sólo la lista lleva el
 *   encabezado de columnas.
 */

import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { mount, type VueWrapper } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { computed, defineComponent, h, ref } from 'vue';
import FileBrowserContentComponent from '@/components/filebrowser/FileBrowserContentComponent.vue';
import {
	FILE_BROWSER_CONTEXT_KEY,
	type FileBrowserContext,
} from '@/composables/file-browser/use-file-browser-context';
import { DEFAULT_LAYOUT, isLayout, LAYOUT_OPTIONS, normalizeLayout } from '@/constants/navigator';
import { useUserLayoutStore } from '@/stores/storage/user-layout';
import { useUserPathsStore } from '@/stores/storage/user-paths';
import type { Layout } from '@/types/navigator';
import { olvidarTodo, responder } from './dobles';

const TODOS: Layout[] = ['list', 'compactList', 'grid', 'gallery'];

describe('LAYOUT_OPTIONS', () => {
	test('ofrece los cuatro modos, en el orden en que se muestran', () => {
		expect(LAYOUT_OPTIONS.map((opcion) => opcion.value)).toEqual(TODOS);
	});

	test('cada modo lleva su clave de texto y su ícono', () => {
		expect(LAYOUT_OPTIONS).toEqual([
			{ value: 'list', labelKey: 'listLayout', icon: 'view-list-text' },
			{ value: 'compactList', labelKey: 'compactListLayout', icon: 'view-compact' },
			{ value: 'grid', labelKey: 'gridLayout', icon: 'view-grid' },
			{ value: 'gallery', labelKey: 'galleryLayout', icon: 'view-list-icons' },
		]);
	});

	test('los valores no se repiten y todos son modos válidos', () => {
		const valores = LAYOUT_OPTIONS.map((opcion) => opcion.value);
		expect(new Set(valores).size).toBe(valores.length);
		for (const valor of valores) expect(isLayout(valor)).toBe(true);
	});

	test('el modo por omisión es uno de los que se ofrecen', () => {
		expect(DEFAULT_LAYOUT).toBe('grid');
		expect(LAYOUT_OPTIONS.some((opcion) => opcion.value === DEFAULT_LAYOUT)).toBe(true);
	});
});

describe('isLayout', () => {
	test.each(TODOS)('reconoce «%s»', (modo) => {
		expect(isLayout(modo)).toBe(true);
	});

	test.each([
		['compact-list'],
		[''],
		['miller'],
		['GRID'],
		[null],
		[undefined],
		[3],
		[{}],
		[['grid']],
	])('rechaza %p', (valor) => {
		expect(isLayout(valor)).toBe(false);
	});
});

describe('normalizeLayout', () => {
	test.each(TODOS)('deja «%s» como está', (modo) => {
		expect(normalizeLayout(modo)).toBe(modo);
		expect(normalizeLayout(modo, 'list')).toBe(modo);
	});

	test.each([['miller'], [''], [null], [undefined], [7], ['compact-list']])(
		'un valor desconocido (%p) cae en el modo por omisión',
		(valor) => {
			expect(normalizeLayout(valor)).toBe(DEFAULT_LAYOUT);
		}
	);

	test('un valor desconocido cae en el modo de reserva que se pida', () => {
		expect(normalizeLayout('miller', 'gallery')).toBe('gallery');
		expect(normalizeLayout(undefined, 'list')).toBe('list');
	});
});

describe('el store de modo de vista', () => {
	const disco = new Map<string, unknown>();

	beforeEach(() => {
		olvidarTodo();
		disco.clear();
		responder('plugin:store|load', 1);
		responder('plugin:store|save', undefined);
		responder('plugin:store|set', ({ key, value }) => {
			disco.set(key as string, JSON.parse(JSON.stringify(value)));
		});
		responder('plugin:store|get', ({ key }) => [
			disco.get(key as string),
			disco.has(key as string),
		]);
		setActivePinia(createPinia());
		useUserPathsStore().customPaths.appUserDataLayoutPath = '/datos/user-layout.json';
	});

	test('sin nada guardado arranca en el modo por omisión', async () => {
		const store = useUserLayoutStore();
		await store.init();
		expect(store.layout).toBe(DEFAULT_LAYOUT);
	});

	test.each(TODOS)('recupera el modo guardado «%s»', async (modo) => {
		disco.set('layout', modo);
		const store = useUserLayoutStore();
		await store.init();
		expect(store.layout).toBe(modo);
	});

	test('un modo guardado que no se conoce cae en el modo por omisión', async () => {
		disco.set('layout', 'miller');
		const store = useUserLayoutStore();
		await store.init();
		expect(store.layout).toBe(DEFAULT_LAYOUT);
	});

	test('un modo guardado que no es texto cae en el modo por omisión', async () => {
		disco.set('layout', 42);
		const store = useUserLayoutStore();
		await store.init();
		expect(store.layout).toBe(DEFAULT_LAYOUT);
	});

	test('elegir la galería la guarda', async () => {
		const store = useUserLayoutStore();
		await store.init();
		await store.setLayout('gallery');
		expect(store.layout).toBe('gallery');
		expect(disco.get('layout')).toBe('gallery');
	});
});

describe('el contenido del navegador según el modo', () => {
	let vista: VueWrapper | null = null;

	function contexto(): FileBrowserContext {
		return {
			entries: computed(() => []),
			currentPath: computed(() => '/casa'),
			isLoading: ref(false),
			isDirectoryEmpty: computed(() => false),
			error: ref(null),
			listSortColumn: ref(null),
			listSortDirection: ref('asc'),
			selectedEntries: ref([]),
			isEntrySelected: () => false,
			getVideoThumbnail: () => undefined,
			setEntriesContainerRef: () => {},
			iconScale: ref(1),
			zoomIn: () => {},
			zoomOut: () => {},
			zoomReset: () => {},
			navigateToHome: () => {},
		} as unknown as FileBrowserContext;
	}

	/** Una vista de mentira que se anuncia con su nombre. */
	const falsa = (nombre: string) =>
		defineComponent({ setup: () => () => h('div', { 'data-vista': nombre }) });

	function montar(layout?: Layout) {
		vista = mount(FileBrowserContentComponent, {
			props: { layout },
			global: {
				provide: { [FILE_BROWSER_CONTEXT_KEY as symbol]: contexto() },
				stubs: {
					transition: false,
					FileBrowserListView: falsa('lista'),
					FileBrowserCompactListView: falsa('compacta'),
					FileBrowserGridView: falsa('cuadricula'),
					FileBrowserGalleryView: falsa('galeria'),
				},
			},
		});
		return vista;
	}

	const vistas = () =>
		[...(vista?.element.querySelectorAll('[data-vista]') ?? [])].map((e) =>
			e.getAttribute('data-vista')
		);

	beforeEach(() => {
		setActivePinia(createPinia());
		olvidarTodo();
	});

	afterEach(() => {
		vista?.unmount();
		vista = null;
	});

	test.each([
		['list', 'lista'],
		['compactList', 'compacta'],
		['grid', 'cuadricula'],
		['gallery', 'galeria'],
	] as const)('con «%s» dibuja sólo la vista «%s»', (modo, esperada) => {
		montar(modo);
		expect(vistas()).toEqual([esperada]);
	});

	test('sin modo dibuja la vista del modo por omisión', () => {
		montar(undefined);
		expect(vistas()).toEqual(['cuadricula']);
	});

	test('sólo la lista completa lleva el encabezado de columnas', () => {
		const conEncabezado = (modo: Layout) => {
			const v = montar(modo);
			const hay = v.html().includes('fileBrowser.name');
			v.unmount();
			vista = null;
			return hay;
		};

		expect(conEncabezado('list')).toBe(true);
		expect(conEncabezado('compactList')).toBe(false);
		expect(conEncabezado('grid')).toBe(false);
		expect(conEncabezado('gallery')).toBe(false);
	});
});
