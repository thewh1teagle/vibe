import { Bot, CircleAlert, RotateCw } from 'lucide-react'
import { useState } from 'react'
import { m } from '~/paraglide/messages.js'
import { Button } from '~/components/ui/button'
import { openSettingsSection } from '~/lib/app'
import type { Job } from '../hooks/use-transcribe-queue'
import { useSession } from '../session'

/** Asks the toolbar to open its export dialog for the selected file. */
export const OPEN_EXPORT_EVENT = 'vibe:open-export'

/** Above the text of a file that failed or was cancelled: what happened, and the way to run it again. */
export function StoppedNotice({ job, dir, canRetry }: { job: Job; dir: 'ltr' | 'rtl'; canRetry: boolean }) {
	const { queue, summaries } = useSession()
	const failed = job.status === 'error'
	if (!failed && !(job.status === 'cancelled' && canRetry)) return null

	return (
		<div dir={dir} className="mb-8 space-y-3">
			<p className={failed ? 'text-sm break-words text-destructive' : 'text-sm text-muted-foreground'}>{failed ? job.error : m.cancelled()}</p>
			<div className="flex flex-wrap gap-2">
				{canRetry && (
					// While a cancel winds down, the run would sweep this file up with the others; and a summary
					// still being written describes the text a retry replaces.
					<Button
						size="sm"
						variant="secondary"
						className="rounded-full"
						disabled={queue.isAborting || Boolean(summaries.pending[job.id])}
						onClick={() => queue.retryJob(job.id)}>
						<RotateCw className="h-3.5 w-3.5" />
						{m.downloadRetry()}
					</Button>
				)}
				{job.outOfMemory && (
					<Button size="sm" variant="ghost" className="rounded-full" onClick={() => openSettingsSection('models')}>
						<Bot className="h-3.5 w-3.5" />
						{m.selectModel()}
					</Button>
				)}
			</div>
		</div>
	)
}

/** The transcript exists only in this window: saving it failed. Stays until it is saved. */
export function UnsavedBanner({ job }: { job: Job | null }) {
	const { queue } = useSession()
	const [saving, setSaving] = useState(false)
	if (!job?.saveFailed || job.status === 'running') return null

	async function save(jobId: string) {
		setSaving(true)
		await queue.saveJob(jobId).finally(() => setSaving(false))
	}

	return (
		<div role="alert" className="mx-4 mt-3 flex items-center gap-3 rounded-xl border border-destructive/35 bg-destructive/10 px-3.5 py-3 text-[12px]">
			<CircleAlert aria-hidden className="h-4 w-4 shrink-0 text-destructive" />
			<div className="min-w-0 flex-1">
				<p className="font-medium text-foreground">{m.transcriptNotSaved()}</p>
				<p className="mt-0.5 text-muted-foreground">{m.transcriptNotSavedInfo()}</p>
			</div>
			<Button size="sm" variant="ghost" className="shrink-0 rounded-full" onClick={() => window.dispatchEvent(new Event(OPEN_EXPORT_EVENT))}>
				{m.exportDialogTitle()}
			</Button>
			<Button size="sm" className="shrink-0 rounded-full" disabled={saving} onClick={() => void save(job.id)}>
				{m.downloadRetry()}
			</Button>
		</div>
	)
}
