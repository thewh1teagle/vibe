import { beforeEach, describe, expect, it, vi } from 'vitest'

const tauri = vi.hoisted(() => ({
	config: new Map<string, unknown>(),
	listeners: new Map<string, (event: { payload: unknown }) => void>(),
	version: '3.4.0',
}))

vi.mock('./config-store', () => ({
	readConfig: (key: string, fallback: unknown) => (tauri.config.has(key) ? tauri.config.get(key) : fallback),
	writeConfig: (key: string, value: unknown) => void tauri.config.set(key, value),
	deleteConfig: (key: string) => void tauri.config.delete(key),
	usePersisted: vi.fn(),
}))
vi.mock('@tauri-apps/api/app', () => ({ getVersion: vi.fn(async () => tauri.version) }))
vi.mock('@tauri-apps/api/event', () => ({
	listen: vi.fn(async (event: string, handler: (event: { payload: unknown }) => void) => {
		tauri.listeners.set(event, handler)
		return () => tauri.listeners.delete(event)
	}),
}))

import { CONFIG_KEYS } from './config-keys'
import {
	applyGpuFallbackResult,
	forgetGpuMemory,
	gpuFailedBefore,
	gpuOutOfMemoryBefore,
	listenGpuFallback,
	rememberGpuFailure,
	rememberGpuOutOfMemory,
	runsOnCpuHere,
	setGpuMemoryVersion,
} from './gpu-memory'

const turbo = '/models/whisper-large-v3-turbo.bin'
const parakeet = '/models/parakeet-tdt.gguf'

describe('gpu memory', () => {
	beforeEach(() => {
		tauri.config.clear()
		tauri.listeners.clear()
		tauri.version = '3.4.0'
		setGpuMemoryVersion('3.4.0')
	})

	it('remembers an out-of-memory model, once, under the key earlier versions used', () => {
		expect(runsOnCpuHere(turbo)).toBe(false)
		rememberGpuOutOfMemory(turbo)
		rememberGpuOutOfMemory(turbo)
		expect(gpuOutOfMemoryBefore(turbo)).toBe(true)
		expect(runsOnCpuHere(turbo)).toBe(true)
		expect(runsOnCpuHere(parakeet)).toBe(false)
		expect(runsOnCpuHere(null)).toBe(false)
		expect(tauri.config.get(CONFIG_KEYS.gpuOutOfMemoryModels)).toEqual([turbo])
		tauri.config.set(CONFIG_KEYS.gpuOutOfMemoryModels, [parakeet])
		rememberGpuOutOfMemory(turbo)
		expect(tauri.config.get(CONFIG_KEYS.gpuOutOfMemoryModels)).toEqual([parakeet, turbo])
	})

	it('keeps any other GPU failure apart, with the app version that saw it', () => {
		const told = vi.fn()
		applyGpuFallbackResult({ model: turbo, succeeded: true }, told)
		expect(runsOnCpuHere(turbo)).toBe(true)
		expect(gpuFailedBefore(turbo)).toBe(true)
		expect(gpuOutOfMemoryBefore(turbo)).toBe(false)
		expect(tauri.config.get(CONFIG_KEYS.gpuFailedModels)).toEqual({ version: '3.4.0', models: [turbo] })
		expect(tauri.config.has(CONFIG_KEYS.gpuOutOfMemoryModels)).toBe(false)
		// The user is told when the model moves to the CPU, not on every later verdict.
		applyGpuFallbackResult({ model: turbo, succeeded: true }, told)
		expect(told).toHaveBeenCalledTimes(1)
		expect(told).toHaveBeenCalledWith(turbo)
	})

	it('says nothing for a model that already starts on the CPU', () => {
		rememberGpuOutOfMemory(turbo)
		expect(rememberGpuFailure(turbo)).toBe(false)
		expect(tauri.config.has(CONFIG_KEYS.gpuFailedModels)).toBe(false)
	})

	it('forgets the other failures when the app version changes, but not the out-of-memory ones', () => {
		rememberGpuFailure(turbo)
		rememberGpuOutOfMemory(parakeet)
		setGpuMemoryVersion('3.4.1')
		expect(runsOnCpuHere(turbo)).toBe(false)
		expect(tauri.config.has(CONFIG_KEYS.gpuFailedModels)).toBe(false)
		expect(runsOnCpuHere(parakeet)).toBe(true)
		// A failure the new version sees is its own.
		rememberGpuFailure(turbo)
		expect(tauri.config.get(CONFIG_KEYS.gpuFailedModels)).toEqual({ version: '3.4.1', models: [turbo] })
	})

	it('gives the GPU back to one model when the user asks for it', () => {
		rememberGpuFailure(turbo)
		rememberGpuFailure(parakeet)
		rememberGpuOutOfMemory('/models/big.bin')
		forgetGpuMemory(turbo)
		forgetGpuMemory('/models/big.bin')
		forgetGpuMemory(null)
		expect(runsOnCpuHere(turbo)).toBe(false)
		expect(runsOnCpuHere('/models/big.bin')).toBe(false)
		expect(runsOnCpuHere(parakeet)).toBe(true)
	})

	it('learns nothing from a CPU retry that failed too: the GPU was not the problem', () => {
		const told = vi.fn()
		applyGpuFallbackResult({ model: turbo, succeeded: false }, told)
		applyGpuFallbackResult(null, told)
		applyGpuFallbackResult({ model: undefined as unknown as string, succeeded: true }, told)
		expect(runsOnCpuHere(turbo)).toBe(false)
		expect(tauri.config.has(CONFIG_KEYS.gpuFailedModels)).toBe(false)
		expect(told).not.toHaveBeenCalled()
	})

	it('survives a config file someone edited by hand', () => {
		tauri.config.set(CONFIG_KEYS.gpuFailedModels, 'nonsense')
		tauri.config.set(CONFIG_KEYS.gpuOutOfMemoryModels, { not: 'a list' })
		expect(runsOnCpuHere(turbo)).toBe(false)
		expect(rememberGpuFailure(turbo)).toBe(true)
		expect(runsOnCpuHere(turbo)).toBe(true)
	})

	it('listens for the backend verdict, reads the version, and forgets what another version saw', async () => {
		tauri.config.set(CONFIG_KEYS.gpuFailedModels, { version: '3.3.9', models: [turbo] })
		tauri.version = '3.4.0'
		const told = vi.fn()
		const stop = listenGpuFallback(told)
		await Promise.resolve()
		await Promise.resolve()
		expect(runsOnCpuHere(turbo)).toBe(false)
		tauri.listeners.get('gpu_fallback_result')?.({ payload: { model: parakeet, succeeded: true } })
		expect(runsOnCpuHere(parakeet)).toBe(true)
		expect(told).toHaveBeenCalledWith(parakeet)
		stop()
	})
})
