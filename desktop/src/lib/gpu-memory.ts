import { getVersion } from '@tauri-apps/api/app'
import { listen } from '@tauri-apps/api/event'
import { CONFIG_KEYS } from './config-keys'
import { deleteConfig, readConfig, usePersisted, writeConfig } from './config-store'

/**
 * Which models start on the CPU on this machine because the GPU let them down, kept per model: a
 * smaller one may still fit, and the user did not ask to give up the GPU everywhere.
 *
 * Two lists, because the two reasons age differently. Running out of GPU memory is a fact about
 * the model and the card, so it stays (what 3.4.0 and earlier remembered was cleared once, see
 * `migrations/clear-gpu-memory-list`). Any other GPU failure followed by a CPU retry that worked may
 * be a driver problem or a bug, so it is stored with the app version and forgotten by the next one.
 * Either is cleared for a model when the user turns "Transcribe on the CPU" off.
 */

interface FailedModels {
	version: string
	models: string[]
}

let appVersion: string | null = null

function strings(value: unknown): string[] {
	return Array.isArray(value) ? value.filter((entry): entry is string => typeof entry === 'string') : []
}

function parseFailed(value: unknown): FailedModels | null {
	if (typeof value !== 'object' || value === null) return null
	const { version, models } = value as { version?: unknown; models?: unknown }
	return typeof version === 'string' ? { version, models: strings(models) } : null
}

function outOfMemoryModels() {
	return strings(readConfig<unknown>(CONFIG_KEYS.gpuOutOfMemoryModels, []))
}

/** The non-OOM failures that still count: the ones this app version saw. */
function failedModels(stored: unknown = readConfig<unknown>(CONFIG_KEYS.gpuFailedModels, null)): string[] {
	const failed = parseFailed(stored)
	if (!failed) return []
	return appVersion === null || failed.version === '' || failed.version === appVersion ? failed.models : []
}

/**
 * Tell the memory which app version is running. Failures an other version remembered are forgotten:
 * the new one may have fixed what went wrong.
 */
export function setGpuMemoryVersion(version: string) {
	appVersion = version
	const failed = parseFailed(readConfig<unknown>(CONFIG_KEYS.gpuFailedModels, null))
	if (!failed || failed.version === version) return
	// Remembered before the version was known (the first moments of this launch): it is this one's.
	if (failed.version === '') writeConfig(CONFIG_KEYS.gpuFailedModels, { version, models: failed.models })
	else deleteConfig(CONFIG_KEYS.gpuFailedModels)
}

export function gpuOutOfMemoryBefore(modelPath: string | null): boolean {
	return modelPath !== null && outOfMemoryModels().includes(modelPath)
}

export function gpuFailedBefore(modelPath: string | null): boolean {
	return modelPath !== null && failedModels().includes(modelPath)
}

/** Whether this model's next load starts on the CPU because of what the GPU did before. */
export function runsOnCpuHere(modelPath: string | null): boolean {
	return gpuOutOfMemoryBefore(modelPath) || gpuFailedBefore(modelPath)
}

/** The same, for a component: follows the settings as they change. */
export function useRunsOnCpuHere(modelPath: string | null): boolean {
	const [outOfMemory] = usePersisted<unknown>(CONFIG_KEYS.gpuOutOfMemoryModels, null)
	const [failed] = usePersisted<unknown>(CONFIG_KEYS.gpuFailedModels, null)
	return modelPath !== null && (strings(outOfMemory).includes(modelPath) || failedModels(failed).includes(modelPath))
}

/** The GPU ran out of memory with this model: its next load starts on the CPU. */
export function rememberGpuOutOfMemory(modelPath: string | null) {
	if (!modelPath || gpuOutOfMemoryBefore(modelPath)) return
	writeConfig(CONFIG_KEYS.gpuOutOfMemoryModels, [...outOfMemoryModels(), modelPath])
}

/**
 * Any other GPU failure whose CPU retry worked. Returns whether this is news: true the first time a
 * model is remembered, which is when the user has to be told.
 */
export function rememberGpuFailure(modelPath: string | null): boolean {
	if (!modelPath || runsOnCpuHere(modelPath)) return false
	writeConfig(CONFIG_KEYS.gpuFailedModels, { version: appVersion ?? '', models: [...failedModels(), modelPath] })
	return true
}

/** The user wants the GPU for this model again: forget whatever it did. */
export function forgetGpuMemory(modelPath: string | null) {
	if (!modelPath) return
	if (gpuOutOfMemoryBefore(modelPath)) {
		writeConfig(
			CONFIG_KEYS.gpuOutOfMemoryModels,
			outOfMemoryModels().filter((model) => model !== modelPath),
		)
	}
	const failed = parseFailed(readConfig<unknown>(CONFIG_KEYS.gpuFailedModels, null))
	if (failed?.models.includes(modelPath)) {
		writeConfig(CONFIG_KEYS.gpuFailedModels, { ...failed, models: failed.models.filter((model) => model !== modelPath) })
	}
}

/** What the backend reports after it retried a failed GPU run on the CPU. */
export interface GpuFallbackResult {
	/** Path of the model that was loaded, when the backend knows it. */
	model: string | null
	/** Whether the CPU retry worked: only then was the GPU the problem. False also when the reload failed. */
	succeeded: boolean
	transcriptionId?: string | null
}

/** `onRemembered` runs once per model: when it moves to the CPU, not on every later verdict. */
export function applyGpuFallbackResult(result: GpuFallbackResult | null | undefined, onRemembered?: (modelPath: string) => void) {
	if (!result?.succeeded || typeof result.model !== 'string') return
	if (rememberGpuFailure(result.model)) onRemembered?.(result.model)
}

/** Listen for the backend's CPU-retry verdicts for as long as the app runs. */
export function listenGpuFallback(onRemembered?: (modelPath: string) => void): () => void {
	void getVersion()
		.then(setGpuMemoryVersion)
		.catch((error) => console.error('could not read the app version:', error))
	const unlisten = listen<GpuFallbackResult>('gpu_fallback_result', ({ payload }) => applyGpuFallbackResult(payload, onRemembered))
	return () => void unlisten.then((dispose) => dispose()).catch(() => undefined)
}
