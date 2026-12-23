/**
 * Multiventana sobre un solo backend (#213, variante B de .github#60): el lado
 * de la ventana.
 *
 * Con varias ventanas, lo que el backend dirige a una no puede escucharlo otra:
 * `open-paths` y `dir-change` se atan a la ventana propia, no a todas. Cada
 * ventana nueva (`fm-*`) arranca con las pestañas que se le pidieron y no toca
 * el espacio de trabajo persistido, que es de `main`.
 */

import { afterEach, beforeEach, describe, expect, jest, mock, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { mount } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { defineComponent, h } from 'vue';
import App from '@/App.vue';
import { useFileBrowserNavigation } from '@/composables/file-browser/use-file-browser-navigation';
import { useGlobalSearchStore } from '@/stores/runtime/global-search';
import { useShortcutsStore } from '@/stores/runtime/shortcuts';
import { useUserLayoutStore } from '@/stores/storage/user-layout';
import { useUserPathsStore } from '@/stores/storage/user-paths';
import { useWorkspacesStore } from '@/stores/storage/workspaces';
import type { ShortcutId } from '@/types/shortcut';
import type { Tab } from '@/types/workspaces';
import { escuchas, olvidarTodo, pedidos, responder } from './dobles';

type Interno = {
	metadata: { currentWindow: { label: string }; currentWebview: { label: string } };
};
const interno = () =>
	(globalThis as unknown as { __TAURI_INTERNALS__: Interno }).__TAURI_INTERNALS__;

/** Hace que `getCurrentWindow()` y `getCurrentWebviewWindow()` digan ser `label`. */
function sereLaVentana(label: string) {
	interno().metadata.currentWindow.label = label;
	interno().metadata.currentWebview.label = label;
}

const vaciarPromesas = async () => {
	for (let i = 0; i < 8; i++) await new Promise((sigue) => setTimeout(sigue, 0));
};

/** El destino con que se ató la escucha de un evento, o `undefined` si no hubo. */
function destinoDe(nombre: string) {
	const escucha = escuchas.find((una) => una.nombre === nombre);
	return (escucha?.opciones as { target?: { kind: string; label: string } } | undefined)?.target;
}

beforeEach(() => {
	olvidarTodo();
	sereLaVentana('main');
});

afterEach(() => {
	sereLaVentana('main');
	jest.useRealTimers();
});

describe('los eventos del backend se escuchan por ventana', () => {
	async function montarApp() {
		setActivePinia(createPinia());
		responder('plugin:store|get', () => [undefined, false]);
		responder('startup_path', null);
		responder('take_pending_paths', []);
		useUserPathsStore().init = mock(async () => {});
		useUserLayoutStore().init = mock(async () => {});
		const espacios = useWorkspacesStore();
		espacios.init = mock(async () => {});
		useShortcutsStore().init = mock(() => {});
		useGlobalSearchStore().initOnLaunch = mock(async () => {}) as never;
		const ventana = mount(App, {
			global: { stubs: { WindowAppLayout: true, ToastContainer: true, TextContextMenu: true } },
		});
		await vaciarPromesas();
		return ventana;
	}

	test('open-paths se ata a la propia ventana, no a todas', async () => {
		sereLaVentana('fm-4');
		const ventana = await montarApp();

		expect(destinoDe('open-paths')).toEqual({ kind: 'WebviewWindow', label: 'fm-4' });
		ventana.unmount();
	});

	test('dir-change se ata a la propia ventana, no a todas', async () => {
		sereLaVentana('fm-5');
		setActivePinia(createPinia());
		responder('read_dir', (args: Record<string, unknown>) => ({
			path: `${args.path}/`,
			entries: [],
			total_count: 0,
			dir_count: 0,
			file_count: 0,
		}));
		const tab = { path: '/home/pato' } as Tab;
		const anfitrion = defineComponent({
			setup() {
				useFileBrowserNavigation(() => tab).init();
				return () => h('div');
			},
		});
		const montada = mount(anfitrion);
		await vaciarPromesas();

		expect(destinoDe('dir-change')).toEqual({ kind: 'WebviewWindow', label: 'fm-5' });
		montada.unmount();
	});
});

describe('arranque de una ventana nueva', () => {
	async function montarApp(label: string, pendientes: string[]) {
		sereLaVentana(label);
		setActivePinia(createPinia());
		responder('plugin:store|get', () => [undefined, false]);
		responder('startup_path', '/ruta/de/arranque');
		responder('take_pending_paths', pendientes);
		useUserPathsStore().init = mock(async () => {});
		useUserLayoutStore().init = mock(async () => {});
		const espacios = useWorkspacesStore();
		const init = mock(async (_rutas?: string[]) => {});
		espacios.init = init as typeof espacios.init;
		espacios.openNewTabGroup = mock(async () => {}) as typeof espacios.openNewTabGroup;
		useShortcutsStore().init = mock(() => {});
		useGlobalSearchStore().initOnLaunch = mock(async () => {}) as never;
		const ventana = mount(App, {
			global: { stubs: { WindowAppLayout: true, ToastContainer: true, TextContextMenu: true } },
		});
		await vaciarPromesas();
		return { ventana, init, espacios };
	}

	test('la ventana fm-* reclama sus rutas pendientes y arranca con ellas', async () => {
		const { ventana, init } = await montarApp('fm-2', ['/a', '/b']);

		expect(pedidos('take_pending_paths')).toHaveLength(1);
		expect(init).toHaveBeenCalledWith(['/a', '/b']);
		ventana.unmount();
	});

	test('la ventana fm-* no usa la ruta de arranque del proceso: es de la principal', async () => {
		const { ventana, espacios } = await montarApp('fm-3', []);

		expect(pedidos('startup_path')).toHaveLength(0);
		expect(espacios.openNewTabGroup).not.toHaveBeenCalled();
		ventana.unmount();
	});

	test('la ventana principal restaura su espacio de trabajo y no reclama rutas pendientes', async () => {
		const { ventana, init, espacios } = await montarApp('main', ['/a']);

		expect(pedidos('take_pending_paths')).toHaveLength(0);
		// Restaurar lo persistido: `init` sin rutas iniciales.
		expect(init.mock.calls[0]?.[0]).toBeUndefined();
		expect(espacios.openNewTabGroup).toHaveBeenCalledWith('/ruta/de/arranque');
		ventana.unmount();
	});
});

describe('espacio de trabajo por ventana', () => {
	/** El almacén doblado: lo que se le escribe y lo que se le lee, por clave. */
	function dobleDelAlmacen() {
		responder('plugin:store|load', () => 1);
		responder('plugin:store|get', () => [undefined, false]);
		responder('plugin:store|set', () => undefined);
		responder('plugin:store|save', () => undefined);
	}
	const claves = (comando: string) => pedidos(comando).map((p) => p.argumentos.key);

	async function iniciar(label: string, rutas?: string[]) {
		jest.useFakeTimers();
		sereLaVentana(label);
		setActivePinia(createPinia());
		dobleDelAlmacen();
		const userPaths = useUserPathsStore();
		userPaths.userPaths.homeDir = '/home/pato';
		const espacios = useWorkspacesStore();
		await espacios.init(rutas);
		// Un cambio cualquiera dispara el guardado con antirrebote.
		espacios.currentWorkspace?.tabGroups.push([]);
		jest.advanceTimersByTime(1000);
		for (let i = 0; i < 30; i++) await Promise.resolve();
		return espacios;
	}

	test('la ventana principal restaura y guarda el espacio de trabajo', async () => {
		await iniciar('main');

		expect(claves('plugin:store|get')).toContain('workspaces');
		expect(claves('plugin:store|set')).toContain('workspaces');
	});

	test('una ventana fm-* ni restaura ni guarda el espacio de trabajo', async () => {
		await iniciar('fm-2', ['/a']);

		expect(claves('plugin:store|get')).not.toContain('workspaces');
		expect(claves('plugin:store|set')).not.toContain('workspaces');
	});

	test('con rutas, la ventana arranca con exactamente esas pestañas y sin home de más', async () => {
		const espacios = await iniciar('fm-2', ['/uno', '/dos', '/tres']);

		// El cambio de `iniciar` agrega un grupo vacío al final: se descarta.
		const grupos = espacios.currentWorkspace?.tabGroups.filter((g) => g.length > 0);
		expect(grupos?.map((g) => g.map((tab) => tab.path))).toEqual([['/uno'], ['/dos'], ['/tres']]);
		expect(espacios.currentWorkspace?.currentTabGroupIndex).toBe(0);
	});

	test('sin rutas, la ventana arranca con una sola pestaña en la home', async () => {
		const espacios = await iniciar('fm-2', []);

		const grupos = espacios.currentWorkspace?.tabGroups.filter((g) => g.length > 0);
		expect(grupos?.map((g) => g.map((tab) => tab.path))).toEqual([['/home/pato']]);
	});
});

describe('atajo de ventana nueva', () => {
	const teclado = (init: KeyboardEventInit) =>
		new KeyboardEvent('keydown', { cancelable: true, ...init });

	test('Ctrl+N dispara openNewWindow y no los de nueva carpeta ni nueva pestaña', async () => {
		setActivePinia(createPinia());
		const store = useShortcutsStore();
		const disparados: ShortcutId[] = [];
		for (const id of ['openNewWindow', 'newFolder', 'openNewTab'] as ShortcutId[]) {
			store.registerHandler(id, () => {
				disparados.push(id);
			});
		}

		await store.handleKeydown(teclado({ key: 'n', code: 'KeyN', ctrlKey: true }));
		await store.handleKeydown(teclado({ key: 'N', code: 'KeyN', ctrlKey: true, shiftKey: true }));
		await store.handleKeydown(teclado({ key: 't', code: 'KeyT', ctrlKey: true }));

		expect(disparados).toEqual(['openNewWindow', 'newFolder', 'openNewTab']);
	});

	test('openNewWindow está definido con Ctrl+N en el navegador', () => {
		setActivePinia(createPinia());
		const definicion = useShortcutsStore().getShortcutDefinition('openNewWindow');

		expect(definicion?.defaultKeys).toEqual({ ctrl: true, key: 'n' });
		expect(definicion?.scope).toBe('navigator');
	});
});

describe('quién pide una ventana nueva', () => {
	const leer = (ruta: string) => readFileSync(ruta, 'utf8');

	test('el atajo Ctrl+N está atado a la ventana nueva (la carpeta que abre se prueba en multiventana-correcciones)', () => {
		const barra = leer('src/components/navigator/NavigatorBarComponent.vue');

		expect(barra).toContain("registerHandler('openNewWindow'");
		expect(barra).toContain("invoke('open_new_window', { path: getFocusedPanePath() })");
	});

	test('«Abrir en ventana nueva» del menú de una carpeta invoca open_new_window con esa ruta', () => {
		const seleccion = leer('src/composables/file-browser/use-file-browser-selection.ts');
		const caso = seleccion.slice(seleccion.indexOf("case 'open-in-new-window'"));

		expect(caso.slice(0, 300)).toContain("invoke('open_new_window', { path: entries[0].path })");
	});
});
