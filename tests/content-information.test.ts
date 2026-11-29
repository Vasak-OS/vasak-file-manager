/**
 * Pruebas para ContentInformationPreviewComponent.vue
 *
 * Cubre la renderización y ramas principales del componente de vista previa
 * de contenido (imágenes, videos, audio, PDF, texto).
 */

import { beforeEach, describe, expect, test, vi } from 'bun:test';
import { createPinia, setActivePinia } from 'pinia';
import { mount } from '@vue/test-utils';
import { nextTick } from 'vue';
import ContentInformationPreviewComponent from '@/components/content/ContentInformationPreviewComponent.vue';
import type { DirEntry } from '@/types/dir-entry';
import { olvidarTodo, responder } from './dobles';

function entry(partial: Partial<DirEntry> = {}): DirEntry {
	return {
		id: 'test',
		name: 'test.txt',
		path: '/home/pato/test.txt',
		is_dir: false,
		is_file: true,
		size: 1024,
		mime: 'text/plain',
		ext: 'txt',
		modified_time: Date.now(),
		created_time: Date.now(),
		accessed_time: Date.now(),
		is_symlink: false,
		is_hidden: false,
		...partial,
	};
}

beforeEach(() => {
	olvidarTodo();
	responder('read_text_file', 'contenido del archivo');
	responder('read_pdf_preview', 'base64data');
});

describe('ContentInformationPreviewComponent', () => {
	test('sin selectedEntry muestra carpeta por defecto', async () => {
		const vista = mount(ContentInformationPreviewComponent, {
			props: { selectedEntry: null },
		});
		await nextTick();

		expect(vista.findComponent({ name: 'ThemeIcon' }).props('name')).toBe('folder');
	});

	test('archivo de imagen muestra img', async () => {
		const imgEntry = entry({ name: 'foto.jpg', path: '/home/pato/foto.jpg', ext: 'jpg', mime: 'image/jpeg' });
		const vista = mount(ContentInformationPreviewComponent, {
			props: { selectedEntry: imgEntry },
		});
		await nextTick();

		const img = vista.find('img');
		expect(img.exists()).toBe(true);
		expect(img.attributes('src')).toContain('file:///home/pato/foto.jpg');
	});

	test('archivo de video muestra video', async () => {
		const vidEntry = entry({ name: 'video.mp4', path: '/home/pato/video.mp4', ext: 'mp4', mime: 'video/mp4' });
		const vista = mount(ContentInformationPreviewComponent, {
			props: { selectedEntry: vidEntry },
		});
		await nextTick();

		const video = vista.find('video');
		expect(video.exists()).toBe(true);
	});

	test('archivo de audio muestra audio', async () => {
		const audEntry = entry({ name: 'audio.mp3', path: '/home/pato/audio.mp3', ext: 'mp3', mime: 'audio/mpeg' });
		const vista = mount(ContentInformationPreviewComponent, {
			props: { selectedEntry: audEntry },
		});
		await nextTick();

		const audio = vista.find('audio');
		expect(audio.exists()).toBe(true);
	});

	test('archivo PDF muestra imagen de vista previa', async () => {
	const pdfEntry = entry({ name: 'doc.pdf', path: '/home/pato/doc.pdf', ext: 'pdf', mime: 'application/pdf' });
	const vista = mount(ContentInformationPreviewComponent, {
		props: { selectedEntry: pdfEntry },
	});
	await nextTick();
	await nextTick();
	await new Promise(r => setTimeout(r, 50));
	await nextTick();

	const img = vista.find('img');
	expect(img.exists()).toBe(true);
	expect(img.attributes('src')).toContain('data:image/png;base64,base64data');
});

test('archivo de texto muestra pre con contenido', async () => {
	const txtEntry = entry({ name: 'texto.txt', path: '/home/pato/texto.txt', ext: 'txt', mime: 'text/plain' });
	const vista = mount(ContentInformationPreviewComponent, {
		props: { selectedEntry: txtEntry },
	});
	await nextTick();
	await new Promise(r => setTimeout(r, 50));
	await nextTick();

	const pre = vista.find('pre');
	expect(pre.exists()).toBe(true);
	expect(pre.text()).toBe('contenido del archivo');
});

	test('archivo desconocido muestra icono de entrada', async () => {
		const unkEntry = entry({ name: 'archivo.xyz', path: '/home/pato/archivo.xyz', ext: 'xyz', mime: 'application/octet-stream' });
		const vista = mount(ContentInformationPreviewComponent, {
			props: { selectedEntry: unkEntry },
		});
		await nextTick();

		expect(vista.findComponent({ name: 'EntryIconComponent' }).exists()).toBe(true);
	});

	test('cambio de selectedEntry actualiza vista', async () => {
		const txtEntry = entry({ name: 'a.txt', path: '/a.txt', ext: 'txt', mime: 'text/plain' });
		const imgEntry = entry({ name: 'b.jpg', path: '/b.jpg', ext: 'jpg', mime: 'image/jpeg' });

		const vista = mount(ContentInformationPreviewComponent, {
			props: { selectedEntry: txtEntry },
		});
		await nextTick();
		await nextTick();

		// Cambiar a imagen
		await vista.setProps({ selectedEntry: imgEntry });
		await nextTick();
		await nextTick();

		// Ahora debe mostrar imagen
		expect(vista.find('img').exists()).toBe(true);
	});
});

describe('ContentInformationHeadComponent', () => {
	test('sin selectedEntry muestra t.noData', async () => {
		const vista = mount(await import('@/components/content/ContentInformationHeadComponent.vue').then(m => m.default), {
			props: { selectedEntry: null },
			global: { plugins: [createPinia()] },
		});
		await nextTick();

		expect(vista.text()).toContain('noData');
	});

	test('con selectedEntry muestra nombre e icono', async () => {
		const ent = entry({ name: 'test.txt' });
		const vista = mount(await import('@/components/content/ContentInformationHeadComponent.vue').then(m => m.default), {
			props: { selectedEntry: ent },
			global: { plugins: [createPinia()] },
		});
		await nextTick();

		expect(vista.text()).toContain('test.txt');
		expect(vista.findComponent({ name: 'EntryIconComponent' }).exists()).toBe(true);
	});
});

describe('ContentInformationContentProperies', () => {
	test('sin selectedEntry muestra t.noData', async () => {
		const vista = mount(await import('@/components/content/ContentInformationContentProperies.vue').then(m => m.default), {
			props: { selectedEntry: null },
			global: { plugins: [createPinia()] },
		});
		await nextTick();

		expect(vista.text()).toContain('noData');
	});

	test('archivo muestra propiedades basicas', async () => {
		const ent = entry({ name: 'test.txt', path: '/home/test.txt', size: 1024, ext: 'txt', mime: 'text/plain', modified_time: Date.now() });
		const vista = mount(await import('@/components/content/ContentInformationContentProperies.vue').then(m => m.default), {
			props: { selectedEntry: ent },
			global: { plugins: [createPinia()] },
		});
		await nextTick();

		expect(vista.text()).toContain('test.txt');
		expect(vista.text()).toContain('text/plain');
		expect(vista.text()).toContain('1.0 KB');
	});

	test('directorio muestra boton getSize cuando no hay tamaño', async () => {
		const dirEntry = entry({ name: 'carpeta', path: '/home/carpeta', is_dir: true, is_file: false });
		const vista = mount(await import('@/components/content/ContentInformationContentProperies.vue').then(m => m.default), {
			props: { selectedEntry: dirEntry },
			global: { plugins: [createPinia()] },
		});
		await nextTick();

		const btn = vista.find('button');
		expect(btn.exists()).toBe(true);
		expect(btn.text()).toContain('getSize');
	});
});