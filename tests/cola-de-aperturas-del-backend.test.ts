/**
 * Orden de las aperturas que pide el backend (#215): el lote de arranque
 * (`window_ready_for_paths`) y los eventos `open-paths` en vivo comparten una
 * sola cola FIFO.
 *
 * Sin la cola, con `/a` y `/b` en el lote y un `/c` que llega en vivo mientras
 * `/a` todavía abre, el orden quedaba `/a, /c, /b` y la pestaña activa era la
 * más vieja (`/b`) en vez de la última pedida (`/c`). Se fuerza la carrera de
 * forma determinista con una apertura de `/a` que espera a una promesa que la
 * prueba resuelve a mano.
 */

import { beforeEach, describe, expect, mock, test } from 'bun:test';
import { mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import App from '@/App.vue';
import { useGlobalSearchStore } from '@/stores/runtime/global-search';
import { useShortcutsStore } from '@/stores/runtime/shortcuts';
import { useUserLayoutStore } from '@/stores/storage/user-layout';
import { useUserPathsStore } from '@/stores/storage/user-paths';
import { useWorkspacesStore } from '@/stores/storage/workspaces';
import { emitir, olvidarTodo, responder } from './dobles';

const vaciarPromesas = async () => {
	for (let i = 0; i < 8; i++) await new Promise((sigue) => setTimeout(sigue, 0));
};

beforeEach(() => {
	olvidarTodo();
});

describe('cola de aperturas del backend', () => {
	test('un evento en vivo que llega con el lote en vuelo abre después de todo el lote', async () => {
		olvidarTodo();
		const terminadas: Array<string | undefined> = [];
		let liberarA!: () => void;
		const esperaA = new Promise<void>((resolver) => {
			liberarA = resolver;
		});

		responder('startup_path', null);
		responder('window_ready_for_paths', ['/a', '/b']);

		setActivePinia(createPinia());
		useUserPathsStore().init = mock(async () => {});
		useUserLayoutStore().init = mock(async () => {});
		const espacios = useWorkspacesStore();
		espacios.init = mock(async () => {});
		espacios.openNewTabGroup = mock(async (ruta?: string) => {
			if (ruta === '/a') await esperaA;
			terminadas.push(ruta);
		}) as typeof espacios.openNewTabGroup;
		useShortcutsStore().init = mock(() => {});
		useGlobalSearchStore().initOnLaunch = mock(async () => {}) as never;

		const ventana = mount(App, {
			global: {
				stubs: { WindowAppLayout: true, ToastContainer: true, TextContextMenu: true },
			},
		});
		await vaciarPromesas();

		// `/a` sigue abriendo: llega `/c` en vivo en el medio del lote.
		// No se espera: el oyente en vivo espera su turno en la cola, detrás de `/a`.
		const emision = emitir('open-paths', ['/c']);
		await vaciarPromesas();
		expect(terminadas).toEqual([]);

		liberarA();
		await emision;
		await vaciarPromesas();

		expect(terminadas).toEqual(['/a', '/b', '/c']);
		ventana.unmount();
	});

	test('dos eventos en vivo concurrentes no entrelazan las rutas de cada uno', async () => {
		olvidarTodo();
		const terminadas: Array<string | undefined> = [];
		let liberarA!: () => void;
		const esperaA = new Promise<void>((resolver) => {
			liberarA = resolver;
		});

		responder('startup_path', null);
		responder('window_ready_for_paths', []);

		setActivePinia(createPinia());
		useUserPathsStore().init = mock(async () => {});
		useUserLayoutStore().init = mock(async () => {});
		const espacios = useWorkspacesStore();
		espacios.init = mock(async () => {});
		espacios.openNewTabGroup = mock(async (ruta?: string) => {
			if (ruta === '/a') await esperaA;
			terminadas.push(ruta);
		}) as typeof espacios.openNewTabGroup;
		useShortcutsStore().init = mock(() => {});
		useGlobalSearchStore().initOnLaunch = mock(async () => {}) as never;

		const ventana = mount(App, {
			global: {
				stubs: { WindowAppLayout: true, ToastContainer: true, TextContextMenu: true },
			},
		});
		await vaciarPromesas();

		// Primer evento: `/a` queda abriendo y `/b` detrás. Segundo evento: `/c`
		// llega mientras `/a` sigue abierto. Ninguno se espera todavía.
		const primero = emitir('open-paths', ['/a', '/b']);
		await vaciarPromesas();
		const segundo = emitir('open-paths', ['/c']);
		await vaciarPromesas();
		expect(terminadas).toEqual([]);

		liberarA();
		await Promise.all([primero, segundo]);
		await vaciarPromesas();

		expect(terminadas).toEqual(['/a', '/b', '/c']);
		ventana.unmount();
	});
});
