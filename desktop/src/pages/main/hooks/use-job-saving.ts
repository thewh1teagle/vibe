import { useCallback, type MutableRefObject } from 'react'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import {
	notifyTranscriptsChanged,
	renameTranscript,
	saveTranscript,
	updateTranscriptText,
	type SaveTranscriptResult,
	type TranscriptEntry,
} from '~/lib/transcripts-store'
import type { Preference } from '~/providers/preference'
import type { Job } from './queue-types'

/** Re-read the live title after every rename so slow disk I/O can never restore a stale draft. */
export async function reconcileProjectName(
	initialName: string,
	saved: SaveTranscriptResult,
	latestName: () => string | undefined,
	rename: (path: string, name: string) => Promise<TranscriptEntry | null> = renameTranscript,
	onRenamed?: (saved: SaveTranscriptResult) => void,
) {
	let current = saved
	let appliedName = initialName
	for (;;) {
		const desiredName = latestName()
		if (!desiredName || desiredName === appliedName) return current
		const renamed = await rename(current.recordPath, desiredName)
		if (!renamed) return current
		current = { recordPath: renamed.path, mediaPath: renamed.mediaPath ?? current.mediaPath }
		appliedName = desiredName
		onRenamed?.(current)
	}
}

interface JobSavingDeps {
	jobsRef: MutableRefObject<Job[]>
	preferenceRef: MutableRefObject<Preference>
	patch: (id: string, changes: Partial<Job>) => void
	/** Runs one write per job at a time, so a rename and a save can never cross. */
	serializeProjectOperation: <T>(jobId: string, operation: () => Promise<T>) => Promise<T>
}

/**
 * Writing a job's transcript into the projects folder. It never delays or breaks the queue, but a
 * failed write is marked on the job (`saveFailed`): the text then exists only in this window.
 */
export function useJobSaving({ jobsRef, preferenceRef, patch, serializeProjectOperation }: JobSavingDeps) {
	/** Save a job's lines as they are now: over its own project when it has one, else as a new one. */
	const saveJob = useCallback(
		(jobId: string) => {
			const live = () => jobsRef.current.find((candidate) => candidate.id === jobId)
			// Closing the session while an earlier write is still going must not cost this one.
			const atCall = live()
			return serializeProjectOperation(jobId, async () => {
				const job = live() ?? atCall
				if (!job) return
				if (job.segments.length === 0) {
					// Every line was deleted since the save failed: nothing is left to lose.
					if (job.saveFailed) patch(jobId, { saveFailed: undefined })
					return
				}
				if (job.savedPath && (await updateTranscriptText(job.savedPath, job.segments, job.summary))) {
					patch(jobId, { saveFailed: undefined })
					notifyTranscriptsChanged()
					return
				}
				const { modelPath, modelOptions } = job.options ?? preferenceRef.current
				const saved = await saveTranscript({
					name: job.name,
					sourcePath: job.path,
					projectsPath: preferenceRef.current.projectsPath,
					// Media that already sits in a project stays there.
					moveSourceMedia: !job.savedPath && (job.source === 'record' || job.source === 'url'),
					segments: job.segments,
					language: modelOptions.lang,
					modelPath,
					speakerNames: job.speakerNames,
					summary: job.summary,
					thread: job.thread,
				})
				if (!saved) {
					patch(jobId, { saveFailed: true })
					// One toast for a whole batch; each file also says it in the list and above its text.
					toast.error(m.transcriptNotSaved(), { id: 'transcript-not-saved', description: job.name, position: 'bottom-center' })
					return
				}
				// Vibe-owned staging media may be gone now; switch playback to the durable project copy
				// immediately, before any slower title reconciliation.
				const apply = (step: SaveTranscriptResult) => patch(jobId, { savedPath: step.recordPath, path: step.mediaPath, saveFailed: undefined })
				apply(saved)
				await reconcileProjectName(job.name, saved, () => live()?.name, renameTranscript, apply)
				notifyTranscriptsChanged()
			})
		},
		[jobsRef, patch, preferenceRef, serializeProjectOperation],
	)

	/** Auto-save after a run. A project that already exists is always kept up to date. */
	const autoSaveJob = useCallback(
		(jobId: string) => {
			const job = jobsRef.current.find((candidate) => candidate.id === jobId)
			if (job?.savedPath || preferenceRef.current.saveTranscripts) void saveJob(jobId)
		},
		[jobsRef, preferenceRef, saveJob],
	)

	return { saveJob, autoSaveJob }
}
