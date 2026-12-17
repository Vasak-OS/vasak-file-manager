<!-- SPDX-License-Identifier: GPL-3.0-or-later
License: GNU GPLv3 or later. See the license file in the project root for more information.
Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.
-->

<script setup lang="ts">
import { useI18n } from '@vasakgroup/tauri-plugin-i18n';
import {
	ActionButton,
	Checkbox,
	EmptyState,
	Popover,
	PopoverContent,
	PopoverTrigger,
	RevealTransition,
	Skeleton,
	ThemeIcon,
	Tooltip,
	TooltipContent,
	TooltipTrigger,
} from '@vasakgroup/vue-libvasak';
import { type Component, computed, ref } from 'vue';
import FileBrowserError from '@/components/filebrowser/FileBrowserErrorComponent.vue';
import FileBrowserLoading from '@/components/filebrowser/FileBrowserLoadingComponent.vue';
import {
	columnsForWidth,
	type ListColumnVisibility,
} from '@/composables/file-browser/list-columns';
import { useFileBrowserContext } from '@/composables/file-browser/use-file-browser-context';
import { useElementWidth } from '@/composables/use-element-width';
import { DEFAULT_LAYOUT } from '@/constants/navigator';
import type { Layout } from '@/types/navigator';
import type { ListSortColumn } from '@/types/short';
import FileBrowserCompactListView from '@/views/filebrowser/FileBrowserCompactListView.vue';
import FileBrowserGalleryView from '@/views/filebrowser/FileBrowserGalleryView.vue';
import FileBrowserGridView from '@/views/filebrowser/FileBrowserGridView.vue';
import FileBrowserListView from '@/views/filebrowser/FileBrowserListView.vue';

const props = defineProps<{
	layout?: Layout;
}>();
const { t } = useI18n();

const ctx = useFileBrowserContext();
const legendSizeText = '1.5 GB';
const isColumnsPopoverOpen = ref(false);

// Lo que la persona eligió en el menú de columnas. El ancho del panel puede
// esconder más (abajo), pero no mostrar lo que acá está apagado.
const columnVisibility = ref({
	items: true,
	size: true,
	modified: true,
});

// La raíz del contenido, que es el panel: su ancho decide qué columnas entran.
// En vista dividida cada panel tiene el suyo.
const rootRef = ref<HTMLElement | null>(null);
const containerWidth = useElementWidth(rootRef);
const fittingColumns = computed(() => columnsForWidth(containerWidth.value));

// La visibilidad efectiva: lo que la persona dejó encendido y además entra en
// el ancho. Es la que mandan el encabezado, la plantilla del grid y las filas.
const effectiveColumns = computed<ListColumnVisibility>(() => ({
	items: columnVisibility.value.items && fittingColumns.value.items,
	size: columnVisibility.value.size && fittingColumns.value.size,
	modified: columnVisibility.value.modified && fittingColumns.value.modified,
}));
const showItemsColumn = computed(() => effectiveColumns.value.items);

/**
 * Las columnas de la lista. Las secundarias van de cero a su ancho, y no de un
 * mínimo fijo: en un panel angosto (una ventana de 240 píxeles, o cada mitad de
 * la vista dividida) la suma de los mínimos no entraba y la fecha y el tamaño
 * quedaban cortados por el borde. Ahora se achican y su texto termina en «…»;
 * con lugar, cada una llega a su ancho de siempre.
 */
const listColumnsTemplate = computed(() => {
	const columns = ['minmax(80px, 1fr)'];

	if (showItemsColumn.value) {
		columns.push('minmax(0, 90px)');
	}

	if (effectiveColumns.value.size) {
		columns.push('minmax(0, 100px)');
	}

	if (effectiveColumns.value.modified) {
		columns.push('minmax(0, 160px)');
	}

	return columns.join(' ');
});

function toggleColumnVisibility(column: 'items' | 'size' | 'modified', checked: boolean) {
	columnVisibility.value[column] = checked;
}

function handleColumnHeaderClick(column: ListSortColumn) {
	if (ctx.listSortColumn.value === column) {
		ctx.listSortDirection.value = ctx.listSortDirection.value === 'asc' ? 'desc' : 'asc';
	} else {
		ctx.listSortColumn.value = column;
		ctx.listSortDirection.value = 'asc';
	}
}

// Ctrl+rueda sobre el área de archivos cambia el zoom; sin Ctrl se deja pasar
// para que la rueda siga desplazando. `ctrlKey || metaKey` para el Cmd de Mac,
// igual que `matchesShortcut`.
function handleFileAreaWheel(event: WheelEvent) {
	if (!event.ctrlKey && !event.metaKey) return;

	event.preventDefault();

	if (event.deltaY < 0) {
		ctx.zoomIn();
	} else if (event.deltaY > 0) {
		ctx.zoomOut();
	}
}

/**
 * Qué componente dibuja cada modo.
 *
 * Mapa en vez de la cadena de `v-if`: sumar un modo es agregar su componente a
 * las opciones (`LAYOUT_OPTIONS`) y una entrada acá, no otra rama en la
 * plantilla. El modo sale del store (ver `user-layout`), ya normalizado a uno
 * conocido, así que siempre hay un componente.
 */
const layoutViews: Record<Layout, Component> = {
	list: FileBrowserListView,
	compactList: FileBrowserCompactListView,
	grid: FileBrowserGridView,
	gallery: FileBrowserGalleryView,
};

const currentLayout = computed<Layout>(() => props.layout ?? DEFAULT_LAYOUT);
const currentView = computed<Component>(() => layoutViews[currentLayout.value]);

// Sólo la lista completa usa las columnas; al resto no se les pasa esa prop para
// que no se cuele como atributo suelto en la raíz de la vista.
const currentViewProps = computed(() => {
	const base = { entries: ctx.entries.value, iconScale: ctx.iconScale.value };

	if (currentLayout.value === 'list') {
		return { ...base, columnVisibility: effectiveColumns.value };
	}

	return base;
});

// Sólo la lista completa lleva el encabezado de columnas ordenables.
const showListHeader = computed(() => currentLayout.value === 'list');
</script>

<template>
  <div ref="rootRef" class="relative flex min-h-0 flex-1 flex-col overflow-hidden [--file-browser-list-row-padding-y:10px] [--file-browser-list-row-padding-x:16px] [--file-browser-list-header-padding-x:16px] [--file-browser-list-header-padding-y:10px] [--file-browser-list-cell-padding-right:16px] [--file-browser-list-right-gutter:24px]" :style="{ '--file-browser-list-columns': listColumnsTemplate }">
    <div v-if="showListHeader" class="relative pr-[var(--file-browser-list-right-gutter)] border-b border-ui-line">
      <div class="grid py-[var(--file-browser-list-header-padding-y)] px-[var(--file-browser-list-header-padding-x)] text-tx-muted text-label-xs font-medium [grid-template-columns:var(--file-browser-list-columns)] uppercase">
        <button type="button"
          class="flex min-w-0 items-center overflow-hidden whitespace-nowrap pr-[var(--file-browser-list-cell-padding-right)] gap-2 border-none bg-transparent text-inherit cursor-pointer uppercase hover:text-tx-main"
          @click="handleColumnHeaderClick('name')">
          {{ t('fileBrowser.name') }}
          <ThemeIcon
            v-if="ctx.listSortColumn.value === 'name' && ctx.listSortDirection.value === 'asc'"
            name="arrow-up"
            type="symbol"
            :size="16"
            :alt="t('fileBrowser.sortAscending')" />
          <ThemeIcon
            v-else-if="ctx.listSortColumn.value === 'name' && ctx.listSortDirection.value === 'desc'"
            name="arrow-down"
            type="symbol"
            :size="16"
            :alt="t('fileBrowser.sortDescending')" />
        </button>
        <button v-if="showItemsColumn" type="button"
          class="flex min-w-0 items-center overflow-hidden whitespace-nowrap pr-[var(--file-browser-list-cell-padding-right)] gap-2 border-none bg-transparent text-inherit cursor-pointer uppercase hover:text-tx-main"
          @click="handleColumnHeaderClick('items')">
          {{ t('fileBrowser.items') }}
          <ThemeIcon
            v-if="ctx.listSortColumn.value === 'items' && ctx.listSortDirection.value === 'asc'"
            name="arrow-up"
            type="symbol"
            :size="16"
            :alt="t('fileBrowser.sortAscending')" />
          <ThemeIcon
            v-else-if="ctx.listSortColumn.value === 'items' && ctx.listSortDirection.value === 'desc'"
            name="arrow-down"
            type="symbol"
            :size="16"
            :alt="t('fileBrowser.sortDescending')" />
        </button>
        <Tooltip v-if="effectiveColumns.size" :delay-duration="200">
          <TooltipTrigger>
            <button type="button"
              class="flex min-w-0 items-center overflow-hidden whitespace-nowrap pr-[var(--file-browser-list-cell-padding-right)] gap-2 border-none bg-transparent text-inherit cursor-pointer uppercase hover:text-tx-main"
              @click="handleColumnHeaderClick('size')">
              {{ t('fileBrowser.size') }}
              <ThemeIcon name="showinfo" type="symbol" :size="16" alt="" />
              <ThemeIcon
                v-if="ctx.listSortColumn.value === 'size' && ctx.listSortDirection.value === 'asc'"
                name="arrow-up"
                type="symbol"
                :size="16"
                :alt="t('fileBrowser.sortAscending')" />
              <ThemeIcon
                v-else-if="ctx.listSortColumn.value === 'size' && ctx.listSortDirection.value === 'desc'"
                name="arrow-down"
                type="symbol"
                :size="16"
                :alt="t('fileBrowser.sortDescending')" />
            </button>
          </TooltipTrigger>
          <TooltipContent side="bottom" :side-offset="8" class="max-w-[300px]">
            <div class="flex max-w-[300px] flex-col gap-2.5">
              <div class="text-tx-main text-xs font-semibold tracking-[0.02em] uppercase">
                {{ t('fileBrowser.sizeTooltip.title') }}
              </div>
              <div class="flex flex-col gap-1.5">
                <div class="flex items-center gap-2.5">
                  <span class="inline-flex w-[70px] shrink-0 items-center justify-center py-0.5 px-2 rounded-corner-xs bg-ui-selected-accent text-primary font-mono text-label-xs font-medium">{{ legendSizeText }}</span>
                  <span class="text-tx-muted text-xs leading-[1.4]">{{ t('fileBrowser.sizeTooltip.exact') }}</span>
                </div>
                <div class="flex items-center gap-2.5">
                  <span
                    class="inline-flex w-[70px] shrink-0 items-center justify-center py-0.5 px-2 rounded-corner-xs font-mono text-label-xs font-medium bg-transparent">
                    <Skeleton width="100%" :height="12" />
                  </span>
                  <span class="text-tx-muted text-xs leading-[1.4]">{{ t('fileBrowser.sizeTooltip.loading') }}</span>
                </div>
                <div class="flex items-center gap-2.5">
                  <span
                    class="inline-flex w-[70px] shrink-0 items-center justify-center py-0.5 px-2 rounded-corner-xs font-mono text-label-xs font-medium bg-ui-surface/30 text-tx-muted">—</span>
                  <span class="text-tx-muted text-xs leading-[1.4]">{{ t('fileBrowser.sizeTooltip.notCalculated') }}</span>
                </div>
              </div>
              <div class="pt-1.5 border-t border-ui-line-weak text-tx-muted text-label-xs italic leading-[1.4]">
                {{ t('fileBrowser.sizeTooltip.note') }}
              </div>
            </div>
          </TooltipContent>
        </Tooltip>
        <button v-if="effectiveColumns.modified" type="button"
          class="flex min-w-0 items-center overflow-hidden whitespace-nowrap pr-[var(--file-browser-list-cell-padding-right)] gap-2 border-none bg-transparent text-inherit cursor-pointer uppercase hover:text-tx-main"
          @click="handleColumnHeaderClick('modified')">
          {{ t('fileBrowser.modified') }}
          <ThemeIcon
            v-if="ctx.listSortColumn.value === 'modified' && ctx.listSortDirection.value === 'asc'"
            name="arrow-up"
            type="symbol"
            :size="16"
            :alt="t('fileBrowser.sortAscending')" />
          <ThemeIcon
            v-else-if="ctx.listSortColumn.value === 'modified' && ctx.listSortDirection.value === 'desc'"
            name="arrow-down"
            type="symbol"
            :size="16"
            :alt="t('fileBrowser.sortDescending')" />
        </button>
      </div>
      <Popover :open="isColumnsPopoverOpen" @update:open="isColumnsPopoverOpen = $event">
        <Tooltip>
          <TooltipTrigger class="absolute top-1/2 right-0 -translate-y-1/2">
            <PopoverTrigger as-child>
              <ActionButton label="" :icon-alt="t('fileBrowser.columns')" icon="view-file-columns" variant="ghost"
                size="sm" />
            </PopoverTrigger>
          </TooltipTrigger>
          <TooltipContent>
            {{ t('fileBrowser.columns') }}
          </TooltipContent>
        </Tooltip>
        <PopoverContent side="bottom" align="end" padding="sm" class="flex flex-col gap-2 capitalize"
          :label="t('fileBrowser.columns')">
          <Checkbox :model-value="columnVisibility.items" :label="t('fileBrowser.items')"
            @update:model-value="toggleColumnVisibility('items', $event)" />
          <Checkbox :model-value="columnVisibility.size" :label="t('fileBrowser.size')"
            @update:model-value="toggleColumnVisibility('size', $event)" />
          <Checkbox :model-value="columnVisibility.modified" :label="t('fileBrowser.modified')"
            @update:model-value="toggleColumnVisibility('modified', $event)" />
        </PopoverContent>
      </Popover>
    </div>

    <RevealTransition mode="out-in">
      <FileBrowserLoading v-if="ctx.isLoading.value" :column-visibility="effectiveColumns" />

      <FileBrowserError v-else-if="ctx.error.value" :error="ctx.error.value" @go-home="ctx.navigateToHome" />

      <EmptyState v-else-if="ctx.isDirectoryEmpty.value" class="flex flex-1 items-center justify-center p-4"
        icon="folder-open" :title="t('fileBrowser.directoryIsEmpty')"
        :note="t('fileBrowser.directoryIsEmptyDescription')" />

      <template v-else>
        <!-- El que desplaza: los desplazadores virtuales de las dos vistas van en
             modo página y lo buscan a él. Era el `ScrollArea` propio, que dibujaba
             una barra con `bg-ui-bg/80` (invisible sobre la ventana); la barra
             ahora es la de `scrollbar.css` y la estructura de dos cajas es la
             misma. -->
        <div :key="ctx.currentPath.value" class="relative min-h-0 w-full flex-1 overflow-hidden" @wheel="handleFileAreaWheel">
          <div class="h-full w-full overflow-x-hidden overflow-y-auto">
            <div :ref="ctx.setEntriesContainerRef" class="min-h-full">
              <component :is="currentView" v-bind="currentViewProps" />
            </div>
          </div>
        </div>
      </template>
    </RevealTransition>
  </div>
</template>
