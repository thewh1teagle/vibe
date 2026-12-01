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
	elapsedMs: number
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
	onError?: (message: string | null) => void
}

/** Subscribe to the recorder's events; the returned function removes every listener. */
export function listenRecorder(listeners: RecorderListeners): () => void {
	const pending: Promise<UnlistenFn>[] = []
	if (listeners.onStatus) pending.push(listen<RecordStatusEvent>(RECORD_EVENTS.status, ({ payload }) => listeners.onStatus?.(payload)))
	if (listeners.onWarning) pending.push(listen<RecordWarningEvent>(RECORD_EVENTS.warning, ({ payload }) => listeners.onWarning?.(payload)))
	if (listeners.onProcessing) pending.push(listen<RecordProcessingEvent>(RECORD_EVENTS.processing, ({ payload }) => listeners.onProcessing?.(payload)))
	if (listeners.onFinish) pending.push(listen<RecordFinishEvent>(RECORD_EVENTS.finish, ({ payload }) => listeners.onFinish?.(payload)))
	if (listeners.onError) {
		pending.push(
			listen<string | { message?: string } | null>(RECORD_EVENTS.error, ({ payload }) =>
				listeners.onError?.(typeof payload === 'string' ? payload : (payload?.message ?? null)),
			),
		)
	}
	return () => {
		for (const unlisten of pending) void unlisten.then((dispose) => dispose()).catch(() => undefined)
	}
}

/** Clamp a reported level to 0..1; anything that is not a finite number is silence. */
export function clampLevel(level: unknown): number {
	return typeof level === 'number' && Number.isFinite(level) ? Math.min(Math.max(level, 0), 1) : 0
}
