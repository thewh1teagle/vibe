import { Check, CircleAlert } from 'lucide-react'
import { m } from '~/paraglide/messages.js'
import { getTextDirection } from '~/paraglide/runtime.js'
import { Spinner } from '~/components/ui/spinner'
import { timeLeftLabel } from '../hooks/use-time-left'
import { useSession } from '../session'
import { isPreparing } from './preparing-state'

/**
 * The way back to the queue while the user is on home or reads a saved transcript. Narrow enough to
 * sit beside the centred recording bar in the smallest window.
 */
export default function RunChip() {
	const { queue, timeLeft } = useSession()
	const job = queue.background
	if (!job) return null

	const waiting = queue.running && job.status !== 'running'
	const unsaved = job.saveFailed && job.status !== 'running'
	const failed = Boolean(queue.pause) || job.status === 'error' || unsaved
	const status = queue.batch
		? m.batchProgress({ done: String(queue.batch.done), total: String(queue.batch.total) })
		: queue.pause
			? queue.pause.reason === 'disk_full'
				? m.queueDiskFullTitle()
				: m.queueBusyTitle()
			: job.status === 'running'
				? // The spinner says it is being prepared; the name needs the room.
					isPreparing(job)
					? null
					: `${Math.round(job.progress)}%`
				: unsaved
					? m.transcriptNotSaved()
					: job.status === 'error'
						? m.error()
						: job.status === 'queued'
							? m.queued()
							: null

	// The chip has no room for it, so the time left is in its tooltip; in a batch it would be one file's, not the run's.
	const left = !queue.batch && timeLeft !== null ? timeLeftLabel(timeLeft) : null

	return (
		<button
			type="button"
			dir={getTextDirection()}
			onClick={queue.showRun}
			title={[job.name, status, left].filter(Boolean).join(' · ')}
			className="flex h-8 max-w-[200px] min-w-0 cursor-pointer items-center gap-2 rounded-full border border-border bg-card/95 px-3 text-[12px] font-medium text-foreground transition-colors duration-150 hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/80">
			{failed ? (
				<CircleAlert aria-hidden className="h-3.5 w-3.5 shrink-0 text-destructive" />
			) : job.status === 'running' || waiting ? (
				<Spinner className="h-3.5 w-3.5 shrink-0" />
			) : (
				<Check aria-hidden className="h-3.5 w-3.5 shrink-0 text-success" strokeWidth={2.4} />
			)}
			<bdi className="min-w-0 truncate">{job.name}</bdi>
			{status && <span className="max-w-[60%] shrink-0 truncate text-muted-foreground tabular-nums">{status}</span>}
		</button>
	)
}
