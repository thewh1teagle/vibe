import { emit, listen } from '@tauri-apps/api/event'
import { isRegistered, register, unregister } from '@tauri-apps/plugin-global-shortcut'
import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from 'react'
import { toast } from 'sonner'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { usePersisted } from '~/lib/config-store'
import { getDefaultRecordingShortcut } from '~/lib/config'
import type { MeetingRecordingOptions } from '~/lib/meeting-prompt'
import { m } from '~/paraglide/messages.js'
import { useHotkeyProvider } from './hotkey'
import { useRecordingController } from './recording'

interface RecordingShortcutContextValue {
	recordingShortcutEnabled: boolean
	setRecordingShortcutEnabled: (enabled: boolean) => void
	recordingShortcut: string
	setRecordingShortcut: (shortcut: string) => void
	/** Suspend the registered shortcut while ShortcutRecorder captures a replacement. */
	setRecordingShortcutCapturing: (capturing: boolean) => void
}

const RecordingShortcutContext = createContext<RecordingShortcutContextValue | null>(null)

export function useRecordingShortcut() {
	const context = useContext(RecordingShortcutContext)
	if (!context) throw new Error('useRecordingShortcut must be used inside <RecordingShortcutProvider>')
	return context
}

function errorDescription(error: unknown) {
	return error instanceof Error ? error.message : String(error)
}

export function RecordingShortcutProvider({ children }: { children: ReactNode }) {
	const dictation = useHotkeyProvider()
	const controller = useRecordingController()
	const [recordingShortcutEnabled, setRecordingShortcutEnabled] = usePersisted(CONFIG_KEYS.recordingShortcutEnabled, false)
	const [recordingShortcut, setRecordingShortcut] = usePersisted(CONFIG_KEYS.recordingShortcut, getDefaultRecordingShortcut())
	const [capturing, setCapturing] = useState(false)
	const pressedRef = useRef(false)
	const registeredRef = useRef<string | null>(null)
	const registrationQueueRef = useRef<Promise<void>>(Promise.resolve())

	/**
	 * One key, one recording: it stops whatever is recording (however it was started) and otherwise
	 * starts exactly what the Record tab would, through the same resolver as its button.
	 */
	const toggleRecording = useCallback(() => {
		const { phase } = controller.getSnapshot()
		if (phase === 'recording') void controller.stop()
		else if (phase === 'idle') void controller.start('shortcut')
	}, [controller])

	// The meeting prompt lives in its own window; it asks this one to record, with its ticked sources.
	useEffect(() => {
		const unlisten = listen<MeetingRecordingOptions>('meeting-prompt-start-recording', async ({ payload }) => {
			const started = await controller.start('meeting', { choice: payload })
			await emit('meeting-prompt-recording-result', { started })
		})
		return () => {
			unlisten.then((dispose) => dispose())
		}
	}, [controller])

	useEffect(() => {
		let cancelled = false

		async function releaseRegisteredShortcut() {
			const registered = registeredRef.current
			if (!registered) return
			try {
				if (await isRegistered(registered)) await unregister(registered)
			} catch (error) {
				console.error('Failed to unregister recording shortcut:', error)
			} finally {
				if (registeredRef.current === registered) registeredRef.current = null
			}
		}

		async function registerShortcut() {
			pressedRef.current = false
			await releaseRegisteredShortcut()
			if (!recordingShortcutEnabled || capturing || dictation.isHotkeyRecording || !recordingShortcut || cancelled) return
			try {
				await register(recordingShortcut, (event) => {
					if (event.state === 'Released') {
						pressedRef.current = false
						return
					}
					if (pressedRef.current) return
					pressedRef.current = true
					toggleRecording()
				})
				if (cancelled) {
					await unregister(recordingShortcut)
					return
				}
				registeredRef.current = recordingShortcut
			} catch (error) {
				console.error('Failed to register recording shortcut:', error)
				toast.error(m.recordingShortcutRegistrationFailed(), { description: errorDescription(error) })
			}
		}

		registrationQueueRef.current = registrationQueueRef.current.then(registerShortcut, registerShortcut)
		return () => {
			cancelled = true
			registrationQueueRef.current = registrationQueueRef.current.then(releaseRegisteredShortcut)
		}
	}, [capturing, dictation.isHotkeyRecording, recordingShortcut, recordingShortcutEnabled, toggleRecording])

	const setRecordingShortcutCapturing = useCallback((next: boolean) => {
		setCapturing(next)
		if (!next) return
		registrationQueueRef.current = registrationQueueRef.current.then(async () => {
			const registered = registeredRef.current
			if (!registered) return
			try {
				if (await isRegistered(registered)) await unregister(registered)
			} catch (error) {
				console.error('Failed to release recording shortcut for capture:', error)
			} finally {
				if (registeredRef.current === registered) registeredRef.current = null
			}
		})
	}, [])

	return (
		<RecordingShortcutContext.Provider
			value={{
				recordingShortcutEnabled,
				setRecordingShortcutEnabled,
				recordingShortcut,
				setRecordingShortcut,
				setRecordingShortcutCapturing,
			}}>
			{children}
		</RecordingShortcutContext.Provider>
	)
}
