<!-- SPDX-License-Identifier: GPL-3.0-or-later
License: GNU GPLv3 or later. See the license file in the project root for more information.
Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.
-->

<script setup lang="ts">
import { storeToRefs } from 'pinia';
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch, watchEffect } from 'vue';
import { RecycleScroller } from 'vue-virtual-scroller';
import 'vue-virtual-scroller/dist/vue-virtual-scroller.css';
// La miniatura de un video (y de PDF y fuentes) la resuelve una sola vez por
// tarjeta este componente, igual que en la cuadrícula: sólo la provee.
import VideoThumbnailComponent from '@/components/filebrowser/VideoThumbnailComponent.vue';
import EntryIconComponent from '@/components/icons/EntryIconComponent.vue';
import {
	columnasQueEntran,
	enFilas,
	type Fila,
	SEPARACION_PX,
} from '@/composables/file-browser/filas-de-cuadricula';
import { DEFAULT_ICON_SCALE } from '@/composables/file-browser/icon-scale';
import { useFileBrowserContext } from '@/composables/file-browser/use-file-browser-context';
import { useClipboardStore } from '@/stores/runtime/clipboard';
import type { DirEntry } from '@/types/dir-entry';
import { formatBytes } from '@/utils/byte-parser';
import { isFontFile, isImageFile, isPdfFile, isVideoFile, needsThumbnail } from '@/utils/files';
import { getImageSrc } from '@/utils/images';

interface Props {
	entries: DirEntry[];
	iconScale?: number;
}

const props = withDefaults(defineProps<Props>(), { iconScale: DEFAULT_ICON_SCALE });

// Los tamaños base se multiplican por el nivel de zoom. Se redondea para que el
// alto de fila que recibe el desplazador sea entero y no acumule fracciones.
function conEscala(base: number): number {
	return Math.round(base * props.iconScale);
}

const ctx = useFileBrowserContext();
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

function handleEntryKeydown(event: KeyboardEvent): void {
	if (event.code === 'Space') {
		event.preventDefault();
	}
}

// La galería es una sola cuadrícula uniforme de miniaturas grandes, sin agrupar
// por tipo: lo que distingue cada tarjeta es la miniatura, no la sección.
function esImagen(entry: DirEntry): boolean {
	return isImageFile(entry);
}

// Carpetas y archivos sin vista previa muestran su ícono; imágenes y videos, su
// miniatura (las imágenes grandes van por miniatura, igual que en la cuadrícula).
function tieneMiniatura(entry: DirEntry): boolean {
	return isImageFile(entry) || isVideoFile(entry) || isPdfFile(entry) || isFontFile(entry);
}

// El ancho mínimo y el alto de la tarjeta grande. La fila mide el alto más la
// separación; de ahí sale la cuenta de columnas, la misma que la cuadrícula.
const MINIMO = 200;
const ALTO_TARJETA = 190;

const contenedor = ref<HTMLElement | null>(null);
const ancho = ref(0);

function medirAncho() {
	ancho.value = contenedor.value?.clientWidth ?? 0;
}

const columnas = computed(() => columnasQueEntran(ancho.value, conEscala(MINIMO)));
const filas = computed<Fila[]>(() => enFilas(props.entries, columnas.value));

function altoTarjeta(): number {
	return conEscala(ALTO_TARJETA);
}

function altoDeFila(): number {
	return altoTarjeta() + SEPARACION_PX;
}

const estiloDeFila = computed(() => ({
	gridTemplateColumns: `repeat(${columnas.value}, minmax(0, 1fr))`,
}));

/** El desplazador, para llevar la vista a una fila sin dibujar. */
const desplazador = ref<{ scrollToItem: (indice: number) => void } | null>(null);

function setDesplazador(instancia: unknown) {
	desplazador.value = (instancia as { scrollToItem: (indice: number) => void } | null) ?? null;
}

let observador: ResizeObserver | null = null;

onMounted(() => {
	medirAncho();

	if (typeof ResizeObserver !== 'undefined') {
		observador = new ResizeObserver(() => medirAncho());
		if (contenedor.value) observador.observe(contenedor.value);
	}
});

// Cambiar de directorio cambia el contenedor que hay que medir.
watch(
	() => ctx.currentPath.value,
	async () => {
		await nextTick();
		medirAncho();
	}
);

onBeforeUnmount(() => {
	observador?.disconnect();
	observador = null;
});

// Una sola sección, de `columnas` columnas: así las flechas se mueven por la
// cuadrícula y no como si fuera una lista.
watchEffect(() => {
	ctx.registrarSeccionesVisuales([{ entradas: props.entries, columnas: columnas.value }]);
});

watchEffect(() => {
	ctx.registrarDesplazamiento((path: string) => {
		const indice = filas.value.findIndex((fila) =>
			fila.entradas.some((entrada) => entrada.path === path)
		);

		if (indice === -1) return false;

		desplazador.value?.scrollToItem(indice);
		return true;
	});
});
</script>

<template>
  <div :key="ctx.currentPath.value" class="p-2 pr-4">
    <div ref="contenedor">
      <RecycleScroller
        :ref="(el) => setDesplazador(el)"
        :items="filas"
        :item-size="altoDeFila()"
        key-field="clave"
        page-mode
        v-slot="{ item: fila }"
      >
      <div class="grid gap-3" :style="estiloDeFila">
        <button v-for="entry in fila.entradas" :key="entry.path"
          :style="{ height: altoTarjeta() + 'px' }"
          class="relative flex overflow-hidden flex-col border border-ui-line rounded-corner-m bg-ui-bg/80 cursor-default text-left focus-visible:outline-none group"
          :class="{ 'opacity-50': entry.is_hidden }" :data-entry-path="entry.path"
          :data-selected="ctx.isEntrySelected(entry) || undefined"
          :data-in-clipboard="clipboardPathsMap.has(entry.path) || undefined"
          :data-clipboard-type="clipboardPathsMap.get(entry.path) || undefined"
          :data-drop-target="entry.is_dir || undefined"
          @mousedown="ctx.onEntryMouseDown(entry, $event)" @mouseup="ctx.onEntryMouseUp(entry, $event)"
          @contextmenu="ctx.openEntryContextMenu(entry, $event)" @keydown="handleEntryKeydown">
          <div class="absolute z-3 inset-0 pointer-events-none">
            <div class="absolute inset-0 rounded-corner-m pointer-events-none opacity-0 group-data-[selected]:opacity-100 group-data-[selected]:bg-primary/30 group-data-[selected]:shadow-[inset_0_0_0_1px_color-mix(in_srgb,var(--color-primary)_50%,transparent)] group-data-[in-clipboard]:opacity-0" />
            <div class="absolute inset-0 rounded-corner-m pointer-events-none opacity-0 group-data-[in-clipboard]:group-data-[clipboard-type='copy']:opacity-100 group-data-[in-clipboard]:group-data-[clipboard-type='copy']:bg-status-success/15 group-data-[in-clipboard]:group-data-[clipboard-type='copy']:shadow-[inset_0_0_0_2px_color-mix(in_srgb,var(--color-status-success)_40%,transparent)] group-data-[in-clipboard]:group-data-[clipboard-type='move']:opacity-100 group-data-[in-clipboard]:group-data-[clipboard-type='move']:bg-status-warning/15 group-data-[in-clipboard]:group-data-[clipboard-type='move']:shadow-[inset_0_0_0_2px_color-mix(in_srgb,var(--color-status-warning)_40%,transparent)]" />
            <div class="absolute inset-0 rounded-corner-m pointer-events-none bg-tx-main/5 opacity-0 transition-opacity duration-150 ease-out group-hover:opacity-100 group-hover:duration-0 group-data-[drag-over]:bg-primary/15 group-data-[drag-over]:shadow-[inset_0_0_0_2px_color-mix(in_srgb,var(--color-primary)_60%,transparent)] group-data-[drag-over]:opacity-100 group-data-[drag-over]:duration-0" />
          </div>
          <div class="relative z-1 flex w-full h-full items-center justify-center">
            <img v-if="esImagen(entry) && !needsThumbnail(entry)" :src="getImageSrc(entry)" :alt="entry.name" class="w-full h-full object-cover pointer-events-none" loading="lazy">
            <VideoThumbnailComponent v-else-if="tieneMiniatura(entry)" :entry="entry" v-slot="{ thumbnail }">
              <img v-if="thumbnail" :src="thumbnail" :alt="entry.name" class="w-full h-full object-cover pointer-events-none" @error="ctx.onThumbnailError(entry)">
              <EntryIconComponent v-else :entry="entry" :size="conEscala(72)" class="text-tx-muted" />
            </VideoThumbnailComponent>
            <EntryIconComponent v-else :entry="entry" :size="conEscala(72)" :class="entry.is_dir ? 'text-primary' : 'text-tx-muted'" />
          </div>
          <div class="absolute z-2 inset-x-0 bottom-0 py-2 px-2.5 bg-linear-to-t from-ui-overlay to-transparent text-tx-main flex flex-col gap-0.5 group-data-[selected]:group-data-[in-clipboard]:group-data-[clipboard-type='move']:text-status-warning group-data-[in-clipboard]:group-data-[clipboard-type='copy']:text-status-success group-data-[in-clipboard]:group-data-[clipboard-type='move']:text-status-warning">
            <span class="overflow-hidden text-[13px] font-medium break-words text-ellipsis whitespace-nowrap">{{ entry.name }}</span>
            <div v-if="entry.is_file" class="flex items-center text-[11px] gap-1.5 opacity-80">
              <span>{{ entry.ext?.toUpperCase() || 'file' }}</span>
              <span class="inline-flex items-center">{{ formatBytes(entry.size) }}</span>
            </div>
          </div>
        </button>
      </div>
      </RecycleScroller>
    </div>
  </div>
</template>
