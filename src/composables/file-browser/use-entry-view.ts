// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

import { storeToRefs } from 'pinia';
import { type ComputedRef, computed, ref, watchEffect } from 'vue';
import { useFileBrowserContext } from '@/composables/file-browser/use-file-browser-context';
import { useClipboardStore } from '@/stores/runtime/clipboard';
import type { DirEntry } from '@/types/dir-entry';

/**
 * Lo que comparten las vistas de archivos (lista, lista compacta, cuadrícula,
 * galería), aparte para no repetirlo en cada una: las cuatro pintaban el mismo
 * mapa del portapapeles y el mismo manejo de la barra espaciadora, y las dos
 * lineales (lista y lista compacta) el mismo registro de desplazamiento.
 */

/**
 * El mapa `ruta → tipo de portapapeles` que cada tarjeta mira para saber si está
 * copiada o cortada.
 *
 * Vacío mientras la barra está suprimida (una operación en curso), para que no
 * se pinte un estado que está por cambiar.
 */
export function useClipboardPaths(): { clipboardPathsMap: ComputedRef<Map<string, string>> } {
	const clipboardStore = useClipboardStore();
	const { clipboardItems, clipboardType, isToolbarSuppressed } = storeToRefs(clipboardStore);

	const clipboardPathsMap = computed(() => {
		if (isToolbarSuppressed.value) {
			return new Map<string, string>();
		}

		const map = new Map<string, string>();

		for (const item of clipboardItems.value) {
			map.set(item.path, clipboardType.value || '');
		}

		return map;
	});

	return { clipboardPathsMap };
}

/**
 * La barra espaciadora no desplaza la vista cuando el foco está en una entrada:
 * ahí la tecla es para seleccionar, no para bajar una página.
 */
export function preventSpaceScroll(event: KeyboardEvent): void {
	if (event.code === 'Space') {
		event.preventDefault();
	}
}

/** Lo mínimo del desplazador virtual que estas vistas usan: llevar la vista a un índice. */
interface Desplazable {
	scrollToItem: (indice: number) => void;
}

/**
 * El desplazamiento y el registro de una vista **lineal** (una sola columna):
 * la lista y la lista compacta.
 *
 * Con la vista virtualizada, una fila fuera de la ventana no existe en el DOM;
 * para llevar la vista a una entrada hay que pedirle al desplazador que la ponga
 * a la vista por su índice. Y se registra una sola sección de una columna, para
 * **reemplazar** las que hubiera dejado otra vista: si no, las flechas seguirían
 * moviéndose como si hubiera columnas.
 *
 * `entries` es un captador para que el registro de la sección siga los cambios
 * del arreglo; el del desplazamiento lee el arreglo recién al desplazar.
 */
export function useLinearEntryScroll(entries: () => DirEntry[]): {
	setDesplazador: (instancia: unknown) => void;
} {
	const ctx = useFileBrowserContext();
	const desplazador = ref<Desplazable | null>(null);

	function setDesplazador(instancia: unknown) {
		desplazador.value = (instancia as Desplazable | null) ?? null;
	}

	watchEffect(() => {
		ctx.registrarDesplazamiento((path: string) => {
			const indice = entries().findIndex((entrada) => entrada.path === path);

			if (indice === -1) return false;

			desplazador.value?.scrollToItem(indice);
			return true;
		});
	});

	watchEffect(() => {
		ctx.registrarSeccionesVisuales([{ entradas: entries(), columnas: 1 }]);
	});

	return { setDesplazador };
}
