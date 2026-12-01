import { useCallback, type MutableRefObject } from 'react'
import type { Segment, SpeakerNames } from '~/lib/transcript'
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
}

/**
 * What the user changes on a job after it exists: its lines, title, speaker names, summary and
 * thread. Each change shows at once and is written back to the job's saved project when it has one.
 */
export function useJobEdits({ jobsRef, commit, patch, serializeProjectOperation }: JobEditsDeps) {
	/**
	 * Replace a job's lines after an edit. The write back to the store is fire-and-forget for the same
	 * reason `persist` is: an unwritable file must not cost the user their edit on screen.
	 */
	const setSegments = useCallback(
		(jobId: string, segments: Segment[]) => {
			const job = jobsRef.current.find((candidate) => candidate.id === jobId)
			if (!job || job.segments === segments) return
			commit(jobsRef.current.map((candidate) => (candidate.id === jobId ? { ...candidate, segments } : candidate)))
			if (job.savedPath) void updateTranscriptSegments(job.savedPath, segments)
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
		[jobsRef, patch, serializeProjectOperation],
	)

	const previewJobName = useCallback((jobId: string, name: string) => patch(jobId, { name }), [patch])

	/** Same fire-and-forget write-back as the segment edits: the screen must not wait on the disk. */
	const setJobSummary = useCallback(
		(jobId: string, summary: string) => {
			const job = jobsRef.current.find((candidate) => candidate.id === jobId)
			if (!job || job.summary === summary) return
			commit(jobsRef.current.map((candidate) => (candidate.id === jobId ? { ...candidate, summary } : candidate)))
			if (job.savedPath) void updateTranscriptSummary(job.savedPath, summary)
		},
		[commit, jobsRef],
	)

	const setJobThread = useCallback(
		(jobId: string, thread: AiThreadEntry[]) => {
			const job = jobsRef.current.find((candidate) => candidate.id === jobId)
			if (!job) return
			commit(jobsRef.current.map((candidate) => (candidate.id === jobId ? { ...candidate, thread } : candidate)))
			if (job.savedPath) void updateTranscriptThread(job.savedPath, thread)
		},
		[commit, jobsRef],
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
			if (job.savedPath) void updateTranscriptSpeakerNames(job.savedPath, speakerNames)
		},
		[commit, jobsRef],
	)

	return { setSegments, renameJob, previewJobName, setJobSummary, setJobThread, setSpeakerName }
}
