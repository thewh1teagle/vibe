import { Square, X } from 'lucide-react'
import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { SegmentMeter, SourceIcon, isWarning, sourceNote, sourceNoteLabel, type SourceNote } from '~/components/recording-meter'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { readConfig } from '~/lib/config-store'
import { supportedLanguages } from '~/lib/i18n'
import { formatElapsed, sourceLabel } from '~/lib/recording-messages'
import {
	clampLevel,
	hideRecordingIndicator,
	listenRecorder,
	recordingState,
	stopRecording,
	type RecordWarningEvent,
	type SourceRole,
	type SourceStatus,
} from '~/lib/recorder'
import { cn } from '~/lib/style'
import { m } from '~/paraglide/messages.js'
import { getLocale, getTextDirection, setLocale } from '~/paraglide/runtime.js'

type Problem = 'no_signal' | 'failed'

interface IndicatorState {
	sessionId: string | null
	sources: SourceStatus[]
	problems: Partial<Record<SourceRole, Problem>>
	saving: boolean
}

const EMPTY: IndicatorState = { sessionId: null, sources: [], problems: {}, saving: false }

/** A `record_warning` that marks one source as certainly not recorded; anything else leaves it alone. */
export function problemOf(warning: Pick<RecordWarningEvent, 'role' | 'kind'>): { role: SourceRole; problem: Problem } | null {
	if (!warning.role) return null
	if (warning.kind === 'no_signal') return warning.role === 'mic' ? { role: 'mic', problem: 'no_signal' } : null
	if (warning.kind === 'stream_error' || warning.kind === 'device_lost') return { role: warning.role, problem: 'failed' }
	return null
}

function Source({ role, note, level }: { role: SourceRole; note: SourceNote; level: number }) {
	const label = note ? `${sourceLabel(role)}: ${sourceNoteLabel(note)}` : sourceLabel(role)
	return (
		<span title={label} className={cn('flex shrink-0 items-center gap-1.5', isWarning(note) ? 'text-amber-400' : note ? 'text-zinc-500' : 'text-zinc-200')}>
			<SourceIcon role={role} className="h-4 w-4" />
			{note ? <small className="text-[11px] font-medium whitespace-nowrap">{sourceNoteLabel(note)}</small> : <SegmentMeter level={level} />}
			<span className="sr-only">{label}</span>
		</span>
	)
}

/**
 * The floating pill shown while recording with the main window hidden: one meter per source, the
 * clock, Stop, and X. Rust creates, shows and hides the window; this only draws what the recorder
 * reports. It never takes focus, so nothing here is focused on mount.
 */
export default function RecordingIndicatorWindow() {
	const configuredLocale = readConfig(CONFIG_KEYS.displayLanguage, 'en-US')
	if (supportedLanguages[configuredLocale] && configuredLocale !== getLocale()) {
		setLocale(configuredLocale as never, { reload: false })
	}
	const direction = getTextDirection(configuredLocale)

	const [state, setState] = useState<IndicatorState>(EMPTY)
	const [seconds, setSeconds] = useState(0)
	const clockRef = useRef({ elapsedMs: 0, at: Date.now(), running: false })

	useLayoutEffect(() => {
		document.title = m.appTitle()
		document.body.dir = direction
		// Same transparent, unscrollable window as the dictation indicator.
		document.documentElement.classList.add('dictation-indicator-window')
		return () => document.documentElement.classList.remove('dictation-indicator-window')
	}, [direction])

	useEffect(() => {
		let cancelled = false
		const setClock = (elapsedMs: number, running: boolean) => {
			clockRef.current = { elapsedMs, at: Date.now(), running }
		}
		recordingState()
			.then((initial) => {
				if (cancelled || initial.state === 'idle') return
				const startedAt = initial.startedAt ? new Date(initial.startedAt).getTime() : Number.NaN
				setClock(Number.isNaN(startedAt) ? 0 : Math.max(0, Date.now() - startedAt), initial.state === 'recording')
				setState((previous) => ({
					...previous,
					sessionId: initial.sessionId ?? null,
					sources: initial.sources ?? [],
					saving: initial.state === 'finishing',
				}))
			})
			.catch(console.error)
		const unlisten = listenRecorder({
			onStatus: (event) => {
				setClock(Math.max(0, event.elapsedMs), true)
				// A new session starts clean: last recording's warnings are not this one's.
				setState((previous) => ({
					sessionId: event.sessionId,
					sources: event.sources,
					problems: previous.sessionId === event.sessionId ? previous.problems : {},
					saving: false,
				}))
			},
			onWarning: (event) => {
				const problem = problemOf(event)
				if (problem) setState((previous) => ({ ...previous, problems: { ...previous.problems, [problem.role]: problem.problem } }))
			},
			onProcessing: () => {
				clockRef.current = {
					...clockRef.current,
					elapsedMs: clockRef.current.elapsedMs + (clockRef.current.running ? Date.now() - clockRef.current.at : 0),
					running: false,
				}
				setState((previous) => ({ ...previous, saving: true }))
			},
			onFinish: () => {
				setClock(0, false)
				setState(EMPTY)
			},
			onError: () => {
				setClock(0, false)
				setState(EMPTY)
			},
		})
		const timer = window.setInterval(() => {
			const { elapsedMs, at, running } = clockRef.current
			setSeconds(Math.floor((elapsedMs + (running ? Date.now() - at : 0)) / 1000))
		}, 250)
		return () => {
			cancelled = true
			window.clearInterval(timer)
			unlisten()
		}
	}, [])

	const notes = (['mic', 'system'] as const).map((role) => {
		const source = state.sources.find((candidate) => candidate.role === role)
		return { role, note: sourceNote(role, source ? { state: source.state, problem: state.problems[role] } : undefined), level: clampLevel(source?.level) }
	})
	const warning = notes.find((entry) => isWarning(entry.note))

	return (
		<div className="flex h-screen w-screen items-center justify-center p-2">
			{/* The row is left-to-right in every locale: meters and a clock are not text. */}
			<div
				dir="ltr"
				role="status"
				aria-label={m.recordingInProgress()}
				className={cn(
					'flex h-12 max-w-full items-center gap-2.5 rounded-full border bg-zinc-950 ps-3.5 pe-2 text-sm font-medium text-zinc-50 shadow-[0_12px_35px_rgba(0,0,0,0.32),0_2px_8px_rgba(0,0,0,0.22)]',
					warning ? 'border-amber-400/80 ring-2 ring-amber-400/45' : 'border-white/10',
				)}>
				<span aria-hidden className="h-2.5 w-2.5 shrink-0 rounded-full bg-red-500 shadow-[0_0_0_4px_rgba(239,68,68,0.18)] motion-safe:animate-pulse" />
				{notes.map((entry, index) => (
					<span key={entry.role} className="flex items-center gap-2.5">
						{index > 0 && <span aria-hidden className="h-5 w-px bg-white/12" />}
						<Source role={entry.role} note={entry.note} level={state.saving ? 0 : entry.level} />
					</span>
				))}
				<span aria-hidden className="h-5 w-px bg-white/12" />
				<span role="timer" className="font-mono text-[13px] tabular-nums">
					{formatElapsed(seconds)}
				</span>
				<button
					type="button"
					tabIndex={-1}
					aria-label={state.saving ? m.recordingSaving() : m.stopRecording()}
					title={state.saving ? m.recordingSaving() : m.stopRecording()}
					disabled={state.saving}
					onClick={() => void stopRecording().catch(console.error)}
					className="flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded-full bg-red-500 text-white transition-colors duration-150 hover:bg-red-400 disabled:cursor-default disabled:opacity-60">
					{state.saving ? (
						<span className="h-3 w-3 animate-spin rounded-full border-2 border-current border-t-transparent" />
					) : (
						<Square className="h-2.5 w-2.5 fill-current" />
					)}
				</button>
				<button
					type="button"
					tabIndex={-1}
					aria-label={m.recordingIndicatorHide()}
					title={m.recordingIndicatorHide()}
					onClick={() => void hideRecordingIndicator().catch(console.error)}
					className="flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded-full text-zinc-400 transition-colors duration-150 hover:bg-white/10 hover:text-zinc-50">
					<X className="h-3.5 w-3.5" />
				</button>
				{/* The pill has no room for a sentence; a screen reader still gets one. */}
				{warning && (
					<span role="alert" className="sr-only">
						{sourceLabel(warning.role)}: {sourceNoteLabel(warning.note)}
					</span>
				)}
			</div>
		</div>
	)
}
