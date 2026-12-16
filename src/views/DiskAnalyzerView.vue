<!-- SPDX-License-Identifier: GPL-3.0-or-later
License: GNU GPLv3 or later. See the license file in the project root for more information.
Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.
-->

<script setup lang="ts">
import { useI18n } from '@vasakgroup/tauri-plugin-i18n';
import {
	ActionButton,
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
	EmptyState,
	ProgressBar,
	ThemeIcon,
} from '@vasakgroup/vue-libvasak';
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { toast } from '@/components/ui/toast/toaster';
import { useDiskAnalyzerStore } from '@/stores/runtime/disk-analyzer';
import { formatBytes } from '@/utils/byte-parser';
import type { DiskUsageNode } from '@/utils/disk-usage-tree';
import { basename } from '@/utils/path';
import { type Rect, squarify, type TreemapTile } from '@/utils/treemap-layout';

const emit = defineEmits<{ close: [] }>();

const { t } = useI18n();
const store = useDiskAnalyzerStore();

/** Separación entre bloques, en píxeles. */
const GAP = 2;

/**
 * Bloque más chico que se dibuja. Por debajo de esto el bloque no se ve ni se
 * puede tocar, y una carpeta con decenas de miles de entradas (un `node_modules`)
 * armaría miles de `div` invisibles. El acomodado igual los ubica —el área sigue
 * siendo fiel—; sólo no se renderizan.
 */
const MIN_TILE_PX = 3;

const canvas = ref<HTMLElement | null>(null);
const dims = ref<{ width: number; height: number }>({ width: 0, height: 0 });

let observer: ResizeObserver | null = null;

watch(canvas, (element) => {
	observer?.disconnect();
	if (!element) return;
	observer = new ResizeObserver((entries) => {
		const box = entries[0]?.contentRect;
		if (box) dims.value = { width: box.width, height: box.height };
	});
	observer.observe(element);
});

onBeforeUnmount(() => observer?.disconnect());

const tiles = computed<TreemapTile<DiskUsageNode>[]>(() => {
	if (dims.value.width <= 1 || dims.value.height <= 1) return [];
	const frame: Rect = { x: 0, y: 0, width: dims.value.width, height: dims.value.height };
	return squarify(store.nodes, frame);
});

/** Sólo los bloques lo bastante grandes como para verse y tocarse. */
const visibleTiles = computed(() =>
	tiles.value.filter(
		(tile) => tile.rect.width - GAP * 2 >= MIN_TILE_PX && tile.rect.height - GAP * 2 >= MIN_TILE_PX
	)
);

/**
 * Hay nodos pero todos ocupan 0 bytes y el cálculo sí terminó: la carpeta tiene
 * cosas que ocupan 0 (no es lo mismo que una carpeta vacía). Si el total quedó
 * incompleto, el 0 no es un «todo ocupa 0»: es un tamaño que no se pudo calcular.
 */
const allEmpty = computed(
	() => store.nodes.length > 0 && store.currentTotal === 0 && !store.currentTotalIncomplete
);

/** Nodos con total 0 pero incompleto: no se pudo calcular, no es que ocupe 0. */
const incompleteEmpty = computed(
	() => store.nodes.length > 0 && store.currentTotal === 0 && store.currentTotalIncomplete
);

/**
 * El tamaño con un «≥» adelante cuando quedó incompleto: el cálculo recursivo no
 * terminó, así que el número es una cota inferior, no el tamaño exacto.
 */
function sizeLabel(size: number, incomplete?: boolean) {
	return incomplete ? `≥ ${formatBytes(size)}` : formatBytes(size);
}

/**
 * El nombre accesible de un bloque de carpeta: nombre y tamaño. Va siempre,
 * aunque el bloque sea tan chico que no entre ni la etiqueta ni el botón, para
 * que un lector de pantalla pueda identificar la carpeta antes de entrar.
 */
function tileAriaLabel(node: DiskUsageNode) {
	return `${node.name}, ${sizeLabel(node.size, node.incomplete)}`;
}

function tileStyle(rect: Rect) {
	const width = Math.max(0, rect.width - GAP * 2);
	const height = Math.max(0, rect.height - GAP * 2);
	return {
		left: `${rect.x + GAP}px`,
		top: `${rect.y + GAP}px`,
		width: `${width}px`,
		height: `${height}px`,
	};
}

/**
 * El color del bloque sale del esquema del sistema: el acento para las carpetas,
 * una superficie de capa para los archivos. Los vecinos se distinguen por el
 * borde, no por tonos inventados, así el contraste del texto no depende del
 * esquema que haya elegido la persona.
 */
function tileShade(node: DiskUsageNode): string {
	return node.isDir ? 'bg-primary' : 'bg-ui-float';
}

/** Hay lugar para el nombre y el tamaño dentro del bloque. */
function fitsLabel(rect: Rect): boolean {
	return rect.width - GAP * 2 > 56 && rect.height - GAP * 2 > 30;
}

/** Hay lugar para el botón de borrar en la esquina. */
function fitsDelete(rect: Rect): boolean {
	return rect.width - GAP * 2 > 44 && rect.height - GAP * 2 > 26;
}

function onTileClick(node: DiskUsageNode) {
	if (node.isDir) {
		void store.enter(node.path);
	}
}

const pendingDelete = ref<DiskUsageNode | null>(null);
const isDeleting = ref(false);

function askDelete(node: DiskUsageNode) {
	pendingDelete.value = node;
}

async function confirmDelete() {
	const node = pendingDelete.value;
	if (!node) return;

	isDeleting.value = true;
	try {
		const deleted = await store.deleteToTrash(node.path);

		if (deleted) {
			toast.success({ title: 'notifications.trashed' });
			// Sólo se limpia si el diálogo sigue siendo el de este borrado: si el
			// usuario canceló y abrió otra confirmación mientras tanto, no hay que
			// hacerle desaparecer la nueva.
			if (pendingDelete.value === node) pendingDelete.value = null;
		} else {
			toast.error({ title: 'notifications.errorTrashItems' });
		}
	} catch {
		toast.error({ title: 'notifications.errorTrashItems' });
	} finally {
		isDeleting.value = false;
	}
}
</script>

<template>
  <div class="flex h-full flex-col rounded-corner-l border border-ui-line">
    <!-- Encabezado: migas de pan, total y acciones. -->
    <div class="flex min-w-0 items-center gap-2 p-2">
      <ThemeIcon name="drive-harddisk" type="symbol" :size="20" />
      <nav class="flex min-w-0 flex-1 items-center gap-1 overflow-hidden">
        <template v-for="(path, index) in store.stack" :key="path">
          <ThemeIcon v-if="index > 0" name="go-next" type="symbol" :size="12" class="shrink-0 opacity-60" />
          <button v-if="index < store.stack.length - 1" type="button"
            class="shrink-0 truncate rounded-corner-s px-1.5 py-0.5 text-body-s text-tx-muted transition-colors duration-150 ease-ui-out hover:bg-ui-hover hover:text-tx-main"
            @click="store.goTo(index)">
            {{ index === 0 ? (basename(path) || path) : basename(path) }}
          </button>
          <span v-else class="min-w-0 truncate text-body-m font-medium text-tx-main">
            {{ index === 0 ? (basename(path) || path) : basename(path) }}
          </span>
        </template>
      </nav>
      <span class="shrink-0 text-body-s text-tx-muted"
        :title="store.currentTotalIncomplete ? t('diskAnalyzer.incompleteHint') : undefined">{{
          sizeLabel(store.currentTotal, store.currentTotalIncomplete)
        }}</span>
      <ActionButton :label="''" :icon-alt="t('diskAnalyzer.up')" :title="t('diskAnalyzer.up')"
        icon="go-up" variant="ghost" :disabled="!store.canGoUp" @click="store.goUp()" />
      <ActionButton :label="''" :icon-alt="t('diskAnalyzer.close')" :title="t('diskAnalyzer.close')"
        icon="window-close" variant="ghost" @click="emit('close')" />
    </div>

    <!-- Lienzo del treemap. El lienzo está siempre montado, así el
         ResizeObserver mide el área completa; los estados van encima. -->
    <div class="relative min-h-0 flex-1 overflow-hidden p-2">
      <div ref="canvas" class="relative h-full w-full">
        <div v-for="tile in visibleTiles" :key="tile.item.path"
          class="group absolute overflow-hidden rounded-corner-s border border-ui-line transition-colors duration-150 ease-ui-out focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ui-focus"
          :class="[tileShade(tile.item), { 'cursor-pointer': tile.item.isDir }]"
          :style="tileStyle(tile.rect)"
          :role="tile.item.isDir ? 'button' : undefined"
          :tabindex="tile.item.isDir ? 0 : undefined"
          :aria-label="tile.item.isDir ? tileAriaLabel(tile.item) : undefined"
          @click="onTileClick(tile.item)"
          @keydown.enter.self="onTileClick(tile.item)"
          @keydown.space.self.prevent="onTileClick(tile.item)">
          <div v-if="fitsLabel(tile.rect)"
            class="flex h-full flex-col justify-between gap-0.5 p-1.5"
            :class="tile.item.isDir ? 'text-tx-on-primary' : 'text-tx-main'">
            <div class="flex min-w-0 items-center gap-1">
              <ThemeIcon :name="tile.item.isDir ? 'folder' : 'text-x-generic'" type="symbol" :size="14"
                class="shrink-0 opacity-80" />
              <span class="min-w-0 truncate text-body-s font-medium">{{ tile.item.name }}</span>
            </div>
            <span class="truncate text-body-xs opacity-80"
              :title="tile.item.incomplete ? t('diskAnalyzer.incompleteHint') : undefined">{{
                sizeLabel(tile.item.size, tile.item.incomplete)
              }}</span>
          </div>

          <!-- `stop-propagation` del propio ActionButton, no `@click.stop`: el
               componente emite `click` sin el evento, así que el modificador
               `.stop` reventaría sobre `undefined` y el botón no abriría nada.
               La prop corta la propagación nativa, que además evita que el clic
               entre a la carpeta del bloque. -->
          <ActionButton v-if="fitsDelete(tile.rect)"
            :label="''" :icon-alt="t('diskAnalyzer.delete')" :title="t('diskAnalyzer.delete')"
            icon="user-trash" variant="ghost" :stop-propagation="true"
            class="absolute right-0.5 top-0.5 opacity-0 transition-opacity duration-150 ease-ui-out group-hover:opacity-100 group-focus-within:opacity-100"
            @click="askDelete(tile.item)" />
        </div>
      </div>

      <div v-if="store.isLoading"
        class="absolute inset-0 flex flex-col items-center justify-center gap-3 text-tx-muted">
        <ProgressBar :value="null" :label="t('diskAnalyzer.analyzing')" class="w-48" />
        <span class="text-body-s">{{ t('diskAnalyzer.analyzing') }}</span>
      </div>

      <div v-else-if="store.error" class="absolute inset-0 flex items-center justify-center">
        <EmptyState icon="dialog-error" icon-type="symbol"
          :title="t('diskAnalyzer.errorTitle')" :note="store.error" />
      </div>

      <div v-else-if="store.nodes.length === 0" class="absolute inset-0 flex items-center justify-center">
        <EmptyState icon="folder" icon-type="symbol"
          :title="t('diskAnalyzer.emptyTitle')" :note="t('diskAnalyzer.emptyNote')" />
      </div>

      <div v-else-if="allEmpty" class="absolute inset-0 flex items-center justify-center">
        <EmptyState icon="folder" icon-type="symbol"
          :title="t('diskAnalyzer.zeroTitle')" :note="t('diskAnalyzer.zeroNote')" />
      </div>

      <div v-else-if="incompleteEmpty" class="absolute inset-0 flex items-center justify-center">
        <EmptyState icon="dialog-warning" icon-type="symbol"
          :title="t('diskAnalyzer.incompleteTitle')" :note="t('diskAnalyzer.incompleteNote')" />
      </div>
    </div>

    <!-- Mandar a la papelera pide confirmación: es un borrado destructivo. -->
    <Dialog :open="pendingDelete !== null" @update:open="(value: boolean) => { if (!value) pendingDelete = null; }">
      <DialogContent size="sm">
        <DialogHeader>
          <DialogTitle>{{ t('diskAnalyzer.deleteConfirmTitle') }}</DialogTitle>
          <DialogDescription>
            {{ t('diskAnalyzer.deleteConfirmQuestion') }}
          </DialogDescription>
        </DialogHeader>
        <p v-if="pendingDelete" class="m-0 truncate text-body-s font-medium text-tx-main">
          {{ pendingDelete.name }}
        </p>
        <DialogFooter>
          <ActionButton :label="t('diskAnalyzer.cancel')" variant="ghost" @click="pendingDelete = null" />
          <ActionButton :label="t('diskAnalyzer.delete')" :loading="isDeleting" @click="confirmDelete" />
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </div>
</template>
