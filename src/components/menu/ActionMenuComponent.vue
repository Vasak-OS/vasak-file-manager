<!-- SPDX-License-Identifier: GPL-3.0-or-later
License: GNU GPLv3 or later. See the license file in the project root for more information.
Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.
-->

<script setup lang="ts">
import { useI18n } from '@vasakgroup/tauri-plugin-i18n';
import { Kbd, ThemeIcon, Tooltip, TooltipContent, TooltipTrigger } from '@vasakgroup/vue-libvasak';
import { computed, onMounted, onUnmounted, ref, toRef } from 'vue';
import TagSelector from '@/components/ui/TagSelector.vue';
import { useContextMenuItems } from '@/composables/file-browser/use-context-menu-items';
import { randomTagColor } from '@/data/tag-colors';
import { useClipboardStore } from '@/stores/runtime/clipboard';
import { useShortcutsStore } from '@/stores/runtime/shortcuts';
import { useUserStatsStore } from '@/stores/storage/user-stats';
import type { ContextMenuAction } from '@/types/contextMenu';
import type { DirEntry } from '@/types/dir-entry';

const props = defineProps<{
	selectedEntries: DirEntry[];
	menuItemComponent: object;
	menuSeparatorComponent: object;
}>();

const emit = defineEmits<{
	action: [action: ContextMenuAction];
}>();

const { t } = useI18n();

function emitAction(action: ContextMenuAction) {
	emit('action', action);
}

function handleCopyClick() {
	emitAction('copy');
}

function handleCutClick() {
	emitAction('cut');
}

const clipboardStore = useClipboardStore();
const userStatsStore = useUserStatsStore();
const shortcutsStore = useShortcutsStore();

const { isActionVisible } = useContextMenuItems(toRef(props, 'selectedEntries'));

const allSelectedAreFavorites = computed(() => {
	return props.selectedEntries.every((entry) => userStatsStore.isFavorite(entry.path));
});

const availableTags = computed(() => userStatsStore.tags);

const selectedItemTagIds = computed(() => {
	if (props.selectedEntries.length === 0) return [];

	if (props.selectedEntries.length === 1) {
		const taggedItem = userStatsStore.taggedItems.find(
			(item) => item.path === props.selectedEntries[0].path
		);

		return taggedItem?.tagIds ?? [];
	}

	const allTagIds = props.selectedEntries.map((entry) => {
		const taggedItem = userStatsStore.taggedItems.find((item) => item.path === entry.path);

		return new Set(taggedItem?.tagIds ?? []);
	});

	const firstSet = allTagIds[0] ?? new Set();

	return Array.from(firstSet).filter((tagId) => allTagIds.every((tagSet) => tagSet.has(tagId)));
});

async function handleToggleTag(tagId: string) {
	const isCurrentlySelected = selectedItemTagIds.value.includes(tagId);

	for (const entry of props.selectedEntries) {
		if (isCurrentlySelected) {
			await userStatsStore.removeTagFromItem(entry.path, tagId);
		} else {
			await userStatsStore.addTagToItem(entry.path, tagId, entry.is_file);
		}
	}
}

async function handleCreateTag(name: string) {
	const randomColor = randomTagColor();
	const newTag = await userStatsStore.createTag(name, randomColor);

	for (const entry of props.selectedEntries) {
		await userStatsStore.addTagToItem(entry.path, newTag.id, entry.is_file);
	}
}

async function handleDeleteTag(tagId: string) {
	await userStatsStore.deleteTag(tagId);
}

const selectedDirectory = computed(() => {
	return props.selectedEntries.find((entry) => entry.is_dir);
});

const canPasteToSelectedDirectory = computed(() => {
	if (!clipboardStore.hasItems || !selectedDirectory.value) {
		return false;
	}

	return clipboardStore.canPasteTo(selectedDirectory.value.path);
});

const isShiftHeld = ref(false);

function handleKeyDown(event: KeyboardEvent) {
	if (event.key === 'Shift') {
		isShiftHeld.value = true;
	}
}

function handleKeyUp(event: KeyboardEvent) {
	if (event.key === 'Shift') {
		isShiftHeld.value = false;
	}
}

onMounted(async () => {
	window.addEventListener('keydown', handleKeyDown);
	window.addEventListener('keyup', handleKeyUp);
});

onUnmounted(() => {
	window.removeEventListener('keydown', handleKeyDown);
	window.removeEventListener('keyup', handleKeyUp);
});

function handleDeleteClick() {
	emitAction(isShiftHeld.value ? 'delete-permanently' : 'delete');
}
</script>

<template>
  <div class="flex justify-center gap-1">
    <Tooltip :delay-duration="300" v-if="isActionVisible('rename')">
      <TooltipTrigger>
        <button type="button" class="inline-flex w-8 h-8 items-center justify-center border-none rounded-corner-m bg-transparent text-inherit cursor-pointer hover:bg-ui-surface/60 disabled:cursor-not-allowed disabled:opacity-60" @click="emitAction('rename')">
          <ThemeIcon name="edit-rename" type="symbol" :size="16" :alt="t('fileBrowser.actions.rename')" />
        </button>
      </TooltipTrigger>
      <TooltipContent>
        {{ t('fileBrowser.actions.rename') }}
        <Kbd class="shortcut">{{ shortcutsStore.getShortcutLabel('rename') }}</Kbd>
      </TooltipContent>
    </Tooltip>
    <Tooltip :delay-duration="300" v-if="isActionVisible('copy')">
      <TooltipTrigger>
        <button type="button" class="inline-flex w-8 h-8 items-center justify-center border-none rounded-corner-m bg-transparent text-inherit cursor-pointer hover:bg-ui-surface/60 disabled:cursor-not-allowed disabled:opacity-60" @click="handleCopyClick">
          <ThemeIcon name="edit-copy" type="symbol" :size="16" :alt="t('fileBrowser.actions.copy')" />
        </button>
      </TooltipTrigger>
      <TooltipContent class="flex flex-col gap-1">
        <div class="flex items-center justify-between gap-3">
          {{ t('fileBrowser.actions.copy') }}
          <Kbd class="shortcut">{{ shortcutsStore.getShortcutLabel('copy') }}</Kbd>
        </div>
      </TooltipContent>
    </Tooltip>
    <Tooltip :delay-duration="300" v-if="isActionVisible('cut')">
      <TooltipTrigger>
        <button type="button" class="inline-flex w-8 h-8 items-center justify-center border-none rounded-corner-m bg-transparent text-inherit cursor-pointer hover:bg-ui-surface/60 disabled:cursor-not-allowed disabled:opacity-60" @click="handleCutClick">
          <ThemeIcon name="edit-cut" type="symbol" :size="16" :alt="t('fileBrowser.actions.cut')" />
        </button>
      </TooltipTrigger>
      <TooltipContent class="flex flex-col gap-1">
        <div class="flex items-center justify-between gap-3">
          {{ t('fileBrowser.actions.cut') }}
          <Kbd class="shortcut">{{ shortcutsStore.getShortcutLabel('cut') }}</Kbd>
        </div>
      </TooltipContent>
    </Tooltip>
    <Tooltip :delay-duration="300" v-if="canPasteToSelectedDirectory">
      <TooltipTrigger>
        <button type="button" class="inline-flex w-8 h-8 items-center justify-center border-none rounded-corner-m bg-transparent text-inherit cursor-pointer hover:bg-ui-surface/60 disabled:cursor-not-allowed disabled:opacity-60" @click="emitAction('paste')">
          <ThemeIcon name="edit-paste" type="symbol" :size="16" :alt="t('shortcuts.transferPreparedForCopying')" />
        </button>
      </TooltipTrigger>
      <TooltipContent class="flex flex-col gap-1">
        <div class="flex items-center justify-between gap-3">
          {{ t('shortcuts.transferPreparedForCopying') }}
          <Kbd class="shortcut">{{ shortcutsStore.getShortcutLabel('paste') }}</Kbd>
        </div>
      </TooltipContent>
    </Tooltip>
    <Tooltip :delay-duration="300" v-if="isActionVisible('delete')">
      <TooltipTrigger>
        <button type="button" class="inline-flex w-8 h-8 items-center justify-center border-none rounded-corner-m bg-transparent text-inherit cursor-pointer hover:bg-ui-surface/60 hover:text-status-error disabled:cursor-not-allowed disabled:opacity-60"
          @click="handleDeleteClick">
          <ThemeIcon v-if="isShiftHeld" name="edit-delete-shred" type="symbol" :size="16" :alt="t('shortcuts.deleteSelectedItemsFromDrive')" />
          <ThemeIcon v-else name="user-trash" type="symbol" :size="16" :alt="t('shortcuts.moveSelectedItemsToTrash')" />
        </button>
      </TooltipTrigger>
      <TooltipContent class="flex flex-col gap-1">
        <div class="flex items-center justify-between gap-3">
          {{ t('shortcuts.moveSelectedItemsToTrash') }}
          <Kbd class="shortcut">{{ shortcutsStore.getShortcutLabel('delete') }}</Kbd>
        </div>
        <div class="flex items-center justify-between gap-3">
          {{ t('shortcuts.deleteSelectedItemsFromDrive') }}
          <Kbd class="shortcut">{{ shortcutsStore.getShortcutLabel('deletePermanently') }}</Kbd>
        </div>
      </TooltipContent>
    </Tooltip>
  </div>
  <component :is="menuSeparatorComponent" />
  <component :is="menuItemComponent" v-if="isActionVisible('open-with')"
    @select="emitAction('open-with')">
    <span>{{ t('fileBrowser.actions.openWith') }}</span>
  </component>
  <component :is="menuItemComponent" v-if="isActionVisible('open-in-new-tab')"
    class="flex items-center gap-2 [&_.shortcut]:ml-auto [&_.shortcut]:opacity-60" @select="emitAction('open-in-new-tab')">
    <ThemeIcon name="gtk-add" type="symbol" :size="16" />
    <span>{{ t('fileBrowser.actions.openInNewTab') }}</span>
    <Kbd class="shortcut">{{ shortcutsStore.getShortcutLabel('openNewTab') }}</Kbd>
  </component>
  <component :is="menuItemComponent" v-if="isActionVisible('open-in-new-window')"
    class="flex items-center gap-2 [&_.shortcut]:ml-auto [&_.shortcut]:opacity-60" @select="emitAction('open-in-new-window')">
    <ThemeIcon name="window-new" type="symbol" :size="16" />
    <span>{{ t('fileBrowser.actions.openInNewWindow') }}</span>
    <Kbd class="shortcut">{{ shortcutsStore.getShortcutLabel('openNewWindow') }}</Kbd>
  </component>
  <component :is="menuItemComponent" v-if="isActionVisible('share')" @select="emitAction('share')"
    class="flex items-center gap-2">
    <ThemeIcon name="emblem-shared" type="symbol" :size="16" />
    <span>{{ t('fileBrowser.actions.share') }}</span>
  </component>
  <component :is="menuItemComponent" v-if="isActionVisible('extract-here')"
    @select="emitAction('extract-here')" class="flex items-center gap-2">
    <ThemeIcon name="application-x-archive" :size="16" />
    <span>{{ t('fileBrowser.actions.extractHere') }}</span>
  </component>
  <component :is="menuItemComponent" v-if="isActionVisible('list-archive')"
    @select="emitAction('list-archive')" class="flex items-center gap-2">
    <ThemeIcon name="view-list-details" :size="16" />
    <span>{{ t('fileBrowser.actions.listArchive') }}</span>
  </component>
  <component :is="menuItemComponent" v-if="isActionVisible('compress')"
    @select="emitAction('compress')" class="flex items-center gap-2">
    <ThemeIcon name="application-x-archive" :size="16" />
    <span>{{ t('fileBrowser.actions.compress') }}</span>
  </component>
  <component :is="menuSeparatorComponent" />
  <component :is="menuItemComponent" v-if="isActionVisible('toggle-favorite')" @select="emitAction('toggle-favorite')"
    class="flex items-center gap-2">
    <ThemeIcon name="emblem-favorite" type="symbol" :size="16" />
    <span>{{ t(allSelectedAreFavorites ? 'fileBrowser.actions.removeFromFavorites' : 'fileBrowser.actions.addToFavorites') }}</span>
  </component>
  <div v-if="isActionVisible('edit-tags')" class="py-1.5">
    <TagSelector :tags="availableTags" :selected-tag-ids="selectedItemTagIds" :allow-create="true" :max-badges="1"
      :full-width="true" trigger-variant="default" @toggle-tag="handleToggleTag" @create-tag="handleCreateTag"
      @delete-tag="handleDeleteTag" />
  </div>
</template>
