import { ReactNode, createContext, useContext, useEffect, useRef, useState, useCallback } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { notify } from '~/lib/notify'
import { listen } from '@tauri-apps/api/event'
import { register, unregister, isRegistered } from '@tauri-apps/plugin-global-shortcut'
import * as clipboard from '@tauri-apps/plugin-clipboard-manager'
import { errorCode, newAttemptId, trackTranscribeFailed, trackTranscribeStarted, trackTranscribeSucceeded } from '~/lib/analytics'
import { AudioDevice, selectInputDevice, warnStartFallbacks, type StartRecordOutcome } from '~/lib/audio'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { applyDictionaryToText } from '~/lib/dictionary'
import { rememberGpuOutOfMemory, runsOnCpuHere } from '~/lib/gpu-memory'
import { dictationSession } from '~/lib/dictation-session'
import { discardRecording, parseRecordError, RECORD_EVENTS, recordingState, stopRecording, type RecordFinishEvent } from '~/lib/recorder'
import { readConfig, usePersisted } from '~/lib/config-store'
import { createClient, fillPrompt } from '~/lib/ai'
import { withoutUnsupportedOptions } from '~/lib/model'
import { saveRecordingProject, type SavedRecordingFiles } from '~/lib/recording-save'
import { preflight } from '~/lib/run-preflight'
import { isUserError, serverErrorCodes } from '~/lib/server-errors'
import * as transcript from '~/lib/transcript'
import { notifyTranscriptsChanged } from '~/lib/transcripts-store'
import { usePreferenceProvider } from '~/providers/preference'
import { m } from '~/paraglide/messages.js'
import { getDictationIndicatorEnabled, hideDictationIndicator, showDictationIndicator, type DictationIndicatorState } from '~/lib/dictation-indicator'
import * as config from '~/lib/config'

// Lives in lib/config so modules without a React dependency (the agent skill) can read the default.
export const getDefaultHotkeyShortcut = config.getDefaultHotkeyShortcut

export type HotkeyOutputMode = 'clipboard' | 'type' | 'both'
export type HotkeyActivationMode = 'push-to-talk' | 'toggle'

interface HotkeyContextType {
	hotkeyEnabled: boolean
	setHotkeyEnabled: (enabled: boolean) => void
	hotkeyShortcut: string
	hotkeyShortcutRegistered: boolean
	hotkeyShortcutError: string | null
	setHotkeyShortcut: (shortcut: string) => void
	/** While true the shortcut is unregistered, so recording a new one cannot trigger dictation. */
	setHotkeyCapturing: (capturing: boolean) => void
	hotkeyOutputMode: HotkeyOutputMode
	setHotkeyOutputMode: (mode: HotkeyOutputMode) => void
	hotkeyActivationMode: HotkeyActivationMode
	setHotkeyActivationMode: (mode: HotkeyActivationMode) => void
	hotkeyNormalizeOutput: boolean
	setHotkeyNormalizeOutput: (enabled: boolean) => void
	isHotkeyRecording: boolean
}

const HotkeyContext = createContext<HotkeyContextType | null>(null)

export function useHotkeyProvider() {
	return useContext(HotkeyContext) as HotkeyContextType
}

function getErrorMessage(error: unknown): string {
	if (error instanceof Error) return error.message
	if (typeof error === 'object' && error !== null && 'message' in error) {
		const message = (error as { message?: unknown }).message
		if (typeof message === 'string') return message
	}
	return String(error)
}

function getErrorCode(error: unknown): string | undefined {
	if (typeof error === 'object' && error !== null && 'code' in error) {
		const code = (error as { code?: unknown }).code
		if (typeof code === 'string') return code
	}
	return undefined
}

/** Someone is waiting for the dictated text, so a missing support file gets this long. */
const DOWNLOAD_LIMIT_MS = 10_000

/** A notification for what the dictation indicator says, when the user has turned the indicator off. */
async function notifyWithoutIndicator(message: string) {
	if (await getDictationIndicatorEnabled().catch(() => false)) return
	await notify('Vibe', message)
}

export function HotkeyProvider({ children }: { children: ReactNode }) {
	const preference = usePreferenceProvider()
	const preferenceRef = useRef(preference)

	const [hotkeyEnabled, setHotkeyEnabled] = usePersisted(CONFIG_KEYS.hotkeyEnabled, false)
	const [hotkeyShortcut, setHotkeyShortcut] = usePersisted(CONFIG_KEYS.hotkeyShortcut, getDefaultHotkeyShortcut())
	const [hotkeyCapturing, setHotkeyCapturingState] = useState(false)
	const [shortcutRegistration, setShortcutRegistration] = useState<{ shortcut: string; error: string | null } | null>(null)
	const [hotkeyOutputMode, setHotkeyOutputMode] = usePersisted<HotkeyOutputMode>(CONFIG_KEYS.hotkeyOutputMode, 'clipboard')
	const [hotkeyActivationMode, setHotkeyActivationMode] = usePersisted<HotkeyActivationMode>(CONFIG_KEYS.hotkeyActivationMode, 'push-to-talk')
	const shortcutOperationRef = useRef<Promise<void>>(Promise.resolve())
	const [hotkeyNormalizeOutput, setHotkeyNormalizeOutput] = usePersisted(CONFIG_KEYS.hotkeyNormalizeOutput, true)
	const [isHotkeyRecording, setIsHotkeyRecording] = useState(false)

	const isHotkeyRecordingRef = useRef(false)
	const isStartingRef = useRef(false)
	const isStoppingRef = useRef(false)
	/** Push-to-talk released before the capture had started: stop as soon as it has. */
	const stopRequestedRef = useRef(false)
	const shortcutPressedRef = useRef(false)
	const hotkeyOutputModeRef = useRef(hotkeyOutputMode)
	const hotkeyNormalizeOutputRef = useRef(hotkeyNormalizeOutput)
	const registeredShortcutRef = useRef<string | null>(null)
	const indicatorSessionRef = useRef(0)
	const indicatorTimerRef = useRef<number | null>(null)

	const showIndicator = useCallback((status: DictationIndicatorState['status'], details: Omit<DictationIndicatorState, 'sessionId' | 'status'> = {}) => {
		if (indicatorTimerRef.current) window.clearTimeout(indicatorTimerRef.current)
		showDictationIndicator({ sessionId: indicatorSessionRef.current, status, ...details })
	}, [])

	const finishIndicator = useCallback(
		(status: 'completed' | 'error', details: { output?: HotkeyOutputMode; message?: string } = {}) => {
			const sessionId = indicatorSessionRef.current
			showIndicator(status, details)
			indicatorTimerRef.current = window.setTimeout(() => hideDictationIndicator(sessionId), status === 'error' ? 3500 : 1500)
		},
		[showIndicator],
	)

	useEffect(() => {
		preferenceRef.current = preference
	}, [preference])

	useEffect(() => {
		hotkeyOutputModeRef.current = hotkeyOutputMode
	}, [hotkeyOutputMode])

	useEffect(() => {
		hotkeyNormalizeOutputRef.current = hotkeyNormalizeOutput
	}, [hotkeyNormalizeOutput])

	/** Every dictation state back to "nothing is going on". */
	const releaseDictation = useCallback(() => {
		dictationSession.end()
		isStartingRef.current = false
		isStoppingRef.current = false
		stopRequestedRef.current = false
		isHotkeyRecordingRef.current = false
		setIsHotkeyRecording(false)
	}, [])

	const stopDictation = useCallback(async () => {
		// Only a capture this dictation started itself is ever stopped: `stop_recording` stops whatever
		// is live, and a key-up after a failed start must not end somebody's recording.
		if (!isHotkeyRecordingRef.current || isStoppingRef.current) return
		isStoppingRef.current = true
		try {
			await stopRecording()
		} catch (error) {
			isStoppingRef.current = false
			throw error
		}
	}, [])

	const handleHotkeyDown = useCallback(async () => {
		if (isHotkeyRecordingRef.current || isStartingRef.current || isStoppingRef.current || dictationSession.isActive()) return
		isStartingRef.current = true
		stopRequestedRef.current = false
		let begun = false
		try {
			// The recorder is busy with a recording: leave it, and every flag, exactly as they are.
			if ((await recordingState()).state !== 'idle') return
			const devices = await invoke<AudioDevice[]>('get_audio_devices')
			const input = selectInputDevice(devices, readConfig<string | null>(CONFIG_KEYS.inputDeviceId, null))
			if (!input) {
				console.error('No input device found')
				return
			}

			begun = true
			dictationSession.begin()
			setIsHotkeyRecording(true)

			const outcome = await invoke<StartRecordOutcome>('start_record', {
				devices: [input],
				recordingName: null,
				// A dictation is not a recording to keep: no indicator, never offered for recovery.
				ephemeral: true,
			})
			warnStartFallbacks(outcome)
			// The recorder runs one session at a time and this start succeeded, so the live one is ours.
			const started = await recordingState()
			if (started.state === 'idle' || !started.sessionId) throw new Error('the dictation capture ended as soon as it started')
			dictationSession.claim(started.sessionId)
			isHotkeyRecordingRef.current = true
			indicatorSessionRef.current += 1
			// The toast is in the main window, which someone dictating into another app does not see.
			const replacement = outcome.deviceFallbacks.find((fallback) => fallback.isInput)
			showIndicator('recording', { replacementMicrophone: replacement?.used })
			if (replacement) void notifyWithoutIndicator(`${m.recordingDeviceNotOpenedTitle()}: ${replacement.used}`)
		} catch (error) {
			console.error('Hotkey start_record error:', error)
			if (begun) releaseDictation()
		} finally {
			isStartingRef.current = false
		}
		if (stopRequestedRef.current) {
			stopRequestedRef.current = false
			await stopDictation()
		}
	}, [releaseDictation, showIndicator, stopDictation])

	const handleHotkeyUp = useCallback(async () => {
		if (isStartingRef.current) {
			stopRequestedRef.current = true
			return
		}
		await stopDictation()
	}, [stopDictation])

	// Listen for record_finish and process when hotkey-triggered
	useEffect(() => {
		const unlisten = listen<RecordFinishEvent>(RECORD_EVENTS.finish, async (event) => {
			const { path, sessionId, recovered } = event.payload
			// Only this dictation's own capture: a recording (or a recovered one) that finishes while
			// dictation is active belongs to the recording controller, and must never be discarded here.
			if (recovered || !sessionId || sessionId !== dictationSession.current()) return

			showIndicator('transcribing')

			// Dictation is a transcription like any other: one start, one terminal event.
			const attemptId = newAttemptId()
			trackTranscribeStarted('hotkey', path, attemptId)
			let transcribed = false
			let keepCapture = false
			try {
				const modelPath = preferenceRef.current.modelPath
				if (!modelPath) {
					throw new Error('No model selected')
				}
				const wanted = { ...preferenceRef.current, stableTimestampsEnabled: false }
				// Not AbortSignal.timeout: older system webviews lack it.
				const limit = new AbortController()
				const timer = setTimeout(() => limit.abort(), DOWNLOAD_LIMIT_MS)
				const checked = await preflight(wanted, (message) => void notify('Vibe', message), limit.signal)
				clearTimeout(timer)
				if ('stop' in checked) throw new Error(checked.stop)
				const capabilities = checked.preference.modelMetadata?.capabilities

				const { gpuDevice, unloadTimeoutMinutes } = preferenceRef.current
				const onCpu = preferenceRef.current.noGpu || runsOnCpuHere(modelPath)
				const loadModel = (noGpu: boolean) => invoke('load_model', { modelPath, gpuDevice, noGpu, unloadTimeoutMinutes })
				await loadModel(onCpu)
				const requiresVad = capabilities?.requires_vad ?? false
				const modelsFolder = requiresVad ? await invoke<string>('get_models_folder') : null
				const options = {
					path,
					...withoutUnsupportedOptions(preferenceRef.current.modelOptions, capabilities),
					...(requiresVad ? { vad_model: `${modelsFolder}/${config.vadModelFilename}` } : {}),
				}
				const startedAt = performance.now()
				const transcribe = () => invoke<transcript.Transcript>('transcribe', { options, transcriptionId: `hotkey-${crypto.randomUUID()}` })
				const res = await transcribe().catch(async (error) => {
					// Like the queue: the GPU has no room for this model, so it runs on the CPU, now and later.
					if (onCpu || getErrorCode(error) !== serverErrorCodes.GPU_OUT_OF_MEMORY) throw error
					await loadModel(true)
					rememberGpuOutOfMemory(modelPath)
					void notify('Vibe', m.gpuFailureRemembered())
					return transcribe()
				})
				transcribed = true
				trackTranscribeSucceeded('hotkey', {
					attemptId,
					durationSeconds: Math.round((performance.now() - startedAt) / 1000),
					segmentsCount: res.segments.length,
				})
				// Before the AI clean-up, so it works on the right names.
				let resultText = applyDictionaryToText(transcript.asText(res.segments, m.speakerPrefix()), preferenceRef.current.dictionary)

				// The dictation clean-up task has its own prompt; the summary prompt never touches
				// dictated text. When the model fails or answers nothing, the raw words still land.
				const { connection, tasks } = preferenceRef.current.ai
				if (tasks.dictation.enabled && resultText.trim()) {
					try {
						const cleaned = await createClient(connection).ask(fillPrompt(tasks.dictation.prompt, { text: resultText }))
						if (cleaned.trim()) resultText = cleaned
					} catch (e) {
						console.error('dictation clean-up failed, using the raw text:', e)
					}
				}

				resultText = hotkeyNormalizeOutputRef.current ? transcript.normalizeWhitespace(resultText) : resultText.trim()
				// Output result
				const output = hotkeyOutputModeRef.current
				if (output === 'both') {
					// Copied first, so text typed into the wrong place can still be pasted; the copy is the
					// safety net, and losing it must not stop the typing.
					await clipboard.writeText(resultText).catch((error) => console.error('could not copy the dictated text:', error))
				}
				if (output === 'type' || output === 'both') {
					await invoke('type_text', { text: resultText })
				} else {
					await clipboard.writeText(resultText)
					await notify('Vibe', m.hotkeyTranscriptionCopied())
				}
				finishIndicator('completed', { output })
			} catch (error) {
				console.error('Hotkey transcription error:', error)
				const message = getErrorMessage(error)
				// Dictation has no cancel and no error modal, so the failure event is the only trace it leaves.
				// Anything that goes wrong after the transcript is in hand already reported its success.
				if (!transcribed) {
					const code = getErrorCode(error)
					trackTranscribeFailed('hotkey', path, {
						attemptId,
						errorCode: errorCode(error),
						errorMessage: message,
						userError: Boolean(code && isUserError(code)),
					})
				}
				finishIndicator('error', { message })
				// The words exist only in this capture: keep it as a recording to transcribe later, unless
				// the user does not want Vibe to save anything.
				let saved: SavedRecordingFiles | null = null
				if (!transcribed && preferenceRef.current.saveTranscripts) {
					const { projectsPath, modelOptions, modelPath } = preferenceRef.current
					saved = await saveRecordingProject(event.payload, { projectsPath, modelPath, language: modelOptions.lang })
					keepCapture = !saved
					if (saved) notifyTranscriptsChanged()
				}
				await notify(saved ? m.recordingSavedTitle() : 'Vibe', message)
				if (saved?.usedDefaultFolder) await notify(m.recordingSavedToDefaultFolder(), m.recordingSavedToDefaultFolderInfo())
				if (keepCapture) await notify(m.recordingSaveFailed(), m.recordingSaveFailedInfo({ path }))
			} finally {
				releaseDictation()
				// Once the text is out, or the audio is a project, nothing of the session is kept,
				// so it can never come back later as an "interrupted recording".
				if (!keepCapture) void discardRecording(sessionId).catch((error) => console.error('could not discard the dictation capture:', error))
			}
		})

		return () => {
			unlisten.then((fn) => fn())
		}
	}, [finishIndicator, releaseDictation, showIndicator])

	useEffect(() => {
		const unlisten = listen<unknown>(RECORD_EVENTS.error, ({ payload }) => {
			const failure = parseRecordError(payload)
			// Another session's failure (a recording, a recovery) is not this dictation's.
			if (!failure.sessionId || failure.sessionId !== dictationSession.current()) return
			const message = failure.message || m.error()
			finishIndicator('error', { message })
			void notify('Vibe', message)
			releaseDictation()
		})
		return () => {
			unlisten.then((dispose) => dispose())
		}
	}, [finishIndicator, releaseDictation])

	useEffect(
		() => () => {
			if (indicatorTimerRef.current) window.clearTimeout(indicatorTimerRef.current)
		},
		[],
	)

	// Register/unregister shortcut
	useEffect(() => {
		let cancelled = false

		async function setupShortcut() {
			if (!cancelled) setShortcutRegistration(null)
			shortcutPressedRef.current = false
			// Unregister previous shortcut
			if (registeredShortcutRef.current) {
				try {
					if (await isRegistered(registeredShortcutRef.current)) {
						await unregister(registeredShortcutRef.current)
					}
				} catch (e) {
					console.error('Failed to unregister shortcut:', e)
				}
				registeredShortcutRef.current = null
			}

			if (!hotkeyEnabled || hotkeyCapturing || !hotkeyShortcut || cancelled) return

			try {
				await register(hotkeyShortcut, (event) => {
					if (hotkeyActivationMode === 'toggle') {
						if (event.state === 'Released') {
							shortcutPressedRef.current = false
							return
						}
						if (shortcutPressedRef.current) return
						shortcutPressedRef.current = true
						if (isHotkeyRecordingRef.current || isStartingRef.current) handleHotkeyUp()
						else handleHotkeyDown()
					} else if (event.state === 'Pressed') {
						handleHotkeyDown()
					} else if (event.state === 'Released') {
						handleHotkeyUp()
					}
				})
				if (cancelled) {
					await unregister(hotkeyShortcut)
					return
				}
				registeredShortcutRef.current = hotkeyShortcut
				setShortcutRegistration({ shortcut: hotkeyShortcut, error: null })
			} catch (e) {
				console.error('Failed to register shortcut:', e)
				if (!cancelled) setShortcutRegistration({ shortcut: hotkeyShortcut, error: getErrorMessage(e) })
			}
		}

		shortcutOperationRef.current = shortcutOperationRef.current.then(setupShortcut, setupShortcut)

		return () => {
			cancelled = true
			shortcutOperationRef.current = shortcutOperationRef.current.then(async () => {
				const shortcut = registeredShortcutRef.current
				if (!shortcut) return
				try {
					if (await isRegistered(shortcut)) await unregister(shortcut)
				} catch (error) {
					console.error('Failed to unregister shortcut:', error)
				} finally {
					if (registeredShortcutRef.current === shortcut) registeredShortcutRef.current = null
				}
			})
		}
	}, [hotkeyEnabled, hotkeyCapturing, hotkeyShortcut, hotkeyActivationMode, handleHotkeyDown, handleHotkeyUp])

	/**
	 * A registered global shortcut is swallowed system-wide — the settings recorder would never see
	 * the very combo it is trying to replace. Release it the moment capture starts instead of waiting
	 * for the registration effect to catch up.
	 */
	const setHotkeyCapturing = useCallback((capturing: boolean) => {
		setHotkeyCapturingState(capturing)
		if (!capturing) return
		shortcutOperationRef.current = shortcutOperationRef.current.then(async () => {
			const shortcut = registeredShortcutRef.current
			if (!shortcut) return
			try {
				if (await isRegistered(shortcut)) await unregister(shortcut)
			} catch (error) {
				console.error('Failed to release shortcut for capture:', error)
			} finally {
				registeredShortcutRef.current = null
			}
		})
	}, [])

	const value: HotkeyContextType = {
		hotkeyEnabled,
		setHotkeyEnabled,
		hotkeyShortcut,
		setHotkeyShortcut,
		hotkeyShortcutRegistered: Boolean(
			hotkeyEnabled && !hotkeyCapturing && shortcutRegistration?.shortcut === hotkeyShortcut && shortcutRegistration.error === null,
		),
		hotkeyShortcutError: hotkeyEnabled && !hotkeyCapturing && shortcutRegistration?.shortcut === hotkeyShortcut ? shortcutRegistration.error : null,
		setHotkeyCapturing,
		hotkeyOutputMode,
		setHotkeyOutputMode,
		hotkeyActivationMode,
		setHotkeyActivationMode,
		hotkeyNormalizeOutput,
		setHotkeyNormalizeOutput,
		isHotkeyRecording,
	}

	return <HotkeyContext.Provider value={value}>{children}</HotkeyContext.Provider>
}
