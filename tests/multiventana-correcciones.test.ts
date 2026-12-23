/**
 * Correcciones de la revisión de la multiventana (#214): lo que «Ventana nueva»
 * le manda al backend y qué pasa si el backend la rechaza.
 *
 * - Ctrl+N abre la carpeta del panel **enfocado**, no la de la última navegación:
 *   en vista dividida son distintas.
 * - Si `open_new_window` falla, quien usa el sistema lo ve (aviso de error), tanto
 *   por el atajo como por «Abrir en ventana nueva» del menú contextual.
 */

import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { defineComponent, h, ref } from 'vue';
import NavigatorBarComponent from '@/components/navigator/NavigatorBarComponent.vue';
import ResizablePanel from '@/components/ui/ResizablePanel.vue';
import { useToast } from '@/components/ui/toast/toaster';
import { useFileBrowserSelection } from '@/composables/file-browser/use-file-browser-selection';
import { useShortcutsStore } from '@/stores/runtime/shortcuts';
import { useWorkspacesStore } from '@/stores/storage/workspaces';
import type { Tab } from '@/types/workspaces';
import { olvidarTodo, pedidos, responder } from './dobles';
import { archivo, carpeta } from './support/dir-entry';

const montadas: VueWrapper[] = [];

const avisos = () =>
	[...useToast().toasts.value.values()].map((aviso) => ({
		kind: aviso.kind,
		title: aviso.title,
		description: aviso.description,
	}));

const unaPestana = (id: string, path: string): Tab => ({
	id,
	name: id,
	path,
	type: 'directory',
	paneWidth: 50,
	filterQuery: '',
	iconScale: 1,
	dirEntries: [],
	selectedDirEntries: [],
});

/** Un panel que sólo sabe avisar en qué carpeta acaba de navegar. */
const PanelFalso = defineComponent({
	props: ['tab', 'paneIndex', 'layout', 'toolbarTeleportTarget'],
	emits: ['update:current-dir-entry', 'update:selected-entries'],
	setup: () => () => h('div', { class: 'panel-falso' }),
});

beforeEach(() => {
	olvidarTodo();
	responder('list_trash', []);
	responder('get_active_calculations', []);
	responder('get_system_drives', []);
	responder('list_cloud_drives', []);
	responder('open_new_window', 'fm-1');
	setActivePinia(createPinia());
	useToast().toasts.value.clear();
});

afterEach(() => {
	while (montadas.length) montadas.pop()?.unmount();
	document.body.innerHTML = '';
});

describe('Ctrl+N abre la ventana nueva', () => {
	function barra(rutas: string[]) {
		const espacios = useWorkspacesStore();
		espacios.workspaces[0].tabGroups = [rutas.map((ruta, i) => unaPestana(`t${i}`, ruta))];
		const vista = mount(NavigatorBarComponent, {
			global: {
				stubs: {
					FileBrowserComponent: PanelFalso,
					GlobalSearchView: true,
					ClipboardToolbarComponent: true,
				},
			},
		});
		montadas.push(vista);
		return vista;
	}

	const ctrlN = () =>
		new KeyboardEvent('keydown', { key: 'n', ctrlKey: true, cancelable: true, bubbles: true });

	test('en vista dividida abre la carpeta del panel enfocado, no la de la última navegación', async () => {
		const vista = barra(['/a', '/b']);
		const paneles = vista.findAllComponents(PanelFalso);
		// La última navegación fue en el panel de `/b`...
		paneles[1].vm.$emit('update:current-dir-entry', { path: '/b' });
		// ...pero la persona enfocó el panel de `/a`.
		await vista.findAllComponents(ResizablePanel)[0].trigger('mousedown');
		await flushPromises();

		await useShortcutsStore().handleKeydown(ctrlN());
		await flushPromises();

		const hechos = pedidos('open_new_window');
		expect(hechos).toHaveLength(1);
		expect(hechos[0].argumentos).toEqual({ path: '/a' });
	});

	test('con un solo panel abre la carpeta donde está', async () => {
		const vista = barra(['/unica']);
		vista.findComponent(PanelFalso).vm.$emit('update:current-dir-entry', { path: '/unica/sub' });
		await flushPromises();

		await useShortcutsStore().handleKeydown(ctrlN());
		await flushPromises();

		expect(pedidos('open_new_window')[0].argumentos).toEqual({ path: '/unica/sub' });
	});

	test('si el backend rechaza la ventana nueva se avisa con un error', async () => {
		responder('open_new_window', () => {
			throw new Error('sin cupo');
		});
		barra(['/a']);

		await useShortcutsStore().handleKeydown(ctrlN());
		await flushPromises();

		expect(avisos()).toEqual([
			{
				kind: 'error',
				title: 'notifications.failedToOpenNewWindow',
				description: 'Error: sin cupo',
			},
		]);
	});
});

describe('«Abrir en ventana nueva» del menú contextual', () => {
	function conMenuSobre(entrada: ReturnType<typeof carpeta>) {
		const seleccion = useFileBrowserSelection(
			ref([entrada]),
			ref('/casa'),
			() => {},
			() => {},
			() => {}
		);
		seleccion.handleEntryContextMenu(entrada);
		return seleccion;
	}

	test('abre la carpeta elegida', async () => {
		conMenuSobre(carpeta('docs')).handleContextMenuAction('open-in-new-window');
		await flushPromises();

		expect(pedidos('open_new_window')[0].argumentos).toEqual({ path: '/casa/docs' });
		expect(avisos()).toEqual([]);
	});

	test('si el backend la rechaza se avisa con un error', async () => {
		responder('open_new_window', () => {
			throw new Error('sin cupo');
		});

		conMenuSobre(carpeta('docs')).handleContextMenuAction('open-in-new-window');
		await flushPromises();

		expect(avisos()).toEqual([
			{
				kind: 'error',
				title: 'notifications.failedToOpenNewWindow',
				description: 'Error: sin cupo',
			},
		]);
	});

	test('sobre un archivo no pide ninguna ventana', async () => {
		conMenuSobre(archivo('a.txt') as never).handleContextMenuAction('open-in-new-window');
		await flushPromises();

		expect(pedidos('open_new_window')).toHaveLength(0);
	});
});
