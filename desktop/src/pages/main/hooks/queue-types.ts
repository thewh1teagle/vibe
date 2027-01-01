import type { AutoExportResult } from '~/lib/auto-export'
import type { Segment, SpeakerMerges, SpeakerNames } from '~/lib/transcript'
import type { AiThreadEntry, ResumePoint, SaveTranscriptResult, TranscriptRecord } from '~/lib/transcripts-store'
import type { NamedPath, ProjectSource } from '~/lib/types'
import type { Preference } from '~/providers/preference'

/** The shapes the transcription queue shares with everything that renders or drives it. */

export type JobStatus = 'queued' | 'running' | 'done' | 'error' | 'cancelled'
/** What the engine reports doing before the first word arrives. */
export type JobStage = 'preparing' | 'speakers' | 'transcribing'

/** One transcription input. `projectName` re-runs an existing project under the title it already has. */
export interface EnqueueItem extends NamedPath {
	/** Title of the project this input came from; used verbatim, without a source prefix. */
	projectName?: string
}

/** The choices a file is transcribed with, as they were when it joined the queue. */
export type JobOptions = Pick<Preference, 'modelPath' | 'modelOptions' | 'diarizeEnabled' | 'stableTimestampsEnabled'>

export interface Job {
	id: string
	name: string
	path: string
	/** Origin of this newly created project. */
	source?: ProjectSource
	status: JobStatus
	/** 0..100, only meaningful while running */
	progress: number
	/** The step before the first word, while running; there is no percentage for it. */
	stage?: JobStage
	segments: Segment[]
	/** Set when the job joins the queue, so a later change for another file leaves this one alone. */
	options?: JobOptions
	error?: string
	/** It failed for lack of memory, so a smaller model is the way on. */
	outOfMemory?: boolean
	/** Its text could not be written to disk, so this window holds the only copy. */
	saveFailed?: boolean
	/** wall clock seconds the transcription took */
	seconds?: number
	/** path of the .vibe.json this job was saved to / loaded from, when persisted */
	savedPath?: string
	/** true when the job was loaded from the store rather than transcribed in this session */
	hydrated?: boolean
	/** Open only to be read: not one of the queue's files, until the user asks to transcribe it. */
	opened?: boolean
	/** Last AI summary of this transcript, when one was made. */
	summary?: string
	/** Where the run goes on from, while the file is not finished. */
	resume?: ResumePoint
	/** The user changed lines since the last run wrote them. */
	edited?: boolean
	/** The next run ignores `resume`: the user asked for that, or it could not be continued. */
	startOver?: boolean
	/** The project a running file is written to now and then. It becomes `savedPath` once the run is over, and nothing shows it before. */
	partial?: SaveTranscriptResult
	/** Counts how often a run replaced the text, so a summary of the old text can be told apart. */
	textRun?: number
	/** Questions asked about this transcript and their answers, oldest first. */
	thread?: AiThreadEntry[]
	/** Names the user gave the diarized speakers, by zero-based speaker index. */
	speakerNames?: SpeakerNames
	/** What auto-export did with this transcript, when it ran. */
	exported?: AutoExportResult
}

/** A run of two or more files: what batch users watch instead of the transcripts. */
export interface BatchProgress {
	total: number
	done: number
	startedAt: number
	/** Seconds per finished file so far, for the time estimate; null until one finished. */
	secondsPerFile: number | null
}

export interface BatchSummary {
	total: number
	seconds: number
	exported: number
	skipped: number
	fallback: number
	failed: number
	/** The one folder everything went to, when there is one. */
	folder: string | null
	/** Jobs whose export did not go as planned, for "Show details". */
	exceptions: { name: string; detail: string }[]
}

export interface TranscribeQueue {
	jobs: Job[]
	/** The queue's own files: every job except transcripts opened only to be read. */
	files: Job[]
	activeId: string | null
	selectedId: string | null
	selectedJob: Job | null
	running: boolean
	isAborting: boolean
	hasResults: boolean
	selectJob: (id: string) => void
	/**
	 * The queue's job to go back to while the user is elsewhere (home, or reading a saved transcript):
	 * null when they are looking at the queue, or when it holds nothing they have not seen.
	 */
	background: Job | null
	/** Go back to the queue, at the file it is working on. */
	showRun: () => void
	/** Take a file that is still waiting out of the queue. One that already has text stays, as cancelled. */
	removeJob: (jobId: string) => void
	enqueue: (files: EnqueueItem[]) => void
	/** Transcribe the media already attached to a hydrated project with no transcript. */
	transcribeJob: (jobId: string) => void
	/** Run a failed or cancelled file again, from where it stopped when it can be. Continues a paused run. */
	retryJob: (jobId: string, options?: { startOver: boolean }) => void
	/** Write a transcript to the projects folder again after saving it failed. */
	saveJob: (jobId: string) => Promise<void>
	/**
	 * Open a transcript loaded from the store, shown as a finished job. It replaces the session, or
	 * joins it while the queue still has work or unseen results.
	 * `audioPath` is the media copy kept in the project folder, when it still has one; it becomes the
	 * job's path so the player keeps working after the original file moved away.
	 */
	hydrate: (record: TranscriptRecord, savedPath: string, audioPath?: string | null, source?: ProjectSource) => string
	/**
	 * Replace a job's lines after an inline edit or a speaker change, and the speaker names with them when
	 * given. `merged` is which speakers were merged, for the lines still to come when the file is not finished.
	 * Persists to the saved file when it has one.
	 */
	setSegments: (jobId: string, segments: Segment[], speakerNames?: SpeakerNames, merged?: SpeakerMerges) => void
	/** Rename the visible project and its persisted record, when one exists. */
	renameJob: (jobId: string, name: string) => Promise<boolean>
	/** Rename a saved project, open or not. Files waiting to run on media inside it follow the move. */
	renameProject: (savedPath: string, name: string) => Promise<boolean>
	/** Update the visible title while the inline rename editor is open. */
	previewJobName: (jobId: string, name: string) => void
	/** Attach an AI summary to a job. Persists to the job's saved file when it has one. */
	setJobSummary: (jobId: string, summary: string) => void
	/** Replace the question-and-answer thread of a job. Persists like the summary. */
	setJobThread: (jobId: string, thread: AiThreadEntry[]) => void
	/** Name one diarized speaker; an empty name restores "Speaker N". Persists like the segment edits. */
	setSpeakerName: (jobId: string, speaker: number, name: string) => void
	cancelCurrent: () => void
	cancelAll: () => void
	/** Show home. The queue keeps running; only a finished one the user has seen is cleared. */
	reset: () => void
	/** Whether `reset` leaves the files where they are: the queue has work, or results nobody has looked at. */
	keepsJobs: () => boolean
	/** Progress across a run of several files, null for a single file or when idle. */
	batch: BatchProgress | null
	/** The finished card's content, until dismissed. */
	batchSummary: BatchSummary | null
	dismissBatchSummary: () => void
	/** Finished jobs auto-export has not written yet: the count behind "Export all". */
	unexportedCount: number
	/** Export every finished job that has nothing written yet, with the current settings. */
	exportFinished: () => Promise<void>
	/** Why the run stopped with files still waiting, when it did; `resume` picks it up again. */
	pause: QueuePause | null
	/** Continue a paused run from the file that hit the problem. */
	resume: () => void
}

/**
 * A run stopped by something no single file caused: a full disk, or an engine still busy after its
 * own wait. The files behind it stay queued instead of each failing the same way.
 */
export interface QueuePause {
	reason: 'disk_full' | 'busy'
	/** The file that hit it, shown as failed until the run continues from it. */
	jobId: string | null
}
