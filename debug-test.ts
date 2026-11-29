import { createPinia, setActivePinia } from 'pinia';
import { mount } from '@vue/test-utils';
import { nextTick } from 'vue';
import ContentInformationPreviewComponent from '@/components/content/ContentInformationPreviewComponent.vue';
import { olvidarTodo, responder } from './tests/dobles';

function entry(partial: any = {}): any {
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
	const pinia = createPinia();
	setActivePinia(pinia);
	
	const imgEntry = { name: 'foto.jpg', path: '/home/pato/foto.jpg', ext: 'jpg', mime: 'image/jpeg', is_dir: false, is_file: true, size: 1024 };
	
	const { default: Component } = await import('@/components/content/ContentInformationPreviewComponent.vue');
	
	const vista = mount(ContentInformationPreviewComponent, {
		props: { selectedEntry: imgEntry },
	});
	await nextTick();
	
	console.log('HTML:', vista.html());
	console.log('isImageFile:', vista.vm.isImageFile);
	console.log('isPdfFile:', vista.vm.isPdfFile);
	console.log('isTextFile:', vista.vm.isTextFile);
	console.log('isImageFile:', vista.vm.isImageFile);
}

test().catch(console.error);
