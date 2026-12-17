<!-- SPDX-License-Identifier: GPL-3.0-or-later
License: GNU GPLv3 or later. See the license file in the project root for more information.
Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.
-->

<script setup lang="ts">
import { useI18n } from '@vasakgroup/tauri-plugin-i18n';
import { ThemeIcon } from '@vasakgroup/vue-libvasak';
import { storeToRefs } from 'pinia';
import { computed, ref, watchEffect } from 'vue';
import { RecycleScroller } from 'vue-virtual-scroller';
import 'vue-virtual-scroller/dist/vue-virtual-scroller.css';
import EntryIconComponent from '@/components/icons/EntryIconComponent.vue';
import { DEFAULT_ICON_SCALE } from '@/composables/file-browser/icon-scale';
import { useFileBrowserContext } from '@/composables/file-browser/use-file-browser-context';
import { useClipboardStore } from '@/stores/runtime/clipboard';
import type { DirEntry } from '@/types/dir-entry';

const { t } = useI18n();

interface Props {
	entries: DirEntry[];
	iconScale?: number;
}

const props = withDefaults(defineProps<Props>(), { iconScale: DEFAULT_ICON_SCALE });

// La lista compacta es una sola línea por entrada: ícono y nombre, sin segunda
// línea ni columnas. Por eso el alto es fijo y alcanza `RecycleScroller` (más
// barato que el `DynamicScroller` de la lista completa, que remide cada fila).
const iconSize = computed(() => Math.round(16 * props.iconScale));
const altoDeFila = computed(() => Math.round(28 * props.iconScale));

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

/** El desplazador, para llevar la vista a una fila que todavía no está dibujada. */
const desplazador = ref<{ scrollToItem: (indice: number) => void } | null>(null);

function setDesplazador(instancia: unknown) {
	desplazador.value = (instancia as { scrollToItem: (indice: number) => void } | null) ?? null;
}

watchEffect(() => {
	ctx.registrarDesplazamiento((path: string) => {
		const indice = props.entries.findIndex((entrada) => entrada.path === path);

		if (indice === -1) return false;

		desplazador.value?.scrollToItem(indice);
		return true;
	});
});

// Una sola sección de una columna, como la lista: reemplaza las secciones que
// hubiera dejado otra vista para que las flechas se muevan de a una fila.
watchEffect(() => {
	ctx.registrarSeccionesVisuales([{ entradas: props.entries, columnas: 1 }]);
});

function handleEntryKeydown(event: KeyboardEvent): void {
	if (event.code === 'Space') {
		event.preventDefault();
	}
}
</script>

<template>
  <div class="flex flex-col" style="padding-right: var(--file-browser-list-right-gutter);">
    <RecycleScroller
      :key="ctx.currentPath.value"
      :ref="(el) => setDesplazador(el)"
      :items="props.entries"
      :item-size="altoDeFila"
      key-field="path"
      page-mode
      class="flex flex-col"
      v-slot="{ item: entry }"
    >
      <button :key="entry.path"
        :style="{ height: altoDeFila + 'px' }"
        class="relative flex w-full items-center overflow-hidden border-b border-ui-line/60 px-4 gap-2.5 text-left hover:bg-ui-bg/80 group focus-visible:outline-none data-[drag-over]:bg-primary/5"
        :class="{ 'opacity-50': entry.is_hidden }" :data-entry-path="entry.path"
        :data-selected="ctx.isEntrySelected(entry) || undefined"
        :data-in-clipboard="clipboardPathsMap.has(entry.path) || undefined"
        :data-clipboard-type="clipboardPathsMap.get(entry.path) || undefined"
        :data-drop-target="entry.is_dir || undefined"
        @mousedown="ctx.onEntryMouseDown(entry, $event)" @mouseup="ctx.onEntryMouseUp(entry, $event)"
        @contextmenu="ctx.openEntryContextMenu(entry, $event)" @keydown="handleEntryKeydown">
        <div class="absolute inset-0 z-0 pointer-events-none">
          <div class="absolute inset-0 pointer-events-none opacity-0 data-[selected]:opacity-100 data-[selected]:bg-primary/12 data-[in-clipboard]:opacity-0" :data-selected="ctx.isEntrySelected(entry) || undefined" />
          <div class="absolute inset-0 pointer-events-none opacity-0 data-[in-clipboard]:data-[clipboard-type='copy']:opacity-100 data-[in-clipboard]:data-[clipboard-type='copy']:bg-status-success/5 data-[in-clipboard]:data-[clipboard-type='move']:opacity-100 data-[in-clipboard]:data-[clipboard-type='move']:bg-status-warning/5" :data-in-clipboard="clipboardPathsMap.has(entry.path) || undefined" :data-clipboard-type="clipboardPathsMap.get(entry.path) || undefined" />
        </div>
        <ThemeIcon
          v-if="ctx.isEntrySelected(entry)"
          name="object-select-symbolic"
          type="symbol"
          :size="iconSize"
          :alt="t('fileBrowser.selected')"
          class="relative z-10 shrink-0" />
        <EntryIconComponent :entry="entry" :size="iconSize" class="relative z-10 shrink-0 text-tx-muted" :class="{ 'text-primary': entry.is_dir }" />
        <span class="relative z-10 overflow-hidden text-[13px] text-ellipsis whitespace-nowrap">{{ entry.name }}</span>
      </button>
    </RecycleScroller>
  </div>
</template>
