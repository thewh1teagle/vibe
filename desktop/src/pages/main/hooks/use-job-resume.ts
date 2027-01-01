import { listen } from '@tauri-apps/api/event'
import { useCallback, useEffect, useMemo, useRef, type MutableRefObject } from 'react'
import { m } from '~/paraglide/messages.js'
import { applyDictionary } from '~/lib/dictionary'
import { applyMerges, type Segment } from '~/lib/transcript'
import type { ResumePoint, TranscriptRecord } from '~/lib/transcripts-store'
import type { Preference } from '~/providers/preference'
import { jobOptions, longerText } from './queue-engine'
import type { Job, JobOptions } from './queue-types'

/** The engine or this app refuses to join: the file or a setting changed, or the engine is too old. */
export const CANNOT_RESUME = 'cannot_resume'

/** How much work a crash may cost: a running file is written to its project this often. */
const SAVE_EVERY_MS = 30_000

/**
 * What the user can change that changes the text. A partial transcript is continued only under the
 * same ones; the engine compares the audio, the model and the full request again by itself.
 */
export function resumeSettings({ modelPath, modelOptions, diarizeEnabled, stableTimestampsEnabled }: JobOptions) {
	const { verbose: _verbose, n_threads: _threads, ...options } = modelOptions
	// An option that is off and one that was never set are the same request.
	const set = Object.entries(options).filter(([, value]) => value !== undefined && value !== null && value !== '' && value !== false && value !== 0)
	return JSON.stringify([modelPath, set.sort(([a], [b]) => (a < b ? -1 : 1)), Boolean(diarizeEnabled), Boolean(stableTimestampsEnabled)])
}

/** Whether Continue picks this file up where it stopped. */
export function canResume(job: Job, options: JobOptions) {
	// Only for the run it was asked for: one cancelled while it waited can still be continued.
	const startsOver = job.startOver && job.status === 'queued'
	return !startsOver && job.resume?.settings === resumeSettings(options)
}

/** A saved project's text. The app closed, or the run stopped, before the end: it opens like a cancelled file. */
export function savedText({ segments, resume, edited }: TranscriptRecord): Pick<Job, 'status' | 'progress' | 'segments' | 'resume' | 'edited'> {
	return { status: resume ? 'cancelled' : 'done', progress: 100, segments, resume, edited }
}

/** Text with the point it can be continued from, which only ever belongs to that text. */
type Text = Pick<Job, 'segments' | 'resume'>

/** The run that is going, or the last one. */
interface Run {
	before: Job
	/** The lines it continued from, as shown, and as the engine wrote them. */
	base: Segment[]
	rawBase: Segment[]
	/** Every line the engine wrote, `rawBase` included, before the dictionary. */
	raw: Segment[]
	from?: ResumePoint
	settings: string
	savedAt: number
	/** What an attempt wrote before the backend ran the file again. */
	earlier: Text
}

interface JobResumeDeps {
	jobsRef: MutableRefObject<Job[]>
	activeIdRef: MutableRefObject<string | null>
	preferenceRef: MutableRefObject<Preference>
	patch: (id: string, changes: Partial<Job>) => void
	/** Write the running job's text so far to its project. */
	savePartial: (jobId: string) => void
}

/**
 * Keeps the running file's last checkpoint, and joins a continued run to the text before it. The
 * engine continues from its own state, so the kept lines and the new ones never overlap.
 */
export function useJobResume({ jobsRef, activeIdRef, preferenceRef, patch, savePartial }: JobResumeDeps) {
	const run = useRef<Run | null>(null)

	/**
	 * The running job's text, cut at its last checkpoint: lines past it would be written again.
	 * A run without checkpoints (an older engine) keeps every line.
	 */
	const settled = useCallback(
		(jobId: string, segments?: Segment[]): Text => {
			const job = jobsRef.current.find((candidate) => candidate.id === jobId)
			const written = segments ?? job?.segments ?? []
			if (!job?.resume) return { segments: written }
			const kept = written.slice(0, job.resume.lines)
			const raw = run.current?.raw ?? []
			const original = kept.flatMap((line, index): [number, Segment][] => (raw[index] && raw[index].text !== line.text ? [[index, raw[index]]] : []))
			return { segments: kept, resume: { ...job.resume, original: original.length > 0 ? original : undefined } }
		},
		[jobsRef],
	)

	useEffect(() => {
		const unlisteners = [
			listen<Segment>('new_segment', ({ payload }) => void run.current?.raw.push(payload)),
			listen<{ state: string; time: number; segments: number }>('transcribe_checkpoint', ({ payload }) => {
				const current = run.current
				const job = jobsRef.current.find((candidate) => candidate.id === activeIdRef.current)
				if (!current || !job || job.id !== current.before.id) return
				const lines = current.base.length + payload.segments
				patch(job.id, {
					resume: {
						state: payload.state,
						time: payload.time,
						progress: job.progress,
						settings: current.settings,
						lines,
						merged: current.from?.merged,
					},
				})
				if (Date.now() - current.savedAt < SAVE_EVERY_MS) return
				// Never over a longer text, from before this run or from an attempt the backend started over.
				const text = settled(job.id)
				if (longerText(longerText(text, current.earlier), current.before) !== text) return
				current.savedAt = Date.now()
				patch(job.id, { resume: text.resume })
				savePartial(job.id)
			}),
		]
		return () => unlisteners.forEach((unlisten) => void unlisten.then((stop) => stop()))
	}, [activeIdRef, jobsRef, patch, savePartial, settled])

	return useMemo(() => {
		const optionsOf = (job: Job) => job.options ?? jobOptions(preferenceRef.current)
		/**
		 * The kept lines under the dictionary as it is now, like one run that ends now would have them.
		 * Lines the user edited are the user's: they stay as they are.
		 */
		const inDictionary = ({ before, rawBase }: Run) => (before.edited ? rawBase : applyDictionary(rawBase, preferenceRef.current.dictionary))
		/** It cannot be continued: an edited text waits for the user, any other starts over by itself. */
		const refusal = (job: Job): Partial<Job> => (job.edited ? { status: 'error', error: m.cannotContinue() } : { status: 'queued', startOver: true })
		/** The text a stopped run leaves: the longest of its attempts, unless `job` had more before it. */
		const kept = (job: Job, written?: Segment[]): Text => longerText(longerText(settled(job.id, written), run.current?.earlier ?? { segments: [] }), job)
		return {
			/** How a run of `job` begins: the lines it keeps, and what the engine is asked. */
			begin(job: Job) {
				const settings = resumeSettings(optionsOf(job))
				// Edits may have merged or split lines: what it covers now is all of them.
				const from = job.resume && canResume(job, optionsOf(job)) ? { ...job.resume, lines: job.segments.length } : undefined
				const original = new Map(job.edited ? [] : from?.original)
				const rawBase = from ? job.segments.map((line, index) => original.get(index) ?? line) : []
				const begun: Run = { before: job, base: [], rawBase, raw: [...rawBase], from, settings, savedAt: Date.now(), earlier: { segments: [] } }
				begun.base = inDictionary(begun)
				run.current = begun
				return {
					job: { segments: begun.base, progress: from?.progress ?? 0, resume: from, edited: from && job.edited },
					options: { checkpoints: true, ...(from ? { resume_from: from.state } : {}) },
				}
			},
			/** Starting this job would replace the user's own changes, and nobody asked for that. */
			losesEdits: (job: Job) => Boolean(job.edited && job.segments.length > 0 && !job.startOver && !canResume(job, optionsOf(job))),
			/** The job as `begin` left it, for a run the backend starts again. The lines so far are kept aside. */
			restarted(jobId: string): Partial<Job> {
				const { base = [], from, earlier } = run.current ?? {}
				if (run.current && earlier) {
					run.current.earlier = longerText(settled(jobId), earlier)
					run.current.raw = [...run.current.rawBase]
				}
				return { segments: base, progress: from?.progress ?? 0, resume: from, stage: 'preparing' }
			},
			kept,
			/** The engine's lines as they are shown: with the user's dictionary, and the speakers the user merged. */
			written: (segments: Segment[]) => applyMerges(applyDictionary(segments, preferenceRef.current.dictionary), run.current?.from?.merged),
			/** This run's lines after the ones it continued from. */
			join: (segments: Segment[]) => (run.current?.rawBase.length ? [...inDictionary(run.current), ...segments] : segments),
			/** Instead of running a job that would lose the user's edits. */
			refuse(job: Job) {
				patch(job.id, { progress: 0, resume: undefined, ...refusal(job) })
				return true
			},
			/** The run `begin` began was refused. What it wrote before that, on a GPU that then failed, is kept. */
			refused: (job: Job): Partial<Job> => ({ ...refusal(job), ...(kept(job).segments === job.segments ? { resume: undefined } : {}) }),
		}
	}, [patch, preferenceRef, settled])
}
