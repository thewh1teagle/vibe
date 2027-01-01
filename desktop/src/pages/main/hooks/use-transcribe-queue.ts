import { invoke } from '@tauri-apps/api/core'
import { emit, listen, type UnlistenFn } from '@tauri-apps/api/event'
import * as webview from '@tauri-apps/api/webviewWindow'
import { useCallback, useContext, useEffect, useRef, useState } from 'react'
import { toast } from 'sonner'
import successSound from '~/assets/success.mp3'
import { m } from '~/paraglide/messages.js'
import {
	errorCode,
	trackGpuOutOfMemory,
	trackTranscribeCancelled,
	trackTranscribeFailed,
	trackTranscribeStarted,
	trackTranscribeSucceeded,
} from '~/lib/analytics'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { readConfig } from '~/lib/config-store'
import { KEEP_AWAKE, startKeepAwake, stopKeepAwake } from '~/lib/keep-awake'
import { validPath } from '~/lib/media'
import { exportTranscript, sharedFolder, summarizeResults, tauriExportIo, type AutoExportResult } from '~/lib/auto-export'
import { openPath } from '~/lib/app'
import { notify } from '~/lib/notify'
import { autoProjectName } from '~/lib/project-name'
import { rememberGpuOutOfMemory, runsOnCpuHere } from '~/lib/gpu-memory'
import { reportEngineMissing } from '~/lib/engine'
import { isGpuOutOfMemory, serverErrorCodes } from '~/lib/server-errors'
import type { Segment, Transcript } from '~/lib/transcript'
import type { LinesMode } from '~/lib/transcript-grouping'
import {
	notifyTranscriptsChanged,
	renameTranscript,
	saveTranscript,
	updateTranscriptSegments,
	type TranscriptRecord,
	type SaveTranscriptResult,
	type TranscriptEntry,
} from '~/lib/transcripts-store'
import type { ProjectSource } from '~/lib/types'
import { ErrorModalContext } from '~/providers/error-modal'
import { useModelGates } from '~/providers/model-gates'
import { downloadErrorMessage, withoutUnsupportedOptions } from '~/lib/model'
import { preflight } from '~/lib/run-preflight'
import { usePreferenceProvider } from '~/providers/preference'
import { buildSharedOptions, classifyRunFailure, errorParts, missingFiles, reloadOnCpu } from './queue-engine'
import type { BatchProgress, BatchSummary, EnqueueItem, Job, JobStage, QueuePause, TranscribeQueue } from './queue-types'
import { useJobEdits } from './use-job-edits'

export type { BatchProgress, BatchSummary, EnqueueItem, Job, JobStage, JobStatus, QueuePause, TranscribeQueue } from './queue-types'

let jobCounter = 0
function nextJobId() {
	jobCounter += 1
	return `job-${jobCounter}`
}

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

/**
 * One sequential transcription queue: the model is loaded once, then every queued file runs
 * in order. Segments of the currently running file stream in live through `new_segment`.
 */
export function useTranscribeQueue(): TranscribeQueue {
	const preference = usePreferenceProvider()
	const preferenceRef = useRef(preference)
	const { setState: setErrorModal } = useContext(ErrorModalContext)
	const { ensureDiarizeModel } = useModelGates()

	const [jobs, setJobs] = useState<Job[]>([])
	const jobsRef = useRef<Job[]>([])
	const [activeId, setActiveId] = useState<string | null>(null)
	const activeIdRef = useRef<string | null>(null)
	const [selectedId, setSelectedId] = useState<string | null>(null)
	const selectedIdRef = useRef<string | null>(null)
	const pinnedRef = useRef(false)
	const [running, setRunning] = useState(false)
	const runningRef = useRef(false)
	const [isAborting, setIsAborting] = useState(false)
	const abortCurrentRef = useRef(false)
	const abortAllRef = useRef(false)
	const preflightAbortRef = useRef<AbortController | null>(null)
	const projectOperationsRef = useRef(new Map<string, Promise<unknown>>())
	const [pause, setPauseState] = useState<QueuePause | null>(null)
	const pauseRef = useRef<QueuePause | null>(null)
	const setPause = useCallback((next: QueuePause | null) => {
		pauseRef.current = next
		setPauseState(next)
	}, [])

	useEffect(() => {
		preferenceRef.current = preference
	}, [preference])

	const commit = useCallback((next: Job[]) => {
		jobsRef.current = next
		setJobs(next)
	}, [])

	const patch = useCallback(
		(id: string, changes: Partial<Job>) => {
			commit(jobsRef.current.map((job) => (job.id === id ? { ...job, ...changes } : job)))
		},
		[commit],
	)

	const select = useCallback((id: string | null) => {
		selectedIdRef.current = id
		setSelectedId(id)
	}, [])

	const selectJob = useCallback(
		(id: string) => {
			pinnedRef.current = true
			select(id)
		},
		[select],
	)

	const serializeProjectOperation = useCallback(<T>(jobId: string, operation: () => Promise<T>): Promise<T> => {
		const previous = projectOperationsRef.current.get(jobId) ?? Promise.resolve()
		const current = previous.catch(() => undefined).then(operation)
		projectOperationsRef.current.set(jobId, current)
		void current.finally(() => {
			if (projectOperationsRef.current.get(jobId) === current) projectOperationsRef.current.delete(jobId)
		})
		return current
	}, [])

	useEffect(() => {
		const unlisteners: Promise<UnlistenFn>[] = [
			listen<number>('transcribe_progress', ({ payload }) => {
				const id = activeIdRef.current
				if (id && payload >= 0 && payload <= 100) patch(id, { progress: payload })
			}),
			listen<JobStage>('transcribe_stage', ({ payload }) => {
				const id = activeIdRef.current
				if (id) patch(id, { stage: payload })
			}),
			listen<Segment>('new_segment', ({ payload }) => {
				const id = activeIdRef.current
				if (id) commit(jobsRef.current.map((job) => (job.id === id ? { ...job, segments: [...job.segments, payload] } : job)))
			}),
			// The backend runs this job again (on the CPU after a GPU failure): its lines arrive anew.
			listen<string | null>('transcribe_restart', ({ payload }) => {
				if (payload && payload === activeIdRef.current) patch(payload, { progress: 0, stage: 'preparing', segments: [] })
			}),
		]

		return () => {
			unlisteners.forEach((promise) => promise.then((unlisten) => unlisten()))
		}
	}, [commit, patch])

	const failPending = useCallback(
		(message: string) => {
			commit(jobsRef.current.map((job) => (job.status === 'queued' || job.status === 'running' ? { ...job, status: 'error', error: message } : job)))
		},
		[commit],
	)

	const [batch, setBatch] = useState<BatchProgress | null>(null)
	const [batchSummary, setBatchSummary] = useState<BatchSummary | null>(null)
	const runResultsRef = useRef<Map<string, AutoExportResult>>(new Map())

	/**
	 * Write a finished transcript in the auto-export formats. Never throws and never touches
	 * the job's status: the transcription succeeded whatever happens to the files.
	 */
	const autoExportJob = useCallback(
		async (job: Job, segments: Segment[]): Promise<AutoExportResult | null> => {
			const current = preferenceRef.current
			if (!current.autoExport.enabled || segments.length === 0) return null
			const result = await exportTranscript(
				{ name: job.name, path: job.path, segments, summary: job.summary, speakerNames: job.speakerNames },
				current.autoExport,
				{
					direction: current.textAreaDirection,
					theme: current.exportOptions.theme,
					showTimestamps: current.exportOptions.showTimestamps,
					showSpeakers: current.exportOptions.showSpeakers,
					speakerLabel: m.speakerPrefix(),
					labels: { transcript: m.exportTranscript(), summary: m.exportSummary() },
					lines: readConfig<LinesMode>(CONFIG_KEYS.transcriptLines, 'original'),
				},
				tauriExportIo(current.projectsPath),
				{ skipped: (names) => m.autoExportSkipped({ names }), fallback: m.autoExportFallback() },
			)
			patch(job.id, { exported: result })
			runResultsRef.current.set(job.id, result)
			return result
		},
		[patch],
	)

	/**
	 * Auto-save a finished job into the transcripts store. Fire-and-forget on purpose: persistence
	 * must never delay or break the queue, so failures only surface in the console.
	 */
	const persist = useCallback(
		(job: Job, segments: Segment[]) => {
			const current = preferenceRef.current
			if (!current.saveTranscripts || segments.length === 0) return
			void saveTranscript({
				name: job.name,
				sourcePath: job.path,
				projectsPath: current.projectsPath,
				moveSourceMedia: job.source === 'record' || job.source === 'url',
				segments,
				language: current.modelOptions.lang,
				modelPath: current.modelPath,
			}).then((saved) => {
				if (!saved) return
				// Vibe-owned staging media may be gone now; switch playback to the durable project copy
				// immediately, before any slower title reconciliation.
				patch(job.id, { savedPath: saved.recordPath, path: saved.mediaPath })
				void serializeProjectOperation(job.id, async () => {
					const final = await reconcileProjectName(
						job.name,
						saved,
						() => jobsRef.current.find((candidate) => candidate.id === job.id)?.name,
						renameTranscript,
						(step) => patch(job.id, { savedPath: step.recordPath, path: step.mediaPath }),
					)

					patch(job.id, { savedPath: final.recordPath, path: final.mediaPath })
					notifyTranscriptsChanged()
				})
			})
		},
		[patch, serializeProjectOperation],
	)

	const runLoop = useCallback(async () => {
		// A paused run waits for Continue; a file added meanwhile just joins the line.
		if (runningRef.current || pauseRef.current) return
		runningRef.current = true
		setRunning(true)
		abortAllRef.current = false
		setIsAborting(false)
		startKeepAwake(KEEP_AWAKE.queue)
		let completedAny = false
		let missingCount = 0
		/** Skip the files that are not found: one message with the count, not a failure each. */
		const skipMissing = async (ids: string[]) => {
			// Renaming a project moves its media: let one in progress finish, then read the new path.
			await Promise.allSettled(ids.map((id) => projectOperationsRef.current.get(id)))
			const gone = new Set(await missingFiles(jobsRef.current.filter((job) => ids.includes(job.id)).map((job) => job.path)))
			const isGone = (job: Job) => job.status === 'queued' && gone.has(job.path)
			const count = jobsRef.current.filter(isGone).length
			if (count === 0) return
			missingCount += count
			commit(jobsRef.current.map((job) => (isGone(job) ? { ...job, status: 'error', error: m.fileMissing() } : job)))
			toast.error(m.filesMissingSkipped({ count: String(missingCount) }), { id: 'files-missing', position: 'bottom-center' })
		}
		await skipMissing(jobsRef.current.filter((job) => job.status === 'queued').map((job) => job.id))
		const runStartedAt = Date.now()
		const runTotal = jobsRef.current.filter((job) => job.status === 'queued').length
		const runIds = new Set(jobsRef.current.filter((job) => job.status === 'queued').map((job) => job.id))
		let runDone = 0
		let runSeconds = 0
		runResultsRef.current = new Map()
		if (runTotal > 1) {
			setBatchSummary(null)
			setBatch({ total: runTotal, done: 0, startedAt: runStartedAt, secondsPerFile: null })
		}

		try {
			if (runTotal === 0) return
			const current = preferenceRef.current
			if (!current.modelPath) {
				failPending(m.noModelSelected())
				toast.error(m.noModelSelected(), { position: 'bottom-center' })
				return
			}
			const abort = (preflightAbortRef.current = new AbortController())
			const notice = (message: string) => toast.warning(message, { position: 'bottom-center', duration: 8000 })
			const checked = await preflight(current, notice, abort.signal)
			if (abort.signal.aborted) {
				// The cancelled files are marked already; what was added since then is a new run.
				abortAllRef.current = false
				return
			}
			if ('stop' in checked) {
				failPending(checked.stop)
				toast.error(checked.stop, { position: 'bottom-center', duration: 8000 })
				return
			}
			const capabilities = checked.preference.modelMetadata?.capabilities

			// Once the GPU runs out of memory the rest of the run stays on the CPU, and so does
			// this model on every later launch: a loaded model that fits can still overflow once
			// the working buffers of a long file or diarization arrive.
			let onCpu = current.noGpu || runsOnCpuHere(current.modelPath)
			let shared: Record<string, unknown>
			try {
				const loadResult = await invoke<string>('load_model', {
					modelPath: current.modelPath,
					gpuDevice: current.gpuDevice,
					noGpu: onCpu,
					unloadTimeoutMinutes: current.unloadTimeoutMinutes,
				})
				if (loadResult === 'gpu_fallback') toast.warning(m.gpuFallbackToCpu(), { position: 'bottom-center', duration: 8000 })
				// Speaker recognition stays on across updates while its model can change name with one, so
				// an existing user may have it on with the new model missing: ask for it now rather than
				// transcribing without speakers. Declining, or a failed download, turns the setting off and
				// the run goes on.
				let options = checked.preference
				if (current.diarizeEnabled) {
					const ready = await ensureDiarizeModel().catch((error) => {
						console.error('diarization model download failed:', error)
						toast.error(downloadErrorMessage(error), { position: 'bottom-center' })
						return false
					})
					if (!ready) {
						current.setDiarizeEnabled(false)
						options = { ...options, diarizeEnabled: false }
					}
				}
				shared = await buildSharedOptions(options)
			} catch (error) {
				const { code, message } = errorParts(error)
				const failure = classifyRunFailure(code, message)
				if (failure.kind === 'pause') {
					setPause({ reason: failure.reason, jobId: null })
					return
				}
				failPending(failure.kind === 'plain' ? failure.message : message)
				if (failure.kind === 'engine_missing') reportEngineMissing()
				else if (failure.kind === 'plain') toast.error(failure.message, { position: 'bottom-center' })
				else setErrorModal?.({ log: message, open: true })
				return
			}

			while (!abortAllRef.current) {
				const waiting = jobsRef.current.find((job) => job.status === 'queued')
				if (!waiting) break
				// Again at its turn: a long queue leaves time for a file to go.
				await skipMissing([waiting.id])
				const next = jobsRef.current.find((job) => job.id === waiting.id && job.status === 'queued')
				if (!next) continue

				activeIdRef.current = next.id
				setActiveId(next.id)
				if (!pinnedRef.current) select(next.id)
				patch(next.id, { status: 'running', progress: 0, stage: 'preparing', segments: [], error: undefined })
				abortCurrentRef.current = false

				const startedAt = performance.now()
				trackTranscribeStarted('main', next.path)
				try {
					const result = await invoke<Transcript>('transcribe', {
						// The job id names this transcription for `abort_transcribe` and `transcribe_restart`.
						transcriptionId: next.id,
						options: {
							path: next.path,
							...withoutUnsupportedOptions(preferenceRef.current.modelOptions, capabilities),
							...shared,
						},
					})
					const seconds = Math.round((performance.now() - startedAt) / 1000)
					patch(next.id, { status: 'done', progress: 100, segments: result.segments, seconds })
					completedAny = true
					runDone += 1
					runSeconds += seconds
					if (runTotal > 1) setBatch({ total: runTotal, done: runDone, startedAt: runStartedAt, secondsPerFile: runSeconds / runDone })
					if (next.savedPath) {
						// Renaming a project is asynchronous. Serialize the transcript write behind it and
						// re-read the live path so completion can never target the folder's old name.
						void serializeProjectOperation(next.id, async () => {
							const savedPath = jobsRef.current.find((candidate) => candidate.id === next.id)?.savedPath
							if (savedPath && (await updateTranscriptSegments(savedPath, result.segments))) notifyTranscriptsChanged()
						})
					} else {
						persist(next, result.segments)
					}
					if (!abortCurrentRef.current && !abortAllRef.current) void autoExportJob(next, result.segments)
					// An abort resolves as a success carrying the partial segments, so only these flags tell them apart.
					if (abortCurrentRef.current || abortAllRef.current) {
						trackTranscribeCancelled('main', next.path)
					} else {
						trackTranscribeSucceeded('main', { durationSeconds: seconds, segmentsCount: result.segments.length })
					}
				} catch (error) {
					if (abortCurrentRef.current || abortAllRef.current) {
						patch(next.id, { status: 'cancelled', progress: 0 })
						trackTranscribeCancelled('main', next.path)
					} else {
						const { code, message } = errorParts(error)
						if (!onCpu && isGpuOutOfMemory(code, message) && (await reloadOnCpu(current))) {
							onCpu = true
							rememberGpuOutOfMemory(current.modelPath)
							trackGpuOutOfMemory('main', { signal: code === serverErrorCodes.GPU_OUT_OF_MEMORY ? 'error_code' : 'process_death' })
							toast.warning(m.gpuFallbackToCpu(), { position: 'bottom-center', duration: 8000 })
							// Back to the queue for one more try; on the CPU an overflow is the plain error.
							patch(next.id, { status: 'queued', progress: 0 })
							continue
						}
						const failure = classifyRunFailure(code, message)
						const shown =
							failure.kind === 'plain'
								? failure.message
								: failure.kind === 'pause'
									? failure.reason === 'disk_full'
										? m.queueDiskFullTitle()
										: m.queueBusyTitle()
									: message
						patch(next.id, { status: 'error', progress: 0, error: shown })
						trackTranscribeFailed('main', next.path, { errorCode: errorCode(error), errorMessage: message, userError: failure.kind === 'user' })
						if (failure.kind === 'pause') {
							// One message for the run, not one failure per file: everything behind this file
							// stays queued, and Continue starts again from this one.
							setPause({ reason: failure.reason, jobId: next.id })
							break
						}
						if (failure.kind === 'engine_missing') {
							reportEngineMissing()
							failPending(message)
							break
						}
						if (failure.kind === 'plain') {
							toast.error(failure.message, { position: 'bottom-center' })
						} else if (failure.kind === 'user') {
							toast.error(`${m.error()}: ${message}`, { position: 'bottom-center' })
						} else {
							setErrorModal?.({ log: message, open: true })
							// A dead sidecar or an unloaded model fails every following file the same way.
							if (failure.fatal) {
								toast.error(failure.fatal === 'no_model' ? m.noModelLoadedBatchStopped() : m.transcribeEngineStoppedBatchStopped(), {
									position: 'bottom-center',
								})
								failPending(message)
								break
							}
						}
					}
				} finally {
					abortCurrentRef.current = false
					setIsAborting(false)
				}
			}

			if (abortAllRef.current) {
				commit(jobsRef.current.map((job) => (job.status === 'queued' ? { ...job, status: 'cancelled' } : job)))
			}
		} finally {
			stopKeepAwake(KEEP_AWAKE.queue)
			activeIdRef.current = null
			setActiveId(null)
			runningRef.current = false
			setRunning(false)
			setIsAborting(false)

			setBatch(null)
			// A paused run is not a finished one: no summary card, no "batch finished" notification, no chime.
			const paused = pauseRef.current !== null
			if (completedAny && runTotal > 1 && !paused) {
				// Export results may still be landing; wait for the ones this run started.
				await new Promise((resolve) => setTimeout(resolve, 50))
				const results = [...runIds].map((id) => runResultsRef.current.get(id)).filter((r): r is AutoExportResult => Boolean(r))
				const counts = summarizeResults(results)
				const summary: BatchSummary = {
					total: runTotal,
					seconds: Math.round((Date.now() - runStartedAt) / 1000),
					...counts,
					folder: sharedFolder(results),
					exceptions: jobsRef.current
						.filter((job) => runIds.has(job.id) && job.exported && job.exported.status !== 'exported')
						.map((job) => ({ name: job.name, detail: job.exported?.detail ?? job.exported?.status ?? '' })),
				}
				setBatchSummary(summary)
				const exportedLine = preferenceRef.current.autoExport.enabled
					? m.batchFinishedExported({ count: String(counts.exported + counts.fallback) })
					: m.batchFinishedFiles({ count: String(runDone) })
				void notify(m.batchFinishedTitle(), exportedLine)
			}
			if (completedAny && !paused) {
				const finished = preferenceRef.current
				if (finished.soundOnFinish) new Audio(successSound).play()
				if (finished.focusOnFinish) {
					webview.getCurrentWebviewWindow().unminimize()
					webview.getCurrentWebviewWindow().setFocus()
				}
			}

			// A file enqueued while the loop was winding down would otherwise stay queued forever.
			if (!abortAllRef.current && jobsRef.current.some((job) => job.status === 'queued')) void runLoop()
		}
	}, [autoExportJob, commit, ensureDiarizeModel, failPending, patch, persist, select, serializeProjectOperation, setErrorModal, setPause])

	const unexportedCount = jobs.filter((job) => job.status === 'done' && job.segments.length > 0 && !job.exported).length

	/** "Export all": catch up every finished job with nothing written, with the current settings. */
	const exportFinished = useCallback(async () => {
		const pending = jobsRef.current.filter((job) => job.status === 'done' && job.segments.length > 0 && !job.exported)
		const results: AutoExportResult[] = []
		for (const job of pending) {
			const result = await autoExportJob(job, job.segments)
			if (result) results.push(result)
		}
		if (results.length === 0) return
		const counts = summarizeResults(results)
		const folder = sharedFolder(results)
		toast.success(m.batchFinishedExported({ count: String(counts.exported + counts.fallback) }), {
			position: 'bottom-center',
			...(folder ? { action: { label: m.openFolder(), onClick: () => void openPath({ name: '', path: folder }) } } : {}),
		})
	}, [autoExportJob])

	const dismissBatchSummary = useCallback(() => setBatchSummary(null), [])

	/** Continue: the file that hit the problem goes back to the head of the line and the run restarts. */
	const resume = useCallback(() => {
		const paused = pauseRef.current
		if (!paused) return
		setPause(null)
		commit(
			jobsRef.current.map((job) =>
				job.id === paused.jobId && job.status === 'error' ? { ...job, status: 'queued', progress: 0, error: undefined } : job,
			),
		)
		void runLoop()
	}, [commit, runLoop, setPause])

	const transcribeJob = useCallback(
		(jobId: string) => {
			const job = jobsRef.current.find((candidate) => candidate.id === jobId)
			if (!job?.hydrated || !job.savedPath || !job.path || !['done', 'error', 'cancelled'].includes(job.status) || job.segments.length > 0) return
			pinnedRef.current = true
			commit(jobsRef.current.map((candidate) => (candidate.id === jobId ? { ...candidate, status: 'queued', progress: 0, error: undefined } : candidate)))
			select(jobId)
			void runLoop()
		},
		[commit, runLoop, select],
	)

	const enqueue = useCallback(
		(files: EnqueueItem[]) => {
			const accepted = files.filter((file) => validPath(file.path.toLowerCase()))
			if (accepted.length === 0) {
				if (files.length > 0) toast.error(m.supportsFormats(), { position: 'bottom-center' })
				return
			}

			const created: Job[] = accepted.map((file) => ({
				id: nextJobId(),
				// A re-transcribed project keeps its own title: prefixing it again would grow
				// "File-multi" into "File-File-multi" on every run.
				name: file.projectName ?? autoProjectName(file.name, file.source ?? 'file'),
				path: file.path,
				source: file.source ?? 'file',
				status: 'queued',
				progress: 0,
				segments: [],
			}))
			commit([...jobsRef.current, ...created])
			if (!selectedIdRef.current) select(created[0].id)
			void runLoop()
		},
		[commit, runLoop, select],
	)

	/** Load a saved transcript as the whole session: one finished job the done view can render. */
	const hydrate = useCallback(
		(record: TranscriptRecord, savedPath: string, audioPath?: string | null, source?: ProjectSource) => {
			// Opening an older Recent while a run is active remains disallowed. A recording finish is
			// different: its durable project must enter the session even if another job is running.
			if (runningRef.current && source !== 'record') return null
			const id = nextJobId()
			const job: Job = {
				id,
				name: record.name,
				// The project folder's own copy of the media, else the original path it came from.
				path: audioPath || record.sourcePath,
				source,
				status: 'done',
				progress: 100,
				segments: record.segments,
				savedPath,
				hydrated: true,
				summary: record.summary,
				thread: record.thread,
				speakerNames: record.speakerNames,
			}
			pinnedRef.current = true
			// A paused run still has its files waiting for Continue: opening a project must not drop them.
			commit(runningRef.current || pauseRef.current ? [...jobsRef.current, job] : [job])
			select(job.id)
			return id
		},
		[commit, select],
	)

	const { setSegments, renameJob, previewJobName, setJobSummary, setJobThread, setSpeakerName } = useJobEdits({
		jobsRef,
		commit,
		patch,
		serializeProjectOperation,
	})

	const cancelCurrent = useCallback(() => {
		if (!activeIdRef.current) return
		abortCurrentRef.current = true
		setIsAborting(true)
		emit('abort_transcribe', activeIdRef.current)
	}, [])

	const cancelAll = useCallback(() => {
		// Nothing runs while the queue is paused, so there is no loop to wind down and clear the flags:
		// setting them would leave "Cancelling…" on screen and swallow the next file's first abort check.
		if (runningRef.current) {
			abortAllRef.current = true
			abortCurrentRef.current = true
			setIsAborting(true)
			preflightAbortRef.current?.abort()
			if (activeIdRef.current) emit('abort_transcribe', activeIdRef.current)
		}
		commit(jobsRef.current.map((job) => (job.status === 'queued' ? { ...job, status: 'cancelled' } : job)))
		setPause(null)
	}, [commit, setPause])

	// A run in progress is never discarded by starting anew (#1477): it keeps going, and new files queue behind it.
	const reset = useCallback(() => {
		pinnedRef.current = false
		commit(runningRef.current ? jobsRef.current.filter((job) => job.status === 'queued' || job.status === 'running') : [])
		select(runningRef.current ? activeIdRef.current : null)
		if (!runningRef.current) setPause(null)
	}, [commit, select, setPause])

	const selectedJob = jobs.find((job) => job.id === selectedId) ?? null
	const hasResults = jobs.some((job) => job.segments.length > 0)

	return {
		jobs,
		activeId,
		selectedId,
		selectedJob,
		running,
		isAborting,
		hasResults,
		selectJob,
		enqueue,
		transcribeJob,
		hydrate,
		setSegments,
		renameJob,
		previewJobName,
		setJobSummary,
		setJobThread,
		setSpeakerName,
		cancelCurrent,
		cancelAll,
		reset,
		batch,
		batchSummary,
		dismissBatchSummary,
		unexportedCount,
		exportFinished,
		pause,
		resume,
	}
}
