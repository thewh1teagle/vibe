// Shared by the recording controller's test files: a controller wired to fakes.
import { vi } from 'vitest'
import { resolveRecordingSources, type AudioDevice, type RecordingSourceChoice, type StartRecordOutcome } from './audio'
import { createRecordingController, type RecordingDeps } from './recording-controller'
import type { RecorderListeners, RecorderState, RecordFinishEvent, SourceStatus } from './recorder'

export const mic: AudioDevice = { isDefault: true, isInput: true, id: 'coreaudio:mic', name: 'MacBook Pro Microphone' }
export const speakers: AudioDevice = { isDefault: true, isInput: false, id: 'coreaudio:out', name: 'AirPods Pro' }

export const live = (role: 'mic' | 'system', name: string, level = 0.5): SourceStatus => ({ role, name, state: 'live', level })

export function finishEvent(overrides: Partial<RecordFinishEvent> = {}): RecordFinishEvent {
	return {
		path: '/data/recordings/s1/2026-12-01 14-32-10.wav',
		name: '2026-12-01 14-32-10.wav',
		sessionId: 's1',
		startedAt: '2026-12-01T14:32:10+02:00',
		durationMs: 47 * 60_000,
		recovered: false,
		sources: [
			{ role: 'mic', name: mic.name, durationMs: 47 * 60_000, peak: 0.7, hadSignal: true },
			{ role: 'system', name: speakers.name, durationMs: 47 * 60_000, peak: 0.6, hadSignal: true },
		],
		...overrides,
	}
}

export function harness(
	options: {
		saved?: { inputId: string | null; outputId: string | null }
		devices?: AudioDevice[]
		kept?: string[]
		state?: RecorderState
		/** Resolves when the recorder's listeners are registered; immediately when left out. */
		listen?: () => Promise<void>
		onStateRead?: () => void
	} = {},
) {
	const calls: string[] = []
	let recorderListeners: RecorderListeners = {}
	/** `active` with no `sessionId` is a dictation that does not know its session yet. */
	const dictation = { active: false, sessionId: null as string | null, owned: new Set<string>() }
	let kept: string[] = options.kept ?? []
	let windowVisible = true
	let recorderState: RecorderState = options.state ?? { state: 'idle' }
	const toast = { success: vi.fn(), info: vi.fn(), warning: vi.fn(), error: vi.fn() }
	const notify = vi.fn()
	const reportError = vi.fn()
	const deviceFallback = vi.fn()
	const startFallbacks = vi.fn()
	const startImpl = vi.fn(async (_devices: AudioDevice[], _name: string | null): Promise<StartRecordOutcome> => ({ deviceFallbacks: [] }))
	const stopImpl = vi.fn(async () => undefined)
	const pauseImpl = vi.fn(async (): Promise<RecorderState> => ({ ...recorderState, paused: true }))
	const resumeImpl = vi.fn(async (): Promise<RecorderState> => ({ ...recorderState, paused: false }))
	const complete = vi.fn(async (_sessionId: string) => undefined)
	const recover = vi.fn(async (_sessionId: string) => undefined)
	const listInterrupted = vi.fn(async () => [] as Awaited<ReturnType<RecordingDeps['recorder']['listInterrupted']>>)
	const saveProject = vi.fn(async (finish: RecordFinishEvent) => ({
		record: { version: 1, name: `Record-${finish.name}`, sourcePath: '/projects/x/audio.wav', createdAt: finish.startedAt ?? '', segments: [] },
		recordPath: '/projects/x/transcript.vibe.json',
		mediaPath: '/projects/x/audio.wav',
		usedDefaultFolder: false,
	})) as unknown as ReturnType<typeof vi.fn<RecordingDeps['saveProject']>>
	const permission = vi.fn(async () => true)

	const deps: RecordingDeps = {
		recorder: {
			start: startImpl,
			stop: stopImpl,
			pause: pauseImpl,
			resume: resumeImpl,
			state: async () => {
				options.onStateRead?.()
				return recorderState
			},
			complete,
			listInterrupted,
			recover,
			listen: (listeners) => {
				recorderListeners = listeners
				const dispose = () => {
					recorderListeners = {}
				}
				return options.listen ? Object.assign(dispose, { ready: options.listen() }) : dispose
			},
		},
		loadSources: async (choice?: RecordingSourceChoice) =>
			resolveRecordingSources(options.devices ?? [mic, speakers], options.saved ?? { inputId: null, outputId: null }, { platform: 'macos', choice }),
		ensureSystemAudioPermission: permission,
		keepAwake: { hold: () => calls.push('hold'), release: () => calls.push('release') },
		dictation: {
			isActive: () => dictation.active,
			isPending: () => dictation.active && dictation.sessionId === null,
			owns: (sessionId) => dictation.owned.has(sessionId),
		},
		keptSessions: { list: () => kept, set: (sessionIds) => (kept = sessionIds) },
		isWindowVisible: async () => windowVisible,
		notify,
		toast,
		deviceFallback,
		startFallbacks,
		reportError,
		saveProject,
		sessionFolder: async (sessionId) => `/data/recordings/${sessionId}`,
		now: () => 1_000_000,
	}
	const controller = createRecordingController(deps)
	controller.init()
	const flush = () => new Promise((resolve) => setTimeout(resolve, 0))
	return {
		controller,
		calls,
		toast,
		notify,
		reportError,
		deviceFallback,
		startFallbacks,
		startImpl,
		stopImpl,
		pauseImpl,
		resumeImpl,
		complete,
		recover,
		listInterrupted,
		saveProject,
		permission,
		flush,
		emit: () => recorderListeners,
		/** A dictation key-down (`null`: its session id is not known yet), or `false` when it ended. */
		setDictation: (value: string | null | false) => {
			dictation.active = value !== false
			dictation.sessionId = value || null
			if (value) dictation.owned.add(value)
		},
		kept: () => kept,
		setWindowVisible: (value: boolean) => (windowVisible = value),
		setRecorderState: (value: RecorderState) => (recorderState = value),
		holds: () => calls.filter((call) => call === 'hold').length - calls.filter((call) => call === 'release').length,
	}
}
