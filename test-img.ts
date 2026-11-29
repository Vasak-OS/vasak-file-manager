import { createPinia, setActivePinia } from 'pinia';
import { mount } from '@vue/test-utils';
import { nextTick } from 'vue';
import ContentInformationPreviewComponent from '@/components/content/ContentInformationPreviewComponent.vue';
import type { DirEntry } from '@/types/dir-entry';
import { olvidarTodo, responder } from './tests/dobles';

function entry(partial: Partial<any> = {}): any {
	return {
		id: 'test',
		name: 'test.jpg',
		path: '/home/pato/test.jpg',
		is_dir: false,
		is_file: true,
		size: 1024,
		mime: 'image/jpeg',
		ext: 'jpg',
		modified_time: Date.now(),
		created_time: Date.now(),
		accessed_time: Date.now(),
		is_symlink: false,
		is_hidden: false,
	};
}

async function test() {
	setActivePinia(createPinia());
	const imgEntry = { name: 'foto.jpg', path: '/home/pato/foto.jpg', ext: 'jpg', mime: 'image/jpeg', is_dir: false, is_file: true, size: 1024 };
	const vista = mount(await import('@/components/content/ContentInformationPreviewComponent.vue').then(m => m.default), {
		props: { selectedEntry: imgEntry },
	});
	await nextTick();
	
	console.log('HTML:', vista.html());
	console.log('isImageFile computed:', vista.vm.isImageFile);
}

test().catch(console.error);
