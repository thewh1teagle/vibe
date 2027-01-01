import { useCallback, useRef, type MutableRefObject } from 'react'
import { toast } from 'sonner'
import type { AutoExportResult } from '~/lib/auto-export'
import { addSummaryToExport } from '~/lib/auto-export-run'
import { m } from '~/paraglide/messages.js'
import type { Preference } from '~/providers/preference'
import type { Job } from './queue-types'

interface SummaryExportDeps {
	jobsRef: MutableRefObject<Job[]>
	preferenceRef: MutableRefObject<Preference>
}

/** A transcript is exported the moment it is done; its summary, which comes later, joins the same files here. */
export function useSummaryExport({ jobsRef, preferenceRef }: SummaryExportDeps) {
	/** Each job's export, and any rewrite after it: a summary can arrive before the files are written. */
	const exportsRef = useRef<Map<string, Promise<AutoExportResult | null>>>(new Map())

	const trackExport = useCallback((jobId: string, exporting: Promise<AutoExportResult | null>) => void exportsRef.current.set(jobId, exporting), [])

	/** Call once the job has its new summary. */
	const exportSummary = useCallback(
		(jobId: string) => {
			const { autoExport } = preferenceRef.current
			const exporting = exportsRef.current.get(jobId)
			if (!autoExport.enabled || !autoExport.summary || !exporting) return
			const live = () => jobsRef.current.find((candidate) => candidate.id === jobId)
			// The job can leave the session while its files are still being written.
			const atCall = live()
			const rewritten = exporting.then(async (result) => {
				const job = live() ?? atCall
				if (!job || !result) return result
				await addSummaryToExport(job, result, preferenceRef.current).catch((error) => {
					console.error('adding the summary to the exported files failed:', error)
					toast.error(m.autoExportRowFailed({ detail: String(error) }), { description: job.name, position: 'bottom-center' })
				})
				return result
			})
			exportsRef.current.set(jobId, rewritten)
		},
		[jobsRef, preferenceRef],
	)

	return { trackExport, exportSummary }
}
