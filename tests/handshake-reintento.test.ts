/**
 * Reintento del handshake de readiness (#219): `window_ready_for_paths` que
 * rechaza una vez no puede dejar a la ventana sin recibir aperturas externas.
 */

import { describe, expect, test } from 'bun:test';
import { conReintento } from '@/utils/handshake';

describe('conReintento', () => {
	test('una acción que falla dos veces y después resuelve devuelve su valor', async () => {
		let llamadas = 0;
		const valor = await conReintento(
			async () => {
				llamadas++;
				if (llamadas <= 2) throw new Error('todavía no');
				return ['/ext'];
			},
			{ esperaMs: 0 }
		);

		expect(valor).toEqual(['/ext']);
		expect(llamadas).toBe(3);
	});

	test('una acción que resuelve de entrada se llama una sola vez', async () => {
		let llamadas = 0;
		const valor = await conReintento(
			async () => {
				llamadas++;
				return 'ok';
			},
			{ esperaMs: 0 }
		);

		expect(valor).toBe('ok');
		expect(llamadas).toBe(1);
	});

	test('si se agotan los intentos propaga el último error', async () => {
		let llamadas = 0;
		const resultado = conReintento(
			async () => {
				llamadas++;
				throw new Error(`falla ${llamadas}`);
			},
			{ intentos: 3, esperaMs: 0 }
		);

		await expect(resultado).rejects.toThrow('falla 3');
		expect(llamadas).toBe(3);
	});

	test('por omisión se intenta cuatro veces', async () => {
		let llamadas = 0;
		const resultado = conReintento(
			async () => {
				llamadas++;
				throw new Error('nunca');
			},
			{ esperaMs: 0 }
		);

		await expect(resultado).rejects.toThrow('nunca');
		expect(llamadas).toBe(4);
	});
});
