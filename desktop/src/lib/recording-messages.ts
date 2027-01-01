import { m } from '~/paraglide/messages.js'
import type { FinishedSource, RecordFinishEvent, RecordWarningEvent, SourceRole } from './recorder'

/**
 * Every sentence the recorder says to the user, and the rules for when it says one. Kept apart from
 * the state machine so the rules can be read and tested on their own: a notification is only ever
 * made from a `record_warning`, never from a level, so a quiet microphone or silent system audio
 * cannot produce one.
 */

export interface RecordingMessage {
	title: string
	body: string
}

export function sourceLabel(role: SourceRole) {
	return role === 'mic' ? m.microphone() : m.systemAudio()
}

/** "Microphone (Yeti) + System audio": the microphone is named, since that is the one people mix up. */
export function sourcesLine(sources: { role: SourceRole; name?: string }[], withNames: boolean) {
	return sources
		.map((source) => (source.role === 'mic' && withNames && source.name ? m.recordingSourceMicNamed({ name: source.name }) : sourceLabel(source.role)))
		.join(' + ')
}

export function startedNotification(sources: { role: SourceRole; name: string }[]): RecordingMessage {
	return { title: m.recordingStartedTitle(), body: sourcesLine(sources, true) }
}

/**
 * What to tell the user about a `record_warning`, or `null` when it must stay silent. `no_signal`
 * only counts for the microphone; `others` are the roles still being recorded.
 */
export function warningNotification(warning: Pick<RecordWarningEvent, 'role' | 'kind' | 'message'>, others: SourceRole[]): RecordingMessage | null {
	if (warning.kind === 'disk_full') return { title: m.recordingWarnDiskFullTitle(), body: m.recordingWarnDiskFullBody() }
	if (warning.kind === 'no_signal') {
		return warning.role === 'mic' ? { title: m.recordingWarnMicTitle(), body: m.recordingWarnNoSignalBody() } : null
	}
	const reason = warning.kind === 'device_lost' ? m.recordingWarnDeviceLostBody() : m.recordingWarnStreamErrorBody()
	if (warning.role === null) return { title: m.recordingWarnSourceTitle(), body: warning.message || reason }
	const title = warning.role === 'mic' ? m.recordingWarnMicTitle() : m.recordingWarnSystemTitle()
	// Never "the microphone is still recording" about the microphone's own failure.
	const stillRecording =
		warning.role !== 'mic' && others.includes('mic')
			? m.recordingWarnMicStillRecording()
			: warning.role !== 'system' && others.includes('system')
				? m.recordingWarnSystemStillRecording()
				: ''
	return { title, body: stillRecording ? `${reason} ${stillRecording}` : reason }
}

export function durationLabel(durationMs: number) {
	const seconds = Math.max(0, Math.round(durationMs / 1000))
	if (seconds < 60) return m.recordingDurationSeconds({ seconds: String(seconds) })
	return m.recordingDurationMinutes({ minutes: String(Math.round(seconds / 60)) })
}

/** A system source that stayed silent is only worth a word after this long: shorter is a test. */
export const SYSTEM_SILENT_NOTICE_MIN_MS = 30_000

export interface FinishNotice extends RecordingMessage {
	/** `info`: nothing is wrong (nothing played on the system side). `warning`: audio is missing. */
	level: 'info' | 'warning'
}

export interface FinishSummary {
	saved: RecordingMessage
	/** No source captured anything: `notices` holds the one message to show, instead of `saved`. */
	allSilent: boolean
	notices: FinishNotice[]
}

export function finishSummary(durationMs: number | undefined, sources: FinishedSource[] | undefined): FinishSummary {
	const list = sources ?? []
	const parts = [durationMs != null ? durationLabel(durationMs) : '', sourcesLine(list, false)].filter(Boolean)
	const saved = { title: m.recordingSavedTitle(), body: parts.join(' · ') }
	const empty = list.filter((source) => !source.hadSignal)
	if (empty.length === 0) return { saved, allSilent: false, notices: [] }
	if (empty.length === list.length) {
		return { saved, allSilent: true, notices: [{ level: 'warning', title: m.recordingSavedTitle(), body: m.recordingAllSilentBody() }] }
	}
	const notices: FinishNotice[] = []
	// One per role: two silent devices of a role say the same thing.
	if (empty.some((source) => source.role === 'mic')) {
		notices.push({ level: 'warning', title: m.recordingMicSilentTitle(), body: m.recordingMicSilentBody() })
	}
	// Recording both is a common default, and nothing playing is the normal case: a quiet note, and
	// only for a recording long enough that the user may have expected the other side on it.
	if (empty.some((source) => source.role === 'system') && (durationMs ?? 0) > SYSTEM_SILENT_NOTICE_MIN_MS) {
		notices.push({ level: 'info', title: m.recordingSystemSilentTitle(), body: m.recordingSystemSilentBody() })
	}
	return { saved, allSilent: false, notices }
}

/**
 * Whether the finish left the raw captures in the session folder on purpose (the merge failed and
 * the file holds one source). The recorder says so with `sourcesKept`; a build without that field
 * is read from the shape of the payload: a warning, several sources, at least one with signal.
 */
export function sourcesWereKept(finish: Pick<RecordFinishEvent, 'warning' | 'sources' | 'sourcesKept'>): boolean {
	if (typeof finish.sourcesKept === 'boolean') return finish.sourcesKept
	const sources = finish.sources ?? []
	return Boolean(finish.warning) && sources.length > 1 && sources.some((source) => source.hadSignal)
}

/**
 * The part of `record_finish.warning` worth showing as it is. The recorder's "the recording is
 * silent" sentence is English only and has a localized twin here, so it is cut off; what follows
 * it (a failed merge or conversion, which names the folder) stays.
 */
export function processingWarning(warning: string | null | undefined): string | null {
	const text = warning?.trim()
	if (!text) return null
	if (!text.startsWith('The recording is silent')) return text
	const marker = 'not muted.; '
	const at = text.indexOf(marker)
	return at >= 0 ? text.slice(at + marker.length).trim() || null : null
}

/** "The recording from 14:32 was interrupted. 47 minutes were saved." */
/** Why a paused recording's microphone indicator is still on: pausing drops the audio, it does not close the device. */
export function pausedInfo(sources: { role: SourceRole }[]) {
	return sources.some((source) => source.role === 'mic') ? m.recordingPausedMicrophoneInfo() : m.recordingPausedInfo()
}

export function interruptedTitle(startedAt: string | null, durationMs: number, locale?: string) {
	const date = startedAt ? new Date(startedAt) : null
	const time = date && !Number.isNaN(date.getTime()) ? date.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' }) : '—'
	const minutes = Math.round(durationMs / 60_000)
	if (minutes < 1) return m.recordingInterruptedTitleShort({ time })
	if (minutes === 1) return m.recordingInterruptedTitleOneMinute({ time })
	return m.recordingInterruptedTitle({ time, minutes: String(minutes) })
}

export function formatElapsed(totalSeconds: number) {
	const seconds = Math.max(0, Math.floor(totalSeconds))
	const hours = Math.floor(seconds / 3600)
	const minutes = Math.floor((seconds % 3600) / 60)
	const pad = (value: number) => String(value).padStart(2, '0')
	return hours > 0 ? `${hours}:${pad(minutes)}:${pad(seconds % 60)}` : `${pad(minutes)}:${pad(seconds % 60)}`
}
