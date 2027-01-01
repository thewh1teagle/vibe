import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import type { AudioDevice, StartRecordOutcome } from './audio'

/**
 * The one place that knows the recorder's commands and events (v3.4 recorder contract). Everything
 * else imports these wrappers, so a renamed argument or payload field is fixed here alone.
 */

export type SourceRole = 'mic' | 'system'

/**
 * `live`: samples arriving with signal. `quiet`: samples arriving, all silent. `no_data`: stream
 * open, no callbacks (normal for system audio while nothing plays). `failed`: open or stream error.
 */
export type SourceState = 'live' | 'quiet' | 'no_data' | 'failed'

export interface SourceStatus {
	role: SourceRole
	name: string
	state: SourceState
	/** 0..1 peak since the previous status. */
	level: number
}

export interface RecorderState {
	state: 'idle' | 'recording' | 'finishing'
	sessionId?: string
	/** RFC 3339 */
	startedAt?: string
	sources?: SourceStatus[]
	paused?: boolean
	/** How long the pause that is going on has lasted. */
	pausedMs?: number | null
	/** Recorded so far, pauses left out. */
	elapsedMs?: number
}

export interface InterruptedRecording {
	sessionId: string
	startedAt: string
	name: string | null
	durationMs: number
	sources: { role: SourceRole; name: string }[]
}

export interface RecordStatusEvent {
	sessionId: string
	/** Recorded so far, pauses left out. */
	elapsedMs: number
	paused?: boolean
	/** How long the pause that is going on has lasted. */
	pausedMs?: number | null
	sources: SourceStatus[]
}

export type RecordWarningKind = 'no_signal' | 'stream_error' | 'device_lost' | 'disk_full'

export interface RecordWarningEvent {
	sessionId: string
	role: SourceRole | null
	kind: RecordWarningKind
	message: string
}

export interface RecordProcessingEvent {
	sessionId: string
	stage: 'finalizing' | 'mixing' | 'normalizing'
}

export interface FinishedSource {
	role: SourceRole
	name: string
	durationMs: number
	peak: number
	hadSignal: boolean
}

export interface RecordFinishEvent {
	/** The finished media file. */
	path: string
	/** Its file name: the user's recording name, or the start time. */
	name: string
	warning?: string | null
	// Everything below is new in 3.4; a payload without it is treated as a plain finished file.
	sessionId?: string
	startedAt?: string
	durationMs?: number
	recovered?: boolean
	sources?: FinishedSource[]
	/**
	 * The merge failed and the file holds one source only; every raw capture is still in the session
	 * folder, so `complete_recording` (which removes that folder) must not be called.
	 */
	sourcesKept?: boolean
}

/** `record_error`: the session ended without a file. `sessionId` is null for a pre-3.4 payload. */
export interface RecordErrorEvent {
	sessionId: string | null
	message: string | null
}

export const RECORD_EVENTS = {
	status: 'record_status',
	warning: 'record_warning',
	processing: 'record_processing',
	finish: 'record_finish',
	/** Pre-3.4 failure event; still honoured so a failed capture never leaves the UI recording. */
	error: 'record_error',
} as const

export function startRecord(devices: AudioDevice[], recordingName: string | null) {
	return invoke<StartRecordOutcome | null>('start_record', { devices, recordingName })
}

/** Returns at once; finishing runs in the background and ends with `record_finish`. Idempotent. */
export function stopRecording() {
	return invoke<void>('stop_recording')
}

/**
 * Pause and resume. Both are idempotent and answer with the state that results: the recorder owns
 * it, windows only show it. The devices stay open during a pause; what they deliver is dropped.
 */
export function pauseRecording() {
	return invoke<RecorderState>('pause_recording')
}

export function resumeRecording() {
	return invoke<RecorderState>('resume_recording')
}

export function recordingState() {
	return invoke<RecorderState>('recording_state')
}

/** Tell the recorder the project is saved, which is its cue to delete the raw per-source captures. */
export function completeRecording(sessionId: string) {
	return invoke<void>('complete_recording', { sessionId })
}

export function listInterruptedRecordings() {
	return invoke<InterruptedRecording[]>('list_interrupted_recordings')
}

/** Repairs and finishes an interrupted session; answers with `record_finish { recovered: true }`. */
export function recoverRecording(sessionId: string) {
	return invoke<void>('recover_recording', { sessionId })
}

export function discardRecording(sessionId: string) {
	return invoke<void>('discard_recording', { sessionId })
}

/** Hide the floating indicator for the recording in progress only. */
export function hideRecordingIndicator() {
	return invoke<void>('hide_recording_indicator')
}

export interface RecorderListeners {
	onStatus?: (event: RecordStatusEvent) => void
	onWarning?: (event: RecordWarningEvent) => void
	onProcessing?: (event: RecordProcessingEvent) => void
	onFinish?: (event: RecordFinishEvent) => void
	onError?: (event: RecordErrorEvent) => void
}

/** Removes every listener. `ready` resolves once all of them are registered with the backend. */
export type RecorderSubscription = (() => void) & { ready?: Promise<void> }

export function parseRecordError(payload: unknown): RecordErrorEvent {
	if (typeof payload === 'string') return { sessionId: null, message: payload }
	const fields = (payload ?? {}) as { sessionId?: unknown; message?: unknown }
	return {
		sessionId: typeof fields.sessionId === 'string' && fields.sessionId ? fields.sessionId : null,
		message: typeof fields.message === 'string' && fields.message ? fields.message : null,
	}
}

/** Subscribe to the recorder's events; the returned function removes every listener. */
export function listenRecorder(listeners: RecorderListeners): RecorderSubscription {
	const pending: Promise<UnlistenFn>[] = []
	if (listeners.onStatus) pending.push(listen<RecordStatusEvent>(RECORD_EVENTS.status, ({ payload }) => listeners.onStatus?.(payload)))
	if (listeners.onWarning) pending.push(listen<RecordWarningEvent>(RECORD_EVENTS.warning, ({ payload }) => listeners.onWarning?.(payload)))
	if (listeners.onProcessing) pending.push(listen<RecordProcessingEvent>(RECORD_EVENTS.processing, ({ payload }) => listeners.onProcessing?.(payload)))
	if (listeners.onFinish) pending.push(listen<RecordFinishEvent>(RECORD_EVENTS.finish, ({ payload }) => listeners.onFinish?.(payload)))
	if (listeners.onError) {
		pending.push(listen<unknown>(RECORD_EVENTS.error, ({ payload }) => listeners.onError?.(parseRecordError(payload))))
	}
	const dispose: RecorderSubscription = () => {
		for (const unlisten of pending) void unlisten.then((stop) => stop()).catch(() => undefined)
	}
	// A listener that failed to register must not keep whoever waits for `ready` waiting forever.
	dispose.ready = Promise.allSettled(pending).then(() => undefined)
	return dispose
}

/** Clamp a reported level to 0..1; anything that is not a finite number is silence. */
export function clampLevel(level: unknown): number {
	return typeof level === 'number' && Number.isFinite(level) ? Math.min(Math.max(level, 0), 1) : 0
}
