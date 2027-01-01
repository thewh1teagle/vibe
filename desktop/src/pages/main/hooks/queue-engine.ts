import { invoke } from '@tauri-apps/api/core'
import { m } from '~/paraglide/messages.js'
import * as config from '~/lib/config'
import { withoutUnsupportedOptions, type ModelCapabilities, type ModelMetadata } from '~/lib/model'
import { fatalRunError, isOutOfMemory, isUserError, serverErrorCodes } from '~/lib/server-errors'
import type { Segment } from '~/lib/transcript'
import type { Preference } from '~/providers/preference'
import type { Job, JobOptions, QueuePause } from './queue-types'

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

/** The settings a file joining the queue now will run with. */
export function jobOptions({ modelPath, modelOptions, diarizeEnabled, maxSpeakers, stableTimestampsEnabled }: Preference): JobOptions {
	return { modelPath, modelOptions: { ...modelOptions }, diarizeEnabled, maxSpeakers, stableTimestampsEnabled }
}

/** What the model can do, asked of its file: the preference follows the selected model, and a moment late. */
export async function readModelMetadata({ modelPath, modelMetadata }: Preference): Promise<ModelMetadata | null> {
	return (await invoke<ModelMetadata | null>('get_model_metadata', { modelPath }).catch(() => null)) ?? modelMetadata
}

/** One file's request options, limited to what the model loaded for the run can do. */
export function engineOptions(options: JobOptions, capabilities: ModelCapabilities | undefined, modelsFolder: string) {
	const requiresVad = capabilities?.requires_vad ?? false
	return {
		...withoutUnsupportedOptions(options.modelOptions, capabilities),
		...(options.diarizeEnabled ? { diarize_model: `${modelsFolder}/${config.diarizeModelFilename}` } : {}),
		// An engine that does not know the field ignores it.
		...(options.diarizeEnabled && options.maxSpeakers !== null ? { max_speakers: options.maxSpeakers } : {}),
		...(options.stableTimestampsEnabled || requiresVad ? { vad_model: `${modelsFolder}/${config.vadModelFilename}` } : {}),
		...(options.stableTimestampsEnabled ? { stable_timestamps: true } : {}),
	}
}

/** Load the run's model again, starting the engine if it died. False when that failed, so the original error stands. */
export async function reloadModel(preference: Preference, noGpu: boolean): Promise<boolean> {
	try {
		await invoke('load_model', {
			modelPath: preference.modelPath,
			gpuDevice: preference.gpuDevice,
			noGpu,
			unloadTimeoutMinutes: preference.unloadTimeoutMinutes,
		})
		return true
	} catch (error) {
		console.error('reloading the model after memory ran out failed', error)
		return false
	}
}

export function errorParts(error: unknown) {
	const object = typeof error === 'object' && error !== null ? (error as { code?: string; message?: string }) : null
	return { code: object?.code, message: object?.message || String(error) }
}

/** The model did not fit, on either device: picking a smaller one is the way on. */
export function ranOutOfMemory(code: string | undefined, message: string) {
	return code === serverErrorCodes.GPU_OUT_OF_MEMORY || isOutOfMemory(code, message)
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

/** `during` is what failed: loading the model, or a file with the model already loaded. */
export function classifyRunFailure(code: string | undefined, message: string, during: 'load' | 'file' = 'load'): RunFailure {
	if (code === serverErrorCodes.SERVER_BINARY_MISSING) return { kind: 'engine_missing' }
	if (isOutOfMemory(code, message)) {
		return { kind: 'plain', message: during === 'load' ? m.transcribeOutOfMemory() : m.transcribeFileOutOfMemory() }
	}
	if (code && isUserError(code)) return { kind: 'user' }
	const fatal = fatalRunError(code, message)
	if (fatal === 'disk_full' || fatal === 'busy') return { kind: 'pause', reason: fatal }
	return { kind: 'report', fatal }
}

/** What a failed file says on its own row. */
export function failureText(failure: RunFailure, message: string): string {
	if (failure.kind === 'plain') return failure.message
	if (failure.kind === 'pause') return failure.reason === 'disk_full' ? m.queueDiskFullTitle() : m.queueBusyTitle()
	return message
}
