// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

import type { Layout } from '@/types/navigator';

export const LAYOUTS_TYPES = {
	list: 'list',
	compactList: 'compact-list',
	grid: 'grid',
	gallery: 'gallery',
} as const;

/**
 * El modo por omisión, uno solo y acá, para que el store y la normalización no
 * puedan discrepar.
 */
export const DEFAULT_LAYOUT: Layout = 'grid';

/** Un modo de vista como lo ve la interfaz: su valor, su clave de texto y su ícono. */
export interface LayoutOption {
	value: Layout;
	/** La clave de `t()`; el texto vive en los `.yml`. */
	labelKey: string;
	/** El nombre del ícono del tema del sistema. */
	icon: string;
}

/**
 * Los modos de vista, en el orden en que se ofrecen.
 *
 * Fuente única: la barra arma con esto tanto el control segmentado como el menú
 * «más», y el contenido del navegador elige el componente por `value`. Sumar un
 * modo es agregar una fila acá (más su componente y su rama), no tocar cada
 * lista a mano.
 */
// Fase 2 — columnas estilo Miller: NO está acá a propósito. Un modo de columnas
// encadenadas necesita recorrer varios niveles a la vez (varios `read_dir`
// anidados), y la navegación de hoy es de una sola ruta
// (`use-file-browser-navigation`). Sumarlo es construir esa navegación por
// niveles, no una fila más en esta lista; queda para su propio issue.
export const LAYOUT_OPTIONS: readonly LayoutOption[] = [
	{ value: 'list', labelKey: 'listLayout', icon: 'view-list-text' },
	{ value: 'compactList', labelKey: 'compactListLayout', icon: 'view-compact' },
	{ value: 'grid', labelKey: 'gridLayout', icon: 'view-grid' },
	{ value: 'gallery', labelKey: 'galleryLayout', icon: 'view-list-icons' },
];

const LAYOUT_VALUES: readonly string[] = LAYOUT_OPTIONS.map((option) => option.value);

/** Si un valor cualquiera es uno de los modos conocidos. */
export function isLayout(value: unknown): value is Layout {
	return typeof value === 'string' && LAYOUT_VALUES.includes(value);
}

/**
 * Un modo válido, o el de reserva.
 *
 * Lo que se guardó en disco puede ser de una versión más nueva (un modo que esta
 * ya no conoce) o más vieja, o estar corrupto: sin esto, un valor así se pasaría
 * tal cual al mapa de componentes y la vista quedaría en blanco. Reemplaza al
 * `if (storedLayout)` de antes, que sólo miraba que no fuera vacío.
 */
export function normalizeLayout(value: unknown, fallback: Layout = DEFAULT_LAYOUT): Layout {
	return isLayout(value) ? value : fallback;
}
