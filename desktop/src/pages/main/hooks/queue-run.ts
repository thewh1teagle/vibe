import type { BatchProgress, Job } from './queue-types'

/** One pass of the queue, from loading the model until nothing waits. Files added meanwhile join it. */
export interface QueueRun {
	ids: Set<string>
	startedAt: number
	done: number
	/** Seconds spent on the finished files, for the time estimate. */
	seconds: number
}

export function createRun(jobs: Job[]): QueueRun {
	return { ids: new Set(jobs.filter((job) => job.status === 'queued').map((job) => job.id)), startedAt: Date.now(), done: 0, seconds: 0 }
}

/** What batch users watch; a single file shows its own progress instead. */
export function batchProgress(run: QueueRun): BatchProgress | null {
	if (run.ids.size < 2) return null
	return { total: run.ids.size, done: run.done, startedAt: run.startedAt, secondsPerFile: run.done ? run.seconds / run.done : null }
}

/** The job that stands for the queue: the one running, else the one it stopped at, else the next, else the last to finish. */
export function runFocus(jobs: Job[], activeId: string | null, pausedId: string | null | undefined): Job | null {
	const files = jobs.filter((job) => !job.opened)
	return (
		files.find((job) => job.id === activeId) ??
		files.find((job) => job.id === pausedId) ??
		files.find((job) => job.status === 'queued') ??
		files[files.length - 1] ??
		null
	)
}
