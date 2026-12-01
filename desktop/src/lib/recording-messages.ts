import { m } from '~/paraglide/messages.js'
import type { FinishedSource, RecordWarningEvent, SourceRole } from './recorder'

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
	const stillRecording = others.includes('mic') ? m.recordingWarnMicStillRecording() : others.includes('system') ? m.recordingWarnSystemStillRecording() : ''
	return { title, body: stillRecording ? `${reason} ${stillRecording}` : reason }
}

export function durationLabel(durationMs: number) {
	const seconds = Math.max(0, Math.round(durationMs / 1000))
	if (seconds < 60) return m.recordingDurationSeconds({ seconds: String(seconds) })
	return m.recordingDurationMinutes({ minutes: String(Math.round(seconds / 60)) })
}

export interface FinishSummary {
	saved: RecordingMessage
	/** One per source that captured nothing; a live microphone does not hide an empty system source. */
	silent: RecordingMessage[]
}

export function finishSummary(durationMs: number | undefined, sources: FinishedSource[] | undefined): FinishSummary {
	const list = sources ?? []
	const parts = [durationMs != null ? durationLabel(durationMs) : '', sourcesLine(list, false)].filter(Boolean)
	const saved = { title: m.recordingSavedTitle(), body: parts.join(' · ') }
	const empty = list.filter((source) => !source.hadSignal)
	if (empty.length === 0) return { saved, silent: [] }
	if (empty.length === list.length) {
		return { saved, silent: empty.map((source) => ({ title: silentTitle(source.role), body: m.recordingAllSilentBody() })) }
	}
	return {
		saved,
		silent: empty.map((source) => ({
			title: silentTitle(source.role),
			body: source.role === 'system' ? m.recordingSystemSilentBody() : m.recordingMicSilentBody(),
		})),
	}
}

function silentTitle(role: SourceRole) {
	return role === 'system' ? m.recordingSystemSilentTitle() : m.recordingMicSilentTitle()
}

/** "The recording from 14:32 was interrupted. 47 minutes were saved." */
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
