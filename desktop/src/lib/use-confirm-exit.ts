import { useEffect } from 'react'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { ask } from '@tauri-apps/plugin-dialog'
import { exit } from '@tauri-apps/plugin-process'
import { m } from '~/paraglide/messages.js'
import { UnlistenFn } from '@tauri-apps/api/event'

/** A recording in progress, as far as closing the window cares. */
export interface RecordingExitGuard {
	isLive: () => boolean
	/** Stop, and resolve once the project is saved; false when the recording could not be stopped. */
	stopAndSave: () => Promise<boolean>
}

/**
 * Owns what the window's close button does. With "keep running in the tray" on, closing hides the
 * window and the app stays alive for global dictation; otherwise it exits, asking first when a
 * transcription would be lost. A live recording is asked about first: it is stopped and saved before
 * the app goes, or it keeps recording and the app stays. Quitting from the tray goes through
 * `app.exit` and never lands here; the recorder flushes what it has on that path.
 */
export function useConfirmExit(closeToTray: boolean, shouldConfirm: boolean, recording?: RecordingExitGuard) {
	useEffect(() => {
		let unlistenFn: UnlistenFn | null = null
		const currentWindow = getCurrentWebviewWindow()
		currentWindow
			.onCloseRequested(async (event) => {
				if (closeToTray) {
					event.preventDefault()
					// Leaving the window open is the safer failure: quitting unasked would lose work.
					await currentWindow.hide().catch((error) => console.error('failed to hide the window:', error))
					return
				}
				if (recording?.isLive()) {
					event.preventDefault()
					const stopAndSave = await ask(m.recordingQuitBody(), {
						title: m.recordingQuitTitle(),
						kind: 'warning',
						okLabel: m.recordingQuitStopAndSave(),
						cancelLabel: m.recordingQuitKeep(),
					})
					// "Keep recording", or a recording that would not stop: stay open rather than lose it.
					if (!stopAndSave || !(await recording.stopAndSave())) return
					if (!shouldConfirm || (await confirm(m.confirmExit()))) await exit(0)
					return
				}
				if (shouldConfirm) {
					event.preventDefault()
					if (await confirm(m.confirmExit())) {
						await exit(0)
					}
				} else {
					await exit(0)
				}
			})
			.then((unlisten) => {
				unlistenFn = unlisten
			})
		return () => unlistenFn?.()
	}, [closeToTray, shouldConfirm, recording])
}
