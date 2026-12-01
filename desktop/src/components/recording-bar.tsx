import { Square } from 'lucide-react'
import { m } from '~/paraglide/messages.js'
import { SegmentMeter, SourceIcon, isWarning, sourceNote, sourceNoteLabel } from '~/components/recording-meter'
import { Spinner } from '~/components/ui/spinner'
import { formatElapsed, sourceLabel } from '~/lib/recording-messages'
import { useRecordingController, useRecordingElapsed, useRecordingLevels, useRecordingState } from '~/providers/recording'

function Meters() {
	const { sources } = useRecordingState()
	const { levels } = useRecordingLevels()
	return (
		<>
			{sources.map((source) => {
				const note = sourceNote(source.role, source)
				const label = note ? `${sourceLabel(source.role)}: ${sourceNoteLabel(note)}` : sourceLabel(source.role)
				return (
					<span
						key={source.role}
						title={label}
						className={
							isWarning(note) ? 'flex items-center gap-1 text-amber-600 dark:text-amber-400' : 'flex items-center gap-1 text-muted-foreground'
						}>
						<SourceIcon role={source.role} className="h-3.5 w-3.5" />
						<SegmentMeter tone="theme" level={isWarning(note) ? 0 : (levels[source.role] ?? 0)} />
						<span className="sr-only">{label}</span>
					</span>
				)
			})}
		</>
	)
}

/**
 * Stop, wherever the user is: shown while a recording is live and the Record panel is not on
 * screen — an open transcript, another tab, the setup page (#1772).
 */
export default function RecordingBar() {
	const controller = useRecordingController()
	const { phase, panelVisible } = useRecordingState()
	const seconds = useRecordingElapsed()
	if (panelVisible || (phase !== 'recording' && phase !== 'saving')) return null
	const saving = phase === 'saving'

	return (
		// Centred on the physical window in every locale, over the title bar's empty drag strip.
		<div className="pointer-events-none fixed inset-x-0 top-2.5 z-40 flex justify-center">
			<div
				role="status"
				aria-label={m.recordingInProgress()}
				className="pointer-events-auto flex h-9 items-center gap-2.5 rounded-full border border-border bg-card/95 ps-3 pe-1 text-[12px] font-medium text-foreground shadow-md backdrop-blur">
				<span aria-hidden className="h-2 w-2 rounded-full bg-red-500 motion-safe:animate-pulse" />
				<span dir="ltr" className="font-mono tabular-nums">
					{formatElapsed(seconds)}
				</span>
				<Meters />
				<button
					type="button"
					onClick={() => void controller.stop()}
					disabled={saving}
					className="flex h-7 cursor-pointer items-center gap-1.5 rounded-full bg-primary px-3 text-primary-foreground transition-colors duration-150 hover:bg-primary/90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/80 disabled:cursor-default disabled:opacity-60">
					{saving ? <Spinner className="h-3 w-3" /> : <Square className="h-2.5 w-2.5 fill-current" />}
					{saving ? m.recordingSaving() : m.stopRecording()}
				</button>
			</div>
		</div>
	)
}
