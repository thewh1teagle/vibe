import { listen } from '@tauri-apps/api/event'
import { CONFIG_KEYS } from './config-keys'
import { readConfig, writeConfig } from './config-store'

/**
 * Whether this model has failed on the GPU on this machine before: it ran out of GPU memory, or any
 * other GPU failure was followed by a CPU retry that worked. The verdict is kept per model: a
 * smaller one may still fit, and the user did not ask to give up the GPU everywhere. The list keeps
 * its original key, so models remembered by earlier versions still start on the CPU.
 */
export function gpuOutOfMemoryBefore(modelPath: string | null): boolean {
	return modelPath !== null && readConfig<string[]>(CONFIG_KEYS.gpuOutOfMemoryModels, []).includes(modelPath)
}

/** Remember that this model needs the CPU here, so its next load starts there. */
export function rememberGpuFailure(modelPath: string | null) {
	if (!modelPath || gpuOutOfMemoryBefore(modelPath)) return
	writeConfig(CONFIG_KEYS.gpuOutOfMemoryModels, [...readConfig<string[]>(CONFIG_KEYS.gpuOutOfMemoryModels, []), modelPath])
}

export const rememberGpuOutOfMemory = rememberGpuFailure

/** What the backend reports after it retried a failed GPU run on the CPU. */
export interface GpuFallbackResult {
	/** Path of the model that was loaded, when the backend knows it. */
	model: string | null
	/** Whether the CPU retry worked: only then was the GPU the problem. False also when the reload failed. */
	succeeded: boolean
	transcriptionId?: string | null
}

export function applyGpuFallbackResult(result: GpuFallbackResult | null | undefined) {
	if (result?.succeeded && typeof result.model === 'string') rememberGpuFailure(result.model)
}

/** Listen for the backend's CPU-retry verdicts for as long as the app runs. */
export function listenGpuFallback(): () => void {
	const unlisten = listen<GpuFallbackResult>('gpu_fallback_result', ({ payload }) => applyGpuFallbackResult(payload))
	return () => void unlisten.then((dispose) => dispose()).catch(() => undefined)
}
