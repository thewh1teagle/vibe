import { beforeEach, describe, expect, it, vi } from 'vitest'

const tauri = vi.hoisted(() => ({
	config: new Map<string, unknown>(),
	listeners: new Map<string, (event: { payload: unknown }) => void>(),
}))

vi.mock('./config-store', () => ({
	readConfig: (key: string, fallback: unknown) => (tauri.config.has(key) ? tauri.config.get(key) : fallback),
	writeConfig: (key: string, value: unknown) => void tauri.config.set(key, value),
}))
vi.mock('@tauri-apps/api/event', () => ({
	listen: vi.fn(async (event: string, handler: (event: { payload: unknown }) => void) => {
		tauri.listeners.set(event, handler)
		return () => tauri.listeners.delete(event)
	}),
}))

import { CONFIG_KEYS } from './config-keys'
import { applyGpuFallbackResult, gpuOutOfMemoryBefore, listenGpuFallback, rememberGpuFailure, rememberGpuOutOfMemory } from './gpu-memory'

const turbo = '/models/whisper-large-v3-turbo.bin'
const parakeet = '/models/parakeet-tdt.gguf'

describe('gpu memory', () => {
	beforeEach(() => {
		tauri.config.clear()
		tauri.listeners.clear()
	})

	it('remembers per model, once', () => {
		expect(gpuOutOfMemoryBefore(turbo)).toBe(false)
		rememberGpuOutOfMemory(turbo)
		rememberGpuFailure(turbo)
		expect(gpuOutOfMemoryBefore(turbo)).toBe(true)
		expect(gpuOutOfMemoryBefore(parakeet)).toBe(false)
		expect(gpuOutOfMemoryBefore(null)).toBe(false)
		expect(tauri.config.get(CONFIG_KEYS.gpuOutOfMemoryModels)).toEqual([turbo])
	})

	it('keeps the models remembered by earlier versions', () => {
		tauri.config.set(CONFIG_KEYS.gpuOutOfMemoryModels, [parakeet])
		rememberGpuFailure(turbo)
		expect(tauri.config.get(CONFIG_KEYS.gpuOutOfMemoryModels)).toEqual([parakeet, turbo])
	})

	it('starts a model on the CPU after any GPU failure whose CPU retry worked', () => {
		applyGpuFallbackResult({ model: turbo, succeeded: true })
		expect(gpuOutOfMemoryBefore(turbo)).toBe(true)
	})

	it('learns nothing from a CPU retry that failed too: the GPU was not the problem', () => {
		applyGpuFallbackResult({ model: turbo, succeeded: false })
		applyGpuFallbackResult(null)
		applyGpuFallbackResult({ model: undefined as unknown as string, succeeded: true })
		expect(gpuOutOfMemoryBefore(turbo)).toBe(false)
		expect(tauri.config.has(CONFIG_KEYS.gpuOutOfMemoryModels)).toBe(false)
	})

	it('listens for the backend verdict', async () => {
		const stop = listenGpuFallback()
		await Promise.resolve()
		tauri.listeners.get('gpu_fallback_result')?.({ payload: { model: parakeet, succeeded: true } })
		expect(gpuOutOfMemoryBefore(parakeet)).toBe(true)
		stop()
	})
})
