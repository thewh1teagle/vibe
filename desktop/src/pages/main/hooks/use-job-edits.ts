import { useCallback, type MutableRefObject } from 'react'
import type { Segment, SpeakerMerges, SpeakerNames } from '~/lib/transcript'
import {
	notifyTranscriptsChanged,
	renameTranscript,
	updateTranscriptSegments,
	updateTranscriptSpeakerNames,
	updateTranscriptSummary,
	updateTranscriptThread,
	type AiThreadEntry,
} from '~/lib/transcripts-store'
import type { Job } from './queue-types'

interface JobEditsDeps {
	jobsRef: MutableRefObject<Job[]>
	commit: (next: Job[]) => void
	patch: (id: string, changes: Partial<Job>) => void
	/** Runs one write per job at a time, so a rename and a save can never cross. */
	serializeProjectOperation: <T>(jobId: string, operation: () => Promise<T>) => Promise<T>
	/** The job has a new summary. */
	onSummary?: (jobId: string) => void
}

/**
 * What the user changes on a job after it exists: its lines, title, speaker names, summary and
 * thread. Each change shows at once and is written back to the job's saved project when it has one.
 */
export function useJobEdits({ jobsRef, commit, patch, serializeProjectOperation, onSummary }: JobEditsDeps) {
	/**
	 * Writes one change to the job's saved project, after any write or rename already under way: each
	 * one rewrites the whole file, so two at once could leave the older text on disk. A project still
	 * being created has no path yet; the change then follows once it has.
	 */
	const save = useCallback(
		(job: Job, write: (path: string) => Promise<boolean>) => {
			void serializeProjectOperation(job.id, async () => {
				const path = jobsRef.current.find((candidate) => candidate.id === job.id)?.savedPath ?? job.savedPath
				if (path) await write(path)
			})
		},
		[jobsRef, serializeProjectOperation],
	)

	/**
	 * Replace a job's lines after an edit. The write back to the store is fire-and-forget for the same
	 * reason `persist` is: an unwritable file must not cost the user their edit on screen.
	 */
	const setSegments = useCallback(
		(jobId: string, segments: Segment[], speakerNames?: SpeakerNames, merged?: SpeakerMerges) => {
			const job = jobsRef.current.find((candidate) => candidate.id === jobId)
			if (!job || job.segments === segments) return
			const changes = (candidate: Job): Partial<Job> => ({
				segments,
				edited: true,
				...(speakerNames ? { speakerNames, resume: candidate.resume && { ...candidate.resume, merged } } : {}),
			})
			commit(jobsRef.current.map((candidate) => (candidate.id === jobId ? { ...candidate, ...changes(candidate) } : candidate)))
			save(job, (path) => (speakerNames ? updateTranscriptSegments(path, segments, speakerNames, merged) : updateTranscriptSegments(path, segments)))
		},
		[commit, jobsRef, save],
	)

	/** Re-transcribing uses the project's own media: a job on it must find it in the renamed folder. */
	const followMove = useCallback(
		(from: string, to: string, except?: string) => {
			const folder = (path: string) => path.slice(0, Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\')) + 1)
			const [before, after] = [folder(from), folder(to)]
			if (before === after) return
			const moved = (job: Job) => job.id !== except && job.path.startsWith(before)
			if (!jobsRef.current.some(moved)) return
			commit(jobsRef.current.map((job) => (moved(job) ? { ...job, path: after + job.path.slice(before.length) } : job)))
		},
		[commit, jobsRef],
	)

	const renameJob = useCallback(
		async (jobId: string, name: string) => {
			const next = name.trim()
			if (!next) return false
			return serializeProjectOperation(jobId, async () => {
				const job = jobsRef.current.find((candidate) => candidate.id === jobId)
				if (!job) return false
				if (!job.savedPath) {
					patch(jobId, { name: next })
					return true
				}
				const renamed = await renameTranscript(job.savedPath, next)
				if (!renamed) return false
				followMove(job.savedPath, renamed.path, jobId)
				const latest = jobsRef.current.find((candidate) => candidate.id === jobId)
				patch(jobId, {
					...(latest?.name === job.name || latest?.name === next ? { name: next } : {}),
					savedPath: renamed.path,
					path: renamed.mediaPath ?? job.path,
				})
				notifyTranscriptsChanged()
				return true
			})
		},
		[followMove, jobsRef, patch, serializeProjectOperation],
	)

	const renameProject = useCallback(
		async (savedPath: string, name: string) => {
			const job = jobsRef.current.find((candidate) => candidate.savedPath === savedPath)
			if (job) return renameJob(job.id, name)
			const renamed = await renameTranscript(savedPath, name)
			if (renamed) followMove(savedPath, renamed.path)
			return renamed !== null
		},
		[followMove, jobsRef, renameJob],
	)

	const previewJobName = useCallback((jobId: string, name: string) => patch(jobId, { name }), [patch])

	/** Same fire-and-forget write-back as the segment edits: the screen must not wait on the disk. */
	const setJobSummary = useCallback(
		(jobId: string, summary: string) => {
			const job = jobsRef.current.find((candidate) => candidate.id === jobId)
			if (!job || job.summary === summary) return
			commit(jobsRef.current.map((candidate) => (candidate.id === jobId ? { ...candidate, summary } : candidate)))
			save(job, (path) => updateTranscriptSummary(path, summary))
			onSummary?.(jobId)
		},
		[commit, jobsRef, onSummary, save],
	)

	const setJobThread = useCallback(
		(jobId: string, thread: AiThreadEntry[]) => {
			const job = jobsRef.current.find((candidate) => candidate.id === jobId)
			if (!job) return
			commit(jobsRef.current.map((candidate) => (candidate.id === jobId ? { ...candidate, thread } : candidate)))
			save(job, (path) => updateTranscriptThread(path, thread))
		},
		[commit, jobsRef, save],
	)

	const setSpeakerName = useCallback(
		(jobId: string, speaker: number, name: string) => {
			const job = jobsRef.current.find((candidate) => candidate.id === jobId)
			if (!job) return
			const next = name.trim()
			const speakerNames: SpeakerNames = { ...job.speakerNames }
			if (next) speakerNames[speaker] = next
			else delete speakerNames[speaker]
			if ((job.speakerNames?.[speaker] ?? '') === next) return
			commit(jobsRef.current.map((candidate) => (candidate.id === jobId ? { ...candidate, speakerNames } : candidate)))
			save(job, (path) => updateTranscriptSpeakerNames(path, speakerNames))
		},
		[commit, jobsRef, save],
	)

	return { setSegments, renameJob, renameProject, previewJobName, setJobSummary, setJobThread, setSpeakerName }
}
