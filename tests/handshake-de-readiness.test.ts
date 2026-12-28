/**
 * Handshake `window_ready_for_paths` desde `App.vue` (#219).
 *
 * Si ese `invoke` rechaza una vez, la ventana tiene que reintentar y recibir
 * igual la ruta externa; si rechaza siempre, tiene que degradar sin dejar los
 * eventos `open-paths` en vivo retenidos para siempre.
 */

import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { mount, type VueWrapper } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import App from '@/App.vue';
import { useGlobalSearchStore } from '@/stores/runtime/global-search';
import { useShortcutsStore } from '@/stores/runtime/shortcuts';
import { useUserLayoutStore } from '@/stores/storage/user-layout';
import { useUserPathsStore } from '@/stores/storage/user-paths';
import { useWorkspacesStore } from '@/stores/storage/workspaces';
import { emitir, olvidarTodo, pedidos, responder } from './dobles';

/** Espera a que `condicion` se cumpla sin dormir un tiempo fijo. */
async function hasta(condicion: () => boolean, limiteMs = 3000) {
	const inicio = Date.now();
	while (!condicion()) {
		if (Date.now() - inicio > limiteMs) throw new Error('la condición no se cumplió a tiempo');
		await new Promise((sigue) => setTimeout(sigue, 5));
	}
}

let abiertas: Array<string | undefined>;
let consolaError: ReturnType<typeof mock>;
const consolaErrorOriginal = console.error;

async function abrirLaVentana(handshake: () => unknown): Promise<VueWrapper> {
	olvidarTodo();
	abiertas = [];
	responder('startup_path', () => null);
	responder('window_ready_for_paths', handshake);

	setActivePinia(createPinia());
	useUserPathsStore().init = mock(async () => {});
	useUserLayoutStore().init = mock(async () => {});
	const espacios = useWorkspacesStore();
	espacios.init = mock(async () => {});
	espacios.openNewTabGroup = mock(async (ruta?: string) => {
		abiertas.push(ruta);
	}) as typeof espacios.openNewTabGroup;
	useShortcutsStore().init = mock(() => {});
	useGlobalSearchStore().initOnLaunch = mock(async () => {}) as never;

	return mount(App, {
		global: {
			stubs: { WindowAppLayout: true, ToastContainer: true, TextContextMenu: true },
		},
	});
}

beforeEach(() => {
	olvidarTodo();
	consolaError = mock(() => {});
	console.error = consolaError as never;
});

afterEach(() => {
	console.error = consolaErrorOriginal;
});

describe('handshake de readiness', () => {
	test('si el handshake rechaza una vez se reintenta y la ruta externa igual se abre', async () => {
		let llamadas = 0;
		const ventana = await abrirLaVentana(() => {
			llamadas++;
			if (llamadas === 1) throw new Error('el backend aún no atiende');
			return ['/ext'];
		});

		await hasta(() => abiertas.includes('/ext'));

		expect(abiertas).toEqual(['/ext']);
		expect(pedidos('window_ready_for_paths')).toHaveLength(2);
		ventana.unmount();
	});

	test('si el handshake rechaza siempre, un open-paths en vivo igual se abre', async () => {
		const ventana = await abrirLaVentana(() => {
			throw new Error('sin backend');
		});

		// Agotados los reintentos se avisa y se habilitan los eventos en vivo.
		await hasta(() => pedidos('window_ready_for_paths').length >= 4);
		await hasta(() => consolaError.mock.calls.length > 0);

		await emitir('open-paths', ['/en-vivo']);

		expect(abiertas).toEqual(['/en-vivo']);
		ventana.unmount();
	});
});
