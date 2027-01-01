import { Pause, Play, Square, X } from 'lucide-react'
import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { SegmentMeter, SourceIcon, isWarning, sourceNote, sourceNoteLabel, type SourceNote } from '~/components/recording-meter'
import { formatElapsed, pausedInfo, sourceLabel } from '~/lib/recording-messages'
import {
	clampLevel,
	hideRecordingIndicator,
	listenRecorder,
	pauseRecording,
	recordingState,
	resumeRecording,
	stopRecording,
	type RecordWarningEvent,
	type SourceRole,
	type SourceStatus,
} from '~/lib/recorder'
import { cn } from '~/lib/style'
import { m } from '~/paraglide/messages.js'
import { getLocale, getTextDirection } from '~/paraglide/runtime.js'

type Problem = 'no_signal' | 'failed'

interface IndicatorState {
	sessionId: string | null
	sources: SourceStatus[]
	problems: Partial<Record<SourceRole, Problem>>
	saving: boolean
	paused: boolean
	/** How long it has been paused. Every status brings it up to date. */
	pausedMs: number
}

const EMPTY: IndicatorState = { sessionId: null, sources: [], problems: {}, saving: false, paused: false, pausedMs: 0 }

/** A `record_warning` that marks one source as certainly not recorded; anything else leaves it alone. */
export function problemOf(warning: Pick<RecordWarningEvent, 'role' | 'kind'>): { role: SourceRole; problem: Problem } | null {
	if (!warning.role) return null
	if (warning.kind === 'no_signal') return warning.role === 'mic' ? { role: 'mic', problem: 'no_signal' } : null
	if (warning.kind === 'stream_error' || warning.kind === 'device_lost') return { role: warning.role, problem: 'failed' }
	return null
}

/**
 * One source: its icon, then a meter, or a word when it is certainly not being recorded. Only a
 * failure gets a word; system audio with nothing playing is normal and shows a dimmed meter, and a
 * source that was not selected a dimmed icon. The word is the first thing to give way when the
 * window is narrow: it truncates, the icon never does.
 */
function Source({ role, note, level }: { role: SourceRole; note: SourceNote; level: number }) {
	const label = note ? `${sourceLabel(role)}: ${sourceNoteLabel(note)}` : sourceLabel(role)
	const warning = isWarning(note)
	return (
		<span
			title={label}
			data-source={role}
			className={cn('flex min-w-0 items-center gap-1.5', warning ? 'text-amber-400' : note === 'not_selected' ? 'text-zinc-600' : 'text-zinc-200')}>
			<SourceIcon role={role} className="h-4 w-4 shrink-0" />
			{warning ? (
				<small className="min-w-0 truncate text-[11px] font-medium">{sourceNoteLabel(note)}</small>
			) : (
				note !== 'not_selected' && <SegmentMeter level={level} className={cn('shrink-0', note === 'waiting' && 'opacity-45')} />
			)}
			<span className="sr-only">{label}</span>
		</span>
	)
}

/**
 * The floating pill shown while recording with the main window hidden: one meter per source, the
 * clock, Pause, Stop, and X. Rust creates, shows and hides the window; this only draws what the recorder
 * reports. It never takes focus, so nothing here is focused on mount.
 */
export default function RecordingIndicatorWindow() {
	// This window cannot read the settings store, and must never write the locale: it lives in
	// `localStorage`, which every window shares, so a wrong guess here would change the whole app's
	// language. The main window keeps it current; like the dictation indicator, this one only reads it.
	const direction = getTextDirection(getLocale())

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
				const sinceStart = Number.isNaN(startedAt) ? 0 : Math.max(0, Date.now() - startedAt)
				setClock(initial.elapsedMs ?? sinceStart, initial.state === 'recording' && !initial.paused)
				setState((previous) => ({
					...previous,
					sessionId: initial.sessionId ?? null,
					sources: initial.sources ?? [],
					saving: initial.state === 'finishing',
					paused: initial.paused === true,
					pausedMs: initial.pausedMs ?? 0,
				}))
			})
			.catch(console.error)
		const unlisten = listenRecorder({
			onStatus: (event) => {
				setClock(Math.max(0, event.elapsedMs), !event.paused)
				// A new session starts clean: last recording's warnings are not this one's.
				setState((previous) => ({
					sessionId: event.sessionId,
					sources: event.sources,
					problems: previous.sessionId === event.sessionId ? previous.problems : {},
					saving: false,
					paused: event.paused === true,
					pausedMs: event.pausedMs ?? 0,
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
	const paused = state.paused && !state.saving
	const pauseLabel = paused ? m.recordingResume() : m.recordingPause()
	const togglePause = () =>
		void (paused ? resumeRecording() : pauseRecording())
			.then((next) => {
				if (next.state !== 'recording') return
				if (next.elapsedMs !== undefined) clockRef.current = { elapsedMs: next.elapsedMs, at: Date.now(), running: !next.paused }
				setState((previous) =>
					previous.sessionId === next.sessionId ? { ...previous, paused: next.paused === true, pausedMs: next.pausedMs ?? 0 } : previous,
				)
			})
			.catch(console.error)
	const warning = notes.find((entry) => isWarning(entry.note))

	return (
		<div className="flex h-screen w-screen items-center justify-center p-2">
			{/*
			 * Fits any window width: the pill fills the window and hides what overflows, the clock, Stop
			 * and X never shrink and come last, and the sources in front of them give way instead.
			 * The order follows the language (Stop and X at the end side); meters and the clock stay LTR.
			 */}
			<div
				role="status"
				aria-label={paused ? m.recordingPaused() : m.recordingInProgress()}
				className={cn(
					'flex h-12 w-full min-w-0 items-center gap-2.5 overflow-hidden rounded-full border bg-zinc-950 ps-3.5 pe-2 text-sm font-medium text-zinc-50 shadow-[0_12px_35px_rgba(0,0,0,0.32),0_2px_8px_rgba(0,0,0,0.22)]',
					warning ? 'border-amber-400/80 ring-2 ring-amber-400/45' : 'border-white/10',
				)}>
				{/* Still between recordings: the window is only hidden, and an endless animation would go on. */}
				{paused ? (
					<Pause aria-hidden className="h-3.5 w-3.5 shrink-0 fill-current text-amber-400" />
				) : (
					<span
						aria-hidden
						className={cn(
							'h-2.5 w-2.5 shrink-0 rounded-full bg-red-500 shadow-[0_0_0_4px_rgba(239,68,68,0.18)]',
							state.sessionId && 'motion-safe:animate-pulse',
						)}
					/>
				)}
				{/* No meters while paused: nothing is being recorded, and the word must not be missed.
				    How long it has lasted reminds of a pause that was forgotten. */}
				<span data-part="sources" className="flex min-w-0 flex-1 items-center gap-2.5 overflow-hidden">
					{paused ? (
						<>
							<span title={pausedInfo(state.sources)} className="min-w-0 truncate text-amber-400">
								{m.recordingPaused()}
							</span>
							<span data-part="paused-for" dir="ltr" className="shrink-0 font-mono text-[13px] tabular-nums text-amber-400">
								{formatElapsed(Math.floor(state.pausedMs / 1000))}
							</span>
						</>
					) : (
						notes.map((entry, index) => (
							<span key={entry.role} className="flex min-w-0 items-center gap-2.5">
								{index > 0 && <span aria-hidden className="h-5 w-px shrink-0 bg-white/12" />}
								<Source role={entry.role} note={entry.note} level={state.saving ? 0 : entry.level} />
							</span>
						))
					)}
				</span>
				<span aria-hidden className="h-5 w-px shrink-0 bg-white/12" />
				<span role="timer" dir="ltr" className={cn('shrink-0 font-mono text-[13px] tabular-nums', paused && 'text-zinc-400')}>
					{formatElapsed(seconds)}
				</span>
				<button
					type="button"
					tabIndex={-1}
					aria-label={pauseLabel}
					title={pauseLabel}
					disabled={state.saving}
					onClick={togglePause}
					className="flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded-full bg-white/12 text-zinc-50 transition-colors duration-150 hover:bg-white/20 disabled:cursor-default disabled:opacity-60">
					{paused ? <Play className="h-3 w-3 fill-current" /> : <Pause className="h-3 w-3 fill-current" />}
				</button>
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
