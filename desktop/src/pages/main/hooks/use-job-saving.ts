import { useCallback, useRef, type MutableRefObject } from 'react'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import {
	notifyTranscriptsChanged,
	removeStagedMedia,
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
	/** Each running job's `partial`, also once its session is closed: the last save must find that project. */
	const partials = useRef(new Map<string, SaveTranscriptResult>())

	/** Save a job's lines as they are now: over its own project when it has one, else as a new one. */
	const saveJob = useCallback(
		(jobId: string) => {
			const live = () => jobsRef.current.find((candidate) => candidate.id === jobId)
			// Closing the session while an earlier write is still going must not cost this one.
			const atCall = live()
			/** The job is this project now, under the title it has by then. */
			const publish = async (job: Job, saved: SaveTranscriptResult) => {
				// Vibe-owned staging media may be gone now; switch playback to the durable project copy
				// immediately, before any slower title reconciliation.
				const apply = (step: SaveTranscriptResult) =>
					patch(jobId, { savedPath: step.recordPath, path: step.mediaPath, partial: undefined, saveFailed: undefined })
				partials.current.delete(jobId)
				apply(saved)
				await reconcileProjectName(job.name, saved, () => live()?.name, renameTranscript, apply)
				notifyTranscriptsChanged()
			}
			return serializeProjectOperation(jobId, async () => {
				const job = live() ?? atCall
				if (!job) return
				if (job.segments.length === 0) {
					// Every line was deleted since the save failed: nothing is left to lose.
					if (job.saveFailed) patch(jobId, { saveFailed: undefined })
					return
				}
				// While it runs, only what its checkpoint covers is saved: the run would write the rest again.
				const running = job.status === 'running'
				const segments = running ? job.segments.slice(0, job.resume?.lines) : job.segments
				const text = { segments, summary: job.summary, resume: job.resume, edited: job.resume && job.edited }
				if (job.savedPath && (await updateTranscriptText(job.savedPath, text))) {
					patch(jobId, { saveFailed: undefined })
					notifyTranscriptsChanged()
					return
				}
				const staged = !job.savedPath && (job.source === 'record' || job.source === 'url')
				const names = { speakerNames: job.speakerNames, thread: job.thread }
				const partial = job.partial ?? partials.current.get(jobId)
				if (partial && (await updateTranscriptText(partial.recordPath, { ...text, ...names }))) {
					if (running) return
					// From here on it is a project like any other, as if it had been saved only now.
					const finished = await renameTranscript(partial.recordPath, job.name, new Date())
					const project = finished ? { recordPath: finished.path, mediaPath: finished.mediaPath ?? partial.mediaPath } : partial
					await publish(job, project)
					if (staged) await removeStagedMedia(job.path)
					return
				}
				const { modelPath, modelOptions } = job.options ?? preferenceRef.current
				const saved = await saveTranscript({
					name: job.name,
					sourcePath: job.path,
					projectsPath: preferenceRef.current.projectsPath,
					// Media that already sits in a project stays there.
					moveSourceMedia: staged,
					...(running ? { sourceInUse: true } : {}),
					...text,
					language: modelOptions.lang,
					modelPath,
					...names,
				})
				if (running) {
					// Nothing on screen changes while it runs: the player stays on the file it plays. If this
					// failed, the save at the end says so, should it fail as well.
					if (saved) {
						partials.current.set(jobId, saved)
						patch(jobId, { partial: saved })
					}
					return
				}
				if (!saved) {
					patch(jobId, { saveFailed: true })
					// One toast for a whole batch; each file also says it in the list and above its text.
					toast.error(m.transcriptNotSaved(), { id: 'transcript-not-saved', description: job.name, position: 'bottom-center' })
					return
				}
				await publish(job, saved)
			})
		},
		[jobsRef, patch, preferenceRef, serializeProjectOperation],
	)

	/** Auto-save after a run. A project that already exists is always kept up to date. */
	const autoSaveJob = useCallback(
		(jobId: string) => {
			const job = jobsRef.current.find((candidate) => candidate.id === jobId)
			if (job?.savedPath || job?.partial || preferenceRef.current.saveTranscripts) void saveJob(jobId)
		},
		[jobsRef, preferenceRef, saveJob],
	)

	return { saveJob, autoSaveJob }
}
