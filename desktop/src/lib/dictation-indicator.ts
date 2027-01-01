import { invoke } from '@tauri-apps/api/core'

export type DictationIndicatorStatus = 'recording' | 'transcribing' | 'completed' | 'error'

export interface DictationIndicatorState {
	sessionId: number
	status: DictationIndicatorStatus
	output?: 'clipboard' | 'type' | 'both'
	message?: string
	/** While recording: the microphone that stands in for the one that was asked for. */
	replacementMicrophone?: string
}

let lastRequest: Promise<unknown> = Promise.resolve()

/**
 * One request at a time, in the order they were made. The commands are async, so the backend may
 * run two that are in flight together in either order, and an old state could then stay on screen.
 */
function inOrder<T>(request: () => Promise<T>): Promise<T> {
	const result = lastRequest.then(request)
	lastRequest = result.catch(() => undefined)
	return result
}

export const getDictationIndicatorEnabled = () => invoke<boolean>('get_dictation_indicator_enabled')
export const setDictationIndicatorEnabled = (enabled: boolean) => inOrder(() => invoke<void>('set_dictation_indicator_enabled', { enabled }))
export const getDictationIndicatorState = () => invoke<DictationIndicatorState | null>('get_dictation_indicator_state')

export async function showDictationIndicator(state: DictationIndicatorState) {
	try {
		await inOrder(() => invoke<void>('show_dictation_indicator', { state }))
	} catch (error) {
		console.error('Could not show dictation indicator:', error)
	}
}

export async function hideDictationIndicator(sessionId: number) {
	try {
		await inOrder(() => invoke<void>('hide_dictation_indicator', { sessionId }))
	} catch (error) {
		console.error('Could not hide dictation indicator:', error)
	}
}
