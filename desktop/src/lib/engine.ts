import { invoke } from '@tauri-apps/api/core'
import { useSyncExternalStore } from 'react'

/** Whether the transcription engine (the `vibe-server` sidecar) is where the app expects it. */
export interface EngineStatus {
	present: boolean
	/** Folder the engine is looked for in. */
	dir: string
	ffmpegPresent: boolean
}

export function engineStatus() {
	return invoke<EngineStatus>('engine_status')
}

/** True when an Intel build runs translated on an Apple silicon Mac. */
export function isRosetta() {
	return invoke<boolean>('is_rosetta')
}

// One flag for "the engine is missing", raised at launch or by a transcription that hit it, and
// shown by one dialog. Outside React because the queue raises it from a plain async loop.
let missing = false
const listeners = new Set<() => void>()

export function reportEngineMissing(next = true) {
	if (missing === next) return
	missing = next
	for (const listener of listeners) listener()
}

function subscribe(listener: () => void) {
	listeners.add(listener)
	return () => {
		listeners.delete(listener)
	}
}

export function useEngineMissing() {
	return useSyncExternalStore(subscribe, () => missing)
}

/** Ask once at launch. A failed check says nothing: a missing command is not a missing engine. */
export async function checkEngineAtLaunch() {
	try {
		const status = await engineStatus()
		if (!status.present) reportEngineMissing()
	} catch (error) {
		console.error('could not check the transcription engine:', error)
	}
}
