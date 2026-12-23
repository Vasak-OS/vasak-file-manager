// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2021 - present Aleksey Hoffman. All rights reserved.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

import { computed, type Ref } from 'vue';
import { FILE_EXTENSIONS } from '@/constants/file-extensions';
import type { DirEntry } from '@/types/dir-entry';
import type {
	ContextMenuAction,
	ContextMenuItemConfig,
	EntryType,
	SelectionType,
} from '@/types/file-browser';

/** Visible para cualquier selección: uno o varios, archivos o carpetas. */
const CUALQUIER_SELECCION = {
	selectionTypes: ['single', 'multiple'] as SelectionType[],
	entryTypes: ['file', 'directory'] as EntryType[],
};

const CONTEXT_MENU_ITEMS: ContextMenuItemConfig[] = [
	{
		action: 'rename',
		selectionTypes: ['single'],
		entryTypes: ['file', 'directory'],
	},
	{
		action: 'batch-rename',
		selectionTypes: ['multiple'],
		entryTypes: ['file', 'directory'],
	},
	{
		action: 'copy',
		selectionTypes: ['single', 'multiple'],
		entryTypes: ['file', 'directory'],
	},
	{
		action: 'cut',
		selectionTypes: ['single', 'multiple'],
		entryTypes: ['file', 'directory'],
	},
	{
		action: 'paste',
		selectionTypes: ['single', 'multiple'],
		entryTypes: ['file', 'directory'],
	},
	{
		action: 'delete',
		selectionTypes: ['single', 'multiple'],
		entryTypes: ['file', 'directory'],
	},
	{
		action: 'open-with',
		selectionTypes: ['single', 'multiple'],
		entryTypes: ['file', 'directory'],
	},
	{
		action: 'quick-view',
		selectionTypes: ['single'],
		entryTypes: ['file'],
	},
	{
		action: 'share',
		selectionTypes: ['single', 'multiple'],
		entryTypes: ['file', 'directory'],
	},
	{
		action: 'open-in-new-tab',
		selectionTypes: ['single', 'multiple'],
		entryTypes: ['directory'],
	},
	{
		action: 'open-in-new-window',
		selectionTypes: ['single'],
		entryTypes: ['directory'],
	},
	{
		action: 'analyze-folder',
		selectionTypes: ['single'],
		entryTypes: ['directory'],
	},
	{
		action: 'toggle-favorite',
		selectionTypes: ['single', 'multiple'],
		entryTypes: ['file', 'directory'],
	},
	{
		action: 'edit-tags',
		selectionTypes: ['single', 'multiple'],
		entryTypes: ['file', 'directory'],
	},
	{ action: 'copy-path', ...CUALQUIER_SELECCION },
	{ action: 'properties', ...CUALQUIER_SELECCION },
	{
		action: 'extract-here',
		selectionTypes: ['single'],
		entryTypes: ['file'],
		extensions: FILE_EXTENSIONS.ARCHIVE as unknown as string[],
	},
	{
		action: 'list-archive',
		selectionTypes: ['single'],
		entryTypes: ['file'],
		extensions: FILE_EXTENSIONS.ARCHIVE as unknown as string[],
	},
	{
		action: 'compress',
		selectionTypes: ['single', 'multiple'],
		entryTypes: ['file', 'directory'],
	},
];

export function useContextMenuItems(selectedEntries: Ref<DirEntry[]>) {
	const selectionStats = computed(() => {
		const entries = selectedEntries.value;
		const selectionType: SelectionType = entries.length === 1 ? 'single' : 'multiple';
		const entryTypes = new Set<EntryType>();

		for (const entry of entries) {
			entryTypes.add(entry.is_dir ? 'directory' : 'file');
		}

		return {
			selectionType,
			entryTypes: Array.from(entryTypes),
			hasDirectories: entryTypes.has('directory'),
			hasFiles: entryTypes.has('file'),
			isMixed: entryTypes.size > 1,
		};
	});

	function isActionVisible(action: ContextMenuAction): boolean {
		const entries = selectedEntries.value;
		if (entries.length === 0) return false;

		const config = CONTEXT_MENU_ITEMS.find((item) => item.action === action);
		if (!config) return false;

		const stats = selectionStats.value;

		const matchesSelectionType = config.selectionTypes.includes(stats.selectionType);
		if (!matchesSelectionType) return false;

		const allEntriesMatchAllowedTypes = stats.entryTypes.every((entryType) =>
			config.entryTypes.includes(entryType)
		);
		if (!allEntriesMatchAllowedTypes) return false;

		if (config.extensions && entries.length === 1) {
			const ext = entries[0].ext?.toLowerCase();
			return !!ext && config.extensions.includes(ext);
		}

		return true;
	}

	return {
		selectionStats,
		isActionVisible,
	};
}
