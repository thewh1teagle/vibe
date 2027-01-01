import { invoke } from '@tauri-apps/api/core'
import { m } from '~/paraglide/messages.js'
import * as config from '~/lib/config'
import { fatalRunError, isGpuOutOfMemory, isUserError, serverErrorCodes } from '~/lib/server-errors'
import type { Segment } from '~/lib/transcript'
import type { Preference } from '~/providers/preference'
import type { Job, QueuePause } from './queue-types'

/** What a queue run asks of the engine, and how it reads the engine's failures. */

/** Which of `paths` are gone from disk. A failed check blocks nothing: each file still fails on its own. */
export async function missingFiles(paths: string[]): Promise<string[]> {
	if (paths.length === 0) return []
	try {
		return (await invoke<string[] | null>('missing_files', { paths })) ?? []
	} catch (error) {
		console.error('could not check the queued files:', error)
		return []
	}
}

/** Options shared by every file of a run (diarize / vad model paths). */
export async function buildSharedOptions(preference: Preference) {
	const requiresVad = preference.modelMetadata?.capabilities.requires_vad ?? false
	const needsFolder = preference.diarizeEnabled || preference.stableTimestampsEnabled || requiresVad
	const modelsFolder = needsFolder ? await invoke<string>('get_models_folder') : null
	return {
		...(preference.diarizeEnabled ? { diarize_model: `${modelsFolder}/${config.diarizeModelFilename}` } : {}),
		...(preference.stableTimestampsEnabled || requiresVad ? { vad_model: `${modelsFolder}/${config.vadModelFilename}` } : {}),
		...(preference.stableTimestampsEnabled ? { stable_timestamps: true } : {}),
	}
}

/** Reload the current model on the CPU. False when even that failed, so the original error stands. */
export async function reloadOnCpu(preference: Preference): Promise<boolean> {
	try {
		await invoke('load_model', {
			modelPath: preference.modelPath,
			gpuDevice: preference.gpuDevice,
			noGpu: true,
			unloadTimeoutMinutes: preference.unloadTimeoutMinutes,
		})
		return true
	} catch (error) {
		console.error('reloading on the CPU after the GPU ran out of memory failed', error)
		return false
	}
}

export function errorParts(error: unknown) {
	const object = typeof error === 'object' && error !== null ? (error as { code?: string; message?: string }) : null
	return { code: object?.code, message: object?.message || String(error) }
}

/** The model did not fit, on either device: picking a smaller one is the way on. */
export function ranOutOfMemory(code: string | undefined, message: string) {
	return code === serverErrorCodes.OUT_OF_MEMORY || isGpuOutOfMemory(code, message)
}

/** A run that stopped early replaces the text only when it wrote more: the old one may hold edits. */
export function longerText(written: Segment[], before: Segment[]) {
	return before.length >= written.length ? before : written
}

/** Closing now would lose this job's text: saving is off, or it failed. */
export function hasUnsavedText(job: Job) {
	return Boolean(job.saveFailed) || (!job.hydrated && !job.savedPath && (job.status === 'done' || job.segments.length > 0))
}

/** What the queue does about a failed transcription or model load. */
export type RunFailure =
	/** Not this file's fault and not a bug: stop, keep the rest queued, offer Continue. */
	| { kind: 'pause'; reason: QueuePause['reason'] }
	/** The engine binary is gone: its own dialog explains, and nothing queued can run. */
	| { kind: 'engine_missing' }
	/** A plain sentence is the whole answer; no bug report. */
	| { kind: 'plain'; message: string }
	/** The input was the problem (a file that is not audio). */
	| { kind: 'user' }
	/** Unexpected: the bug-report modal, and the run stops when every later file would fail too. */
	| { kind: 'report'; fatal: 'no_model' | 'engine_died' | null }

export function classifyRunFailure(code: string | undefined, message: string): RunFailure {
	if (code === serverErrorCodes.SERVER_BINARY_MISSING) return { kind: 'engine_missing' }
	if (code === serverErrorCodes.OUT_OF_MEMORY) return { kind: 'plain', message: m.transcribeOutOfMemory() }
	if (code && isUserError(code)) return { kind: 'user' }
	const fatal = fatalRunError(code, message)
	if (fatal === 'disk_full' || fatal === 'busy') return { kind: 'pause', reason: fatal }
	return { kind: 'report', fatal }
}
