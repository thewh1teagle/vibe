import { afterEach, describe, expect, it, vi } from 'vitest'

const tauri = vi.hoisted(() => ({
	progress: null as ((event: { payload: [number, number] }) => void) | null,
	finish: null as ((path: string) => void) | null,
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => true) }))
vi.mock('@tauri-apps/api/event', () => ({
	emit: vi.fn(),
	listen: vi.fn(async (_event: string, handler: (event: { payload: [number, number] }) => void) => {
		tauri.progress = handler
		return () => undefined
	}),
}))
vi.mock('@tauri-apps/api/path', () => ({ join: async (...parts: string[]) => parts.join('/') }))
vi.mock('./model', async (original) => ({
	...(await original<typeof import('./model')>()),
	getModelsFolder: async () => '/models',
	downloadModel: () => new Promise<string>((resolve) => (tauri.finish = resolve)),
}))

import { getInstallState, installCatalogModel, STALL_MS } from './model-install'
import type { CatalogModel } from './model-catalog'

const model = { id: 'turbo', name: 'Turbo', url: 'https://example.com/turbo.bin', size: 100, sha256: 'x' } as unknown as CatalogModel

describe('download stall notice', () => {
	afterEach(() => vi.useRealTimers())

	it('waits longer than the backend’s own 45 second silence limit', () => {
		expect(STALL_MS).toBeGreaterThan(45_000)
	})

	it('does not cry "connection lost" on a slow connection that reports every 2 MB', async () => {
		vi.useFakeTimers()
		const read = getInstallState
		const installing = installCatalogModel(model)
		await vi.advanceTimersByTimeAsync(10)
		tauri.progress?.({ payload: [10, 100] })
		// 40 seconds between two progress events is a slow download, not a lost one.
		await vi.advanceTimersByTimeAsync(40_000)
		expect(read().active).toMatchObject({ progress: 10 })
		expect(read().active?.stalled).toBeFalsy()
		tauri.progress?.({ payload: [20, 100] })
		await vi.advanceTimersByTimeAsync(STALL_MS + 2000)
		expect(read().active?.stalled).toBe(true)
		// The next bytes clear it.
		tauri.progress?.({ payload: [30, 100] })
		expect(read().active?.stalled).toBe(false)
		tauri.finish?.('/models/turbo.bin')
		await vi.advanceTimersByTimeAsync(10)
		expect(await installing).toEqual({ status: 'installed', path: '/models/turbo.bin' })
	})
})
