import { Square } from 'lucide-react'
import { m } from '~/paraglide/messages.js'
import { LevelBar, SourceIcon, isWarning, sourceNote, sourceNoteLabel } from '~/components/recording-meter'
import { Button } from '~/components/ui/button'
import { Spinner } from '~/components/ui/spinner'
import { formatElapsed, sourceLabel } from '~/lib/recording-messages'
import type { RecordingSource } from '~/lib/recording-controller'
import { cn } from '~/lib/style'
import { useRecordingController, useRecordingElapsed, useRecordingLevels, useRecordingState } from '~/providers/recording'

function SourceRow({ source, saving }: { source: RecordingSource; saving: boolean }) {
	const { levels } = useRecordingLevels()
	const note = sourceNote(source.role, source)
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
			<LevelBar level={saving || isWarning(note) ? 0 : (levels[source.role] ?? 0)} className="w-28 shrink-0 sm:w-40" />
		</div>
	)
}

/** The Record panel while a recording is live: the clock, one row per source, and Stop. */
export default function RecordLive() {
	const controller = useRecordingController()
	const { phase, sources } = useRecordingState()
	const seconds = useRecordingElapsed()
	const saving = phase === 'saving'

	return (
		<div className="flex w-full flex-col items-center gap-4 py-4">
			<span dir="ltr" role="timer" className="font-mono text-3xl tracking-tight tabular-nums">
				{formatElapsed(seconds)}
			</span>
			<div className="flex w-full flex-col gap-2.5">
				{sources.map((source) => (
					<SourceRow key={source.role} source={source} saving={saving} />
				))}
			</div>
			<Button onClick={() => void controller.stop()} disabled={saving} className="h-10 w-full rounded-xl" aria-busy={saving}>
				{saving ? <Spinner className="h-3.5 w-3.5" /> : <Square className="h-3.5 w-3.5 fill-current" />}
				{saving ? m.recordingSaving() : m.stopRecording()}
			</Button>
		</div>
	)
}
