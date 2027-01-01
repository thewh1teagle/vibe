import { Pause, Play, Square } from 'lucide-react'
import { m } from '~/paraglide/messages.js'
import { LevelBar, SourceIcon, isWarning, sourceNote, sourceNoteLabel } from '~/components/recording-meter'
import { Button } from '~/components/ui/button'
import { Spinner } from '~/components/ui/spinner'
import { formatElapsed, pausedInfo, sourceLabel } from '~/lib/recording-messages'
import type { RecordingSource } from '~/lib/recording-controller'
import { cn } from '~/lib/style'
import { useRecordingController, useRecordingElapsed, useRecordingLevels, useRecordingState } from '~/providers/recording'

function SourceRow({ source, still }: { source: RecordingSource; still: boolean }) {
	const { levels } = useRecordingLevels()
	const found = sourceNote(source.role, source)
	// "Waiting for sound" is not true while paused; a failure still is.
	const note = still && !isWarning(found) ? null : found
	return (
		<div className="flex items-center gap-3">
			<SourceIcon role={source.role} className="h-4 w-4 shrink-0 text-muted-foreground" />
			<div className="min-w-0 flex-1">
				<p className="text-[13px] font-medium leading-5 text-foreground">{sourceLabel(source.role)}</p>
				<p className="truncate text-[11px] leading-4 text-muted-foreground">
					<bdi>{source.name}</bdi>
					{note && (
						<span className={cn('ms-1.5', isWarning(note) ? 'font-medium text-amber-600 dark:text-amber-400' : '')}>· {sourceNoteLabel(note)}</span>
					)}
				</p>
			</div>
			<LevelBar level={still || isWarning(note) ? 0 : (levels[source.role] ?? 0)} className="w-28 shrink-0 sm:w-40" />
		</div>
	)
}

/** The Record panel while a recording is live: the clock, one row per source, Pause and Stop. */
export default function RecordLive() {
	const controller = useRecordingController()
	const { phase, sources, paused: isPaused } = useRecordingState()
	const seconds = useRecordingElapsed()
	const saving = phase === 'saving'
	const paused = isPaused && !saving

	return (
		<div className="flex w-full flex-col items-center gap-4 py-4">
			<div className="flex flex-col items-center gap-1">
				<span
					dir="ltr"
					role="timer"
					className={cn('font-mono text-3xl tracking-tight tabular-nums transition-colors duration-150', paused && 'text-muted-foreground')}>
					{formatElapsed(seconds)}
				</span>
				{/* Always there, so that nothing moves under the pointer when it fills in. */}
				<span role="status" className="flex h-5 items-center gap-1.5 text-[13px] font-semibold text-amber-600 dark:text-amber-400">
					{paused && (
						<>
							<Pause aria-hidden className="h-3.5 w-3.5 fill-current" />
							{m.recordingPaused()}
						</>
					)}
				</span>
			</div>
			<div className="flex w-full flex-col gap-2.5">
				{sources.map((source) => (
					<SourceRow key={source.role} source={source} still={saving || paused} />
				))}
			</div>
			<div className="flex w-full gap-2">
				{!saving && (
					<Button variant="outline" onClick={() => void controller.setPaused(!paused)} className="h-10 min-w-0 flex-1 rounded-xl px-3">
						{paused ? <Play className="h-3.5 w-3.5 fill-current" /> : <Pause className="h-3.5 w-3.5 fill-current" />}
						<span className="truncate">{paused ? m.recordingResume() : m.recordingPause()}</span>
					</Button>
				)}
				<Button onClick={() => void controller.stop()} disabled={saving} className="h-10 min-w-0 flex-1 rounded-xl px-3" aria-busy={saving}>
					{saving ? <Spinner className="h-3.5 w-3.5" /> : <Square className="h-3.5 w-3.5 fill-current" />}
					<span className="truncate">{saving ? m.recordingSaving() : m.stopRecording()}</span>
				</Button>
			</div>
			{/* Keeps its place while recording: the button must not move away between two presses. */}
			<p aria-hidden={!paused} className={cn('-mt-1 text-balance text-center text-[12px] leading-4 text-muted-foreground', !paused && 'invisible')}>
				{pausedInfo(sources)}
			</p>
		</div>
	)
}
