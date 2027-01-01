import { invoke } from '@tauri-apps/api/core'
import { appLocalDataDir, join } from '@tauri-apps/api/path'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { platform } from '@tauri-apps/plugin-os'
import { createContext, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from 'react'
import { toast } from 'sonner'
import { resolveRecordingSources, warnDeviceFallback, warnStartFallbacks, type AudioDevice, type RecordingSourceChoice } from '~/lib/audio'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { readConfig, writeConfigNow } from '~/lib/config-store'
import { dictationSession } from '~/lib/dictation-session'
import { KEEP_AWAKE, startKeepAwake, stopKeepAwake } from '~/lib/keep-awake'
import { notify } from '~/lib/notify'
import { ensureSystemAudioPermission } from '~/lib/permissions'
import * as recorder from '~/lib/recorder'
import { createRecordingController, isLive, type RecordingController, type RecordingLevels, type RecordingSnapshot } from '~/lib/recording-controller'
import { saveRecordingProject } from '~/lib/recording-save'
import { ErrorModalContext } from './error-modal'
import { usePreferenceProvider } from './preference'

const RecordingContext = createContext<RecordingController | null>(null)

/** The devices a recording would use right now: one call for the button, the shortcut and the meeting prompt. */
export async function loadRecordingSources(choice?: RecordingSourceChoice) {
	const devices = await invoke<AudioDevice[]>('get_audio_devices')
	return resolveRecordingSources(
		devices,
		{
			inputId: readConfig<string | null>(CONFIG_KEYS.inputDeviceId, null),
			outputId: readConfig<string | null>(CONFIG_KEYS.outputDeviceId, null),
			inputName: readConfig<string | null>(CONFIG_KEYS.inputDeviceName, null),
			outputName: readConfig<string | null>(CONFIG_KEYS.outputDeviceName, null),
		},
		{ platform: platform(), choice },
	)
}

async function isMainWindowVisible() {
	const current = getCurrentWindow()
	return (await current.isVisible()) && !(await current.isMinimized()) && (await current.isFocused())
}

/**
 * Owns recording for the whole app: it sits above the routes, so a recording outlives the page it
 * was started from, and whichever page is showing only renders what this holds.
 */
export function RecordingProvider({ children }: { children: ReactNode }) {
	const preference = usePreferenceProvider()
	const preferenceRef = useRef(preference)
	preferenceRef.current = preference
	const { setState: setErrorModal } = useContext(ErrorModalContext)
	const errorModalRef = useRef(setErrorModal)
	errorModalRef.current = setErrorModal

	const [controller] = useState(() =>
		createRecordingController({
			recorder: {
				start: recorder.startRecord,
				stop: recorder.stopRecording,
				pause: recorder.pauseRecording,
				resume: recorder.resumeRecording,
				state: recorder.recordingState,
				complete: recorder.completeRecording,
				listInterrupted: recorder.listInterruptedRecordings,
				recover: recorder.recoverRecording,
				listen: recorder.listenRecorder,
			},
			loadSources: loadRecordingSources,
			ensureSystemAudioPermission,
			keepAwake: { hold: () => void startKeepAwake(KEEP_AWAKE.record), release: () => void stopKeepAwake(KEEP_AWAKE.record) },
			dictation: dictationSession,
			keptSessions: {
				list: () => {
					const stored = readConfig<unknown>(CONFIG_KEYS.keptRecordingSessions, [])
					return Array.isArray(stored) ? stored.filter((id): id is string => typeof id === 'string') : []
				},
				set: (sessionIds) => void writeConfigNow(CONFIG_KEYS.keptRecordingSessions, sessionIds).catch(console.error),
			},
			isWindowVisible: isMainWindowVisible,
			notify: (title, body) => void notify(title, body),
			toast: {
				success: (title, options) => void toast.success(title, { position: 'bottom-center', ...options }),
				info: (title, options) => void toast.info(title, { position: 'bottom-center', ...options }),
				warning: (title, options) => void toast.warning(title, { position: 'bottom-center', ...options }),
				error: (title, options) => void toast.error(title, { position: 'bottom-center', ...options }),
			},
			deviceFallback: warnDeviceFallback,
			startFallbacks: warnStartFallbacks,
			reportError: (message) => errorModalRef.current?.({ log: message, open: true }),
			saveProject: (finish) => {
				const current = preferenceRef.current
				return saveRecordingProject(finish, { projectsPath: current.projectsPath, language: current.modelOptions.lang, modelPath: current.modelPath })
			},
			sessionFolder: async (sessionId) => join(await appLocalDataDir(), 'recordings', sessionId),
		}),
	)

	useEffect(() => {
		controller.init()
		return () => controller.dispose()
	}, [controller])

	return <RecordingContext.Provider value={controller}>{children}</RecordingContext.Provider>
}

export function useRecordingController() {
	const controller = useContext(RecordingContext)
	if (!controller) throw new Error('useRecordingController must be used inside <RecordingProvider>')
	return controller
}

/** Phase, session and sources: changes a few times per recording. */
export function useRecordingState(): RecordingSnapshot & { live: boolean } {
	const controller = useRecordingController()
	const snapshot = useSyncExternalStore(controller.subscribe, controller.getSnapshot)
	return useMemo(() => ({ ...snapshot, live: isLive(snapshot.phase) }), [snapshot])
}

/** Levels and the recorder's clock: changes ten times a second, so only meters should read it. */
export function useRecordingLevels(): RecordingLevels {
	const controller = useRecordingController()
	return useSyncExternalStore(controller.subscribeLevels, controller.getLevels)
}

/** Whole seconds recorded; runs between statuses, and stands still while paused or saving. */
export function useRecordingElapsed(): number {
	const controller = useRecordingController()
	const { phase, paused } = useRecordingState()
	const [seconds, setSeconds] = useState(0)

	useEffect(() => {
		const read = () => {
			const { elapsedMs, at } = controller.getLevels()
			const current = controller.getSnapshot()
			const running = current.phase === 'recording' && !current.paused
			setSeconds(Math.floor((elapsedMs + (running ? Date.now() - at : 0)) / 1000))
		}
		read()
		if (phase !== 'recording') return
		const timer = window.setInterval(read, 250)
		return () => window.clearInterval(timer)
	}, [controller, phase, paused])

	return seconds
}
