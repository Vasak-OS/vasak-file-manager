// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.
// Copyright © 2026 - present Joaquin Decima / VasakOS / Vasak Group. All rights reserved.

export interface OpcionesReintento {
	/** Cuántas veces se intenta en total, contando el primero. */
	intentos?: number;
	/** Espera entre un fallo y el reintento siguiente, en milisegundos. */
	esperaMs?: number;
}

/**
 * Ejecuta `accion` y, si rechaza, la reintenta hasta `intentos` veces con una
 * espera entre fallos.
 *
 * Es para el handshake de readiness (`window_ready_for_paths`): si ese `invoke`
 * rechaza y no se reintenta, la ventana nunca queda marcada lista en el backend y
 * deja de recibir las aperturas externas (bus / instancia única) para siempre.
 * Devuelve el primer valor que resuelve; si se agotan los intentos, propaga el
 * último error para que quien llama lo registre y degrade de forma visible.
 */
export async function conReintento<T>(
	accion: () => Promise<T>,
	{ intentos = 4, esperaMs = 200 }: OpcionesReintento = {}
): Promise<T> {
	const total = Math.max(1, intentos);
	let ultimoError: unknown;
	for (let intento = 0; intento < total; intento++) {
		try {
			return await accion();
		} catch (error) {
			ultimoError = error;
			if (intento < total - 1) {
				await new Promise((sigue) => setTimeout(sigue, esperaMs));
			}
		}
	}
	throw ultimoError;
}
