<!-- SPDX-License-Identifier: GPL-3.0-or-later
License: GNU GPLv3 or later. See the license file in the project root for more information.
Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.
-->

<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { useConfigStore } from '@vasakgroup/plugin-config-manager';
import { onErrorCaptured, onMounted, onUnmounted, type Ref, ref } from 'vue';
import TextContextMenu from '@/components/ui/TextContextMenu.vue';
import ToastContainer from '@/components/ui/toast/ToastContainer.vue';
import WindowAppLayout from '@/layouts/WindowAppLayout.vue';
import { useGlobalSearchStore } from '@/stores/runtime/global-search';
import { useShortcutsStore } from '@/stores/runtime/shortcuts';
import { useUserLayoutStore } from '@/stores/storage/user-layout';
import { useUserPathsStore } from '@/stores/storage/user-paths';
import { useUserSettingsStore } from '@/stores/storage/user-settings';
import { useWorkspacesStore } from '@/stores/storage/workspaces';
import { saveTheme } from '@/tools/theme-cache';
import { conReintento } from '@/utils/handshake';

let unListenConfig: Ref<UnlistenFn | null> = ref(null);
// El backend avisa con `open-paths` cuando otra invocación —instancia única o
// `org.freedesktop.FileManager1`— pide abrir carpetas en esta ventana.
let unListenOpenPaths: Ref<UnlistenFn | null> = ref(null);

// El estado de la primera lectura de la configuración. Va en su propio bloque
// dentro de `onMounted`: antes estaba en el mismo `try` que `shortcutsStore.init()`,
// así que una config ilegible saltaba al `catch` y los atajos de teclado nunca
// se inicializaban — un fallo de tema no puede apagar los atajos.
const configLoading = ref(true);
const configError = ref(false);

// Cuánto se espera a la configuración antes de seguir sin ella. Dos lecturas
// al proceso de Rust tardan milisegundos; el tope es para que un backend
// colgado no deje los atajos y la búsqueda global sin inicializar.
const PLAZO_CONFIG_MS = 3000;

onErrorCaptured((err, instance, info) => {
	// Handle nextSibling and emitsOptions errors gracefully
	if (err instanceof TypeError) {
		const message = String(err);
		if (message.includes('nextSibling') || message.includes('emitsOptions')) {
			console.warn('Recovered from DOM/component error:', message);
			return false;
		}
	}
	if (err instanceof DOMException || String(err).includes('InvalidCharacterError')) {
		console.error(
			'[InvalidCharacterError captured]',
			{
				name: err.name,
				message: err.message,
				code: (err as any).code,
				stack: err.stack?.split('\n').slice(0, 5).join('\n'),
			},
			'info:',
			info,
			'component:',
			(instance as any)?.type?.__name || (instance as any)?.type?.name
		);
		return false;
	}
	return true;
});

window.addEventListener('unhandledrejection', (event) => {
	console.error('[Unhandled Rejection]', event.reason, 'stack:', event.reason?.stack);
});

onMounted(async () => {
	// Baja el consumo de memoria del WebKit de esta ventana. No espera: nada de
	// lo de abajo depende de él, y si falla la ventana anda igual, sólo gasta más.
	invoke('tune_webview').catch((error) => console.warn('No se pudo afinar el WebKit', error));

	// Los stores de rutas, layout y espacios de trabajo primero: sin ellos el
	// gestor no puede trabajar. Van en su propio `try` para que un fallo acá
	// no salte al final y deje el banner de configuración clavado en
	// «Cargando…» para siempre, que es lo que pasaba con el `try` único.
	try {
		const userPathsStore = useUserPathsStore();
		const userLayoutStore = useUserLayoutStore();
		const userSettingsStore = useUserSettingsStore();
		const workspacesStore = useWorkspacesStore();

		await userPathsStore.init();
		await userLayoutStore.init();
		// Después de las rutas: guarda en `appUserDataSettingsPath`. Aplica las
		// preferencias (movimiento, bajo consumo, tamaño de texto) antes de que la
		// ventana se muestre, así no hay salto al abrir.
		await userSettingsStore.init();
		const isMainWindow = getCurrentWindow().label === 'main';

		// Ventana `fm-*`: no restaura el espacio de trabajo persistido (es de la
		// principal); arranca con las rutas que el backend le dejó pendientes.
		await workspacesStore.init(
			isMainWindow ? undefined : await invoke<string[]>('take_pending_paths')
		);

		// Si nos abrieron con una ruta —«abrir carpeta contenedora» de una
		// descarga, un directorio desde otra aplicación—, esa carpeta va en una
		// pestaña nueva y al frente. Va después de restaurar el espacio de
		// trabajo para no pisar las pestañas que ya tenías.
		const requestedPath = isMainWindow ? await invoke<string | null>('startup_path') : null;

		if (requestedPath) {
			await workspacesStore.openNewTabGroup(requestedPath);
		}
	} catch (error: any) {
		console.error('Error al restaurar el espacio de trabajo', error);
	}

	// En su propio bloque, fuera del `try` de los `init`: las invocaciones
	// posteriores —abrir una carpeta desde otra app, o un segundo
	// `vasak-file-manager <ruta>`— no abren otra ventana, el backend las rutea
	// acá. Si quedara colgado del `try` de arriba, un `init` que falle dejaría la
	// ventana ignorando en silencio toda apertura por instancia única y bus.
	try {
		const workspacesStore = useWorkspacesStore();

		// Las aperturas se encadenan en una sola promesa FIFO: el lote de arranque
		// —rutas que el `route` dejó pendientes mientras la ventana inicializaba— y
		// los eventos `open-paths` en vivo comparten la misma cola. Sin esto, una
		// apertura en vuelo del lote puede dejar que un evento en vivo se cuele en el
		// medio: todas las pestañas abren igual, pero queda al frente una más vieja
		// en vez de la última pedida. Cada apertura atrapa su propio error para no
		// cortar las que siguen.
		let openQueue: Promise<void> = Promise.resolve();
		const enqueueOpen = (path: string): Promise<void> => {
			openQueue = openQueue
				.then(() => workspacesStore.openNewTabGroup(path))
				.catch((error: unknown) => console.error('No se pudo abrir la ruta encolada', path, error));
			return openQueue;
		};

		// Hasta tener encolado el lote de arranque —más viejo que cualquier evento en
		// vivo—, los eventos en vivo se retienen para no adelantarse a él.
		let startupDrained = false;
		const bufferedLive: string[] = [];

		unListenOpenPaths.value = await getCurrentWebviewWindow().listen<string[]>(
			'open-paths',
			async (event) => {
				// El payload entero se encola antes de ceder: esperar ruta por ruta
				// dejaría que otro evento en vivo se colara entre sus rutas. Después se
				// espera sólo la cola de la última para reflejar que las aperturas
				// terminaron, sin ceder en el medio del lote.
				let tail: Promise<void> | undefined;
				for (const path of event.payload) {
					if (startupDrained) tail = enqueueOpen(path);
					else bufferedLive.push(path);
				}
				if (tail) await tail;
			}
		);

		// Handshake de readiness: ya montado el listener, se avisa al backend y se
		// reclaman las rutas externas (bus / instancia única) que hayan llegado
		// mientras la ventana todavía inicializaba. Sin esto, un pedido dirigido a una
		// ventana recién enfocada o recién creada se perdía: `route` emitía una vez,
		// antes de que este listener existiera. Va después de registrar el listener
		// para que las siguientes ya lleguen por emisión directa.
		// Se reintenta: si este `invoke` rechaza y no se reintentara, la ventana
		// nunca quedaría marcada lista en el backend y dejaría de recibir las
		// aperturas externas para siempre. Si aun así se agotan los intentos, se
		// avisa (degradación visible) y se sigue —no se corta—, para que la cola en
		// vivo igual se habilite abajo en vez de quedar retenida sin fin.
		let pendingExternalPaths: string[] = [];
		try {
			pendingExternalPaths = await conReintento(() => invoke<string[]>('window_ready_for_paths'));
		} catch (handshakeError: any) {
			console.error(
				'El handshake de readiness falló tras reintentar; esta ventana puede no recibir aperturas externas',
				handshakeError
			);
		}
		// El lote entero se encola antes de ceder: encolar y esperar ruta por ruta
		// dejaría que un evento en vivo entrara en el medio del lote. La promesa que
		// devuelve `enqueueOpen` ya atrapa su propio error, así que se descarta con
		// `void` (se espera el drenaje al final de la cola, no cada apertura).
		for (const path of pendingExternalPaths ?? []) void enqueueOpen(path);
		// Encolado el lote, se habilitan los eventos en vivo: primero los retenidos,
		// y de acá en más cada evento se encola directo. Va fuera del `catch` para
		// que un handshake fallido no deje los eventos en vivo retenidos para siempre.
		startupDrained = true;
		for (const path of bufferedLive) void enqueueOpen(path);
		bufferedLive.length = 0;
	} catch (error: any) {
		console.error('No se pudo escuchar las aperturas del backend', error);
	}

	// La configuración en su propio bloque —y con plazo—: ni un error ni un
	// backend colgado pueden impedir que más abajo se registren los atajos y
	// la búsqueda global. Si el plazo se vence, se sigue con los colores por
	// omisión; si la lectura termina después, el tema se aplica igual.
	const configStore = useConfigStore();
	try {
		const lectura = configStore.loadConfig();
		// Si vence el plazo y después la lectura falla, ese rechazo no puede
		// quedar sin atender.
		lectura.catch(() => {});
		// Se guarda el tema apenas el gestor lo aplica, también si eso pasa
		// después del plazo: el próximo arranque lo reaplica desde `index.html`.
		lectura.then(() => saveTheme()).catch(() => {});
		await Promise.race([lectura, new Promise((resolve) => setTimeout(resolve, PLAZO_CONFIG_MS))]);
		configLoading.value = false;
	} catch (configError_: any) {
		configLoading.value = false;
		configError.value = true;
		console.error('Error al cargar la configuración', configError_);
	}

	// Fuera del `try` de la lectura: aunque esa falle o venza el plazo, los
	// cambios de configuración de después tienen que poder aplicarse.
	try {
		unListenConfig.value = await listen('config-changed', async () => {
			document.startViewTransition(() => {
				configStore.loadConfig().then(() => saveTheme());
			});
		});
	} catch (listenError: any) {
		console.error('No se pudo escuchar los cambios de configuración', listenError);
	}

	try {
		//disableWebViewFeatures();
		useShortcutsStore().init();
	} catch (error: any) {
		console.error('No se pudieron registrar los atajos de teclado', error);
	}

	// La búsqueda global se inicializa acá y no en su propia vista: es lo que
	// engancha la señal de inactividad del compositor, y esa señal es la que
	// decide cuándo reindexar. Colgada de abrir el panel, quien no lo abría
	// nunca no reindexaba nunca —hasta ahora nadie llamaba a `initOnLaunch`,
	// así que no reindexaba nadie—.
	//
	// Sin `await` y con su propio catch: si el índice no se puede inicializar,
	// el gestor de archivos tiene que abrir igual. Lo demás de este bloque ya
	// terminó, así que no hay nada que se quede esperando.
	void useGlobalSearchStore()
		.initOnLaunch()
		.catch((error) => console.error('No se pudo inicializar la búsqueda global', error));
});

onUnmounted(() => {
	if (unListenConfig.value !== null) {
		unListenConfig.value();
	}
	if (unListenOpenPaths.value !== null) {
		unListenOpenPaths.value();
	}
});
</script>

<template>
  <div v-if="configLoading" class="config-status">
    Cargando configuración…
  </div>
  <div v-else-if="configError" class="error-banner">
    Error al cargar configuración. Usando valores por defecto.
  </div>
  <WindowAppLayout />
  <ToastContainer />
  <!-- Una sola vez: escucha en el documento, así los diálogos que aparecen y
       desaparecen no tienen que acordarse de nada. -->
  <TextContextMenu />
</template>
