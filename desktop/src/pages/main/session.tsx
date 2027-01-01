import { invoke } from '@tauri-apps/api/core'
import * as dialog from '@tauri-apps/plugin-dialog'
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { useNavigate } from 'react-router-dom'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import { pathToNamedPath } from '~/lib/fs'
import { collectMedia, mediaExtensions } from '~/lib/media-paths'
import { listInstalledModels, type InstalledModel } from '~/lib/model'
import { notifyTranscriptsChanged } from '~/lib/transcripts-store'
import type { NamedPath, ProjectSource } from '~/lib/types'
import { useConfirmExit } from '~/lib/use-confirm-exit'
import { isLive } from '~/lib/recording-controller'
import { useRecordingController } from '~/providers/recording'
import { usePreferenceProvider, type Preference } from '~/providers/preference'
import { useAudioDownload } from '~/pages/home/hooks/use-audio-download'
import { useRecording } from '~/pages/home/hooks/use-recording'
import { hasUnsavedText } from './hooks/queue-engine'
import { useDropTarget } from './hooks/use-drop-target'
import { useOpenedFiles } from './hooks/use-opened-files'
import { useFasterModel, type FasterModel } from './hooks/use-faster-model'
import { useTimeLeft } from './hooks/use-time-left'
import { useSummaries, type Summaries } from './hooks/use-summaries'
import { useTranscribeQueue, type TranscribeQueue } from './hooks/use-transcribe-queue'

export type SessionMode = 'idle' | 'working' | 'done'
export type IdlePanel = 'none' | 'record' | 'link'

type Recording = ReturnType<typeof useRecording>

export interface RecoveredRecording {
	startedAt: string | null
	durationMs: number
}
type AudioDownload = ReturnType<typeof useAudioDownload>

export interface Session {
	mode: SessionMode
	queue: TranscribeQueue
	/** Minutes left for the file being transcribed, 0 for less than one, null while it cannot be told. */
	timeLeft: number | null
	/** The same for the whole batch, the running file included. */
	batchTimeLeft: number | null
	/** A faster model to offer while the running file is really slow. */
	fasterModel: FasterModel | null
	/** AI summaries of finished transcripts (settings → Summarize). */
	summaries: Summaries
	preference: Preference
	dragging: boolean
	panel: IdlePanel
	setPanel: (panel: IdlePanel) => void
	recording: Recording
	/** Jobs opened from an interrupted recording, by job id: they carry the "was interrupted" banner. */
	recoveredRecordings: Record<string, RecoveredRecording>
	dismissRecoveredRecording: (jobId: string) => void
	link: AudioDownload
	collectingFolder: boolean
	browse: () => Promise<void>
	startNew: () => Promise<void>
}

const SessionContext = createContext<Session | null>(null)

export function useSession() {
	const session = useContext(SessionContext)
	if (!session) throw new Error('useSession must be used inside <SessionProvider>')
	return session
}

export function SessionProvider({ children }: { children: ReactNode }) {
	const navigate = useNavigate()
	const preference = usePreferenceProvider()
	const recordingController = useRecordingController()
	const queue = useTranscribeQueue()
	const { timeLeft, wholeMs, batchTimeLeft } = useTimeLeft(queue.jobs, queue.batch)
	const fasterModel = useFasterModel(queue, wholeMs)
	const summaries = useSummaries(queue)
	const [panel, setPanel] = useState<IdlePanel>('none')
	const [collectingFolder, setCollectingFolder] = useState(false)
	const [modelChecked, setModelChecked] = useState(false)
	const recoveryRef = useRef<Promise<number>>(Promise.resolve(0))
	const [recoveredRecordings, setRecoveredRecordings] = useState<Record<string, RecoveredRecording>>({})

	const enqueueRef = useRef(queue.enqueue)
	useEffect(() => {
		enqueueRef.current = queue.enqueue
	}, [queue.enqueue])
	const recordingCompletionRef = useRef({
		hydrate: queue.hydrate,
		transcribeJob: queue.transcribeJob,
		preference,
	})
	useEffect(() => {
		recordingCompletionRef.current = { hydrate: queue.hydrate, transcribeJob: queue.transcribeJob, preference }
	}, [preference, queue.hydrate, queue.transcribeJob])

	const enqueuePaths = useCallback(async (paths: string[], source: ProjectSource) => {
		setCollectingFolder(true)
		let media: Awaited<ReturnType<typeof collectMedia>>
		try {
			media = await collectMedia(
				paths,
				(folder) => invoke<string[]>('glob_files', { folder, patterns: mediaExtensions }),
				(count) => {
					setCollectingFolder(false)
					return dialog.ask(m.transcribeAllFilesCount({ count: String(count) }), { title: m.transcribeAllFiles() })
				},
			)
		} finally {
			setCollectingFolder(false)
		}
		if (!media.found) {
			toast.error(m.noMediaFound(), { position: 'bottom-center' })
			return
		}
		const files: NamedPath[] = []
		for (const path of media.files) files.push({ ...(await pathToNamedPath(path)), source })
		enqueueRef.current(files)
	}, [])

	const addFiles = useCallback(
		(paths: string[]) => {
			setPanel('none')
			void enqueuePaths(paths, 'file')
		},
		[enqueuePaths],
	)
	const dragging = useDropTarget(addFiles)
	// Without a model the setup page comes first, and the files wait for it. The saved path alone is no
	// proof: its file may be gone, and leaving for setup would drop what was queued here.
	useOpenedFiles(addFiles, modelChecked)

	/** Downloaded files remain explicitly URL-sourced after they land on disk. */
	const transcribeDownloads = useCallback(
		async (paths: string[]) => {
			await enqueuePaths(paths, 'url')
		},
		[enqueuePaths],
	)

	const recording = useRecording(() => setPanel('record'))
	const link = useAudioDownload(transcribeDownloads)

	// A recording becomes a durable project first (the recording provider saves it, on any page).
	// This page only shows it: the project opens, and transcription is an optional second step on
	// that same project, so a failed or disabled transcription never costs the user the audio.
	useEffect(() => {
		recordingController.setSavedHandler((saved) => {
			const { preference: current, hydrate, transcribeJob } = recordingCompletionRef.current
			notifyTranscriptsChanged()
			if (!saved.open) return
			setPanel('none')
			const jobId = hydrate(saved.record, saved.recordPath, saved.mediaPath, 'record')
			if (saved.recovered) {
				// An interrupted recording opens by itself with its banner; it is never transcribed unasked.
				setRecoveredRecordings((previous) => ({ ...previous, [jobId]: { startedAt: saved.startedAt, durationMs: saved.durationMs } }))
			} else if (current.autoTranscribeAfterRecording) {
				transcribeJob(jobId)
			}
		})
		// After the handler exists, so the recovered recording has somewhere to open.
		recoveryRef.current = recordingController.recoverInterrupted().catch(() => 0)
		return () => recordingController.setSavedHandler(null)
	}, [recordingController])

	const dismissRecoveredRecording = useCallback((jobId: string) => {
		setRecoveredRecordings((previous) => {
			if (!(jobId in previous)) return previous
			const next = { ...previous }
			delete next[jobId]
			return next
		})
	}, [])

	const browse = useCallback(async () => {
		/**
		 * One picker for both: macOS' open panel takes files and folders together, so the native
		 * command handles it there. Everywhere else it returns null and the plugin dialog (files
		 * only) stands in — folders still arrive by drag and drop.
		 */
		let picked: string[] | null = null
		try {
			picked = await invoke<string[] | null>('pick_media_paths', { extensions: mediaExtensions })
		} catch (error) {
			console.warn('native picker unavailable:', error)
		}
		if (!picked) {
			const selected = await dialog.open({ multiple: true, filters: [{ name: 'Audio or Video files', extensions: mediaExtensions }] })
			if (!selected) return
			picked = Array.isArray(selected) ? selected : [selected]
		}
		if (!picked.length) return
		setPanel('none')
		await enqueuePaths(picked, 'file')
	}, [enqueuePaths])

	const startNew = useCallback(async () => {
		if (!queue.keepsJobs() && queue.jobs.some((job) => job.saveFailed) && !(await dialog.ask(m.transcriptNotSavedDiscard(), { kind: 'warning' }))) return
		queue.reset()
		setPanel('none')
	}, [queue])

	// Same guards the old home page ran on mount.
	useEffect(() => {
		async function checkIfCrashedRecently() {
			try {
				if (await invoke<boolean>('is_crashed_recently')) {
					// The recovered recording, open with its own banner, already says what the crash
					// cost. A second dialog on top of it would only alarm; the marker is cleared either way.
					const recovered = await recoveryRef.current
					if (recovered === 0) dialog.message(m.crashedRecently())
					await invoke('rename_crash_file')
				}
			} catch (error) {
				console.error(error)
			}
		}

		/** A truncated or corrupt file is not a model, so say so instead of letting server fail on it. */
		function reportCorruptModels(corrupt: InstalledModel[]) {
			for (const model of corrupt) {
				console.error(`corrupt model file ${model.path}: ${model.reason}`)
				toast.error(m.modelFileCorrupt(), {
					description: m.modelFileCorruptDescription({ name: model.name }),
					action: {
						label: m.reDownload(),
						// Re-downloading writes over the broken file rather than beside it.
						onClick: () => navigate('/setup', { state: { replacePath: model.path } }),
					},
				})
			}
		}

		async function checkModelExists() {
			try {
				const modelsFolder = await invoke<string>('get_models_folder')
				// Leftover `.part` files are left alone: downloads resume from them, and one may be live.
				const installed = await listInstalledModels(modelsFolder)
				const models = installed.filter((model) => model.valid)
				reportCorruptModels(installed.filter((model) => !model.valid))
				if (models.length === 0) {
					preference.setModelPath(null)
					if (!preference.skippedSetup) {
						navigate('/setup')
						return
					}
				} else if (!preference.modelPath || !models.some((model) => model.path === preference.modelPath)) {
					preference.setModelPath(models[0].path)
				}
				setModelChecked(true)
			} catch (error) {
				console.error(error)
				navigate('/setup')
			}
		}

		// The window is not shown from here: whether it starts visible, hidden (launch at login) or
		// behind other apps (after an update) is decided once, where it is created (setup.rs).
		void checkIfCrashedRecently()
		void checkModelExists()
	}, [])

	// Results persist the moment they exist, so closing only warns when something would
	// actually be lost: a run in flight, or finished results that never reached disk
	// (saving disabled or failed).
	const hasUnsavedResults = queue.jobs.some(hasUnsavedText)
	const recordingGuard = useMemo(
		() => ({ isLive: () => isLive(recordingController.getSnapshot().phase), stopAndSave: recordingController.stopAndSave }),
		[recordingController],
	)
	useConfirmExit(preference.closeToTray, queue.running || hasUnsavedResults, recordingGuard)

	// Home is where nothing is selected: the queue may well be working behind it.
	const mode: SessionMode = !queue.selectedJob ? 'idle' : queue.running || queue.jobs.some((job) => job.status === 'queued') ? 'working' : 'done'

	const value = useMemo<Session>(
		() => ({
			mode,
			queue,
			timeLeft,
			batchTimeLeft,
			fasterModel,
			summaries,
			preference,
			dragging,
			panel,
			setPanel,
			recording,
			recoveredRecordings,
			dismissRecoveredRecording,
			link,
			collectingFolder,
			browse,
			startNew,
		}),
		[
			mode,
			queue,
			timeLeft,
			batchTimeLeft,
			fasterModel,
			summaries,
			preference,
			dragging,
			panel,
			recording,
			recoveredRecordings,
			dismissRecoveredRecording,
			link,
			collectingFolder,
			browse,
			startNew,
		],
	)

	return <SessionContext.Provider value={value}>{children}</SessionContext.Provider>
}
