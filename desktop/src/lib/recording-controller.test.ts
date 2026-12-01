import { beforeEach, describe, expect, it, vi } from 'vitest'
import { resolveRecordingSources, type AudioDevice, type RecordingSourceChoice } from './audio'
import { createRecordingController, type RecordingDeps, type SavedRecording } from './recording-controller'
import type { RecorderListeners, RecorderState, RecordFinishEvent, SourceStatus } from './recorder'

const mic: AudioDevice = { isDefault: true, isInput: true, id: 'coreaudio:mic', name: 'MacBook Pro Microphone' }
const speakers: AudioDevice = { isDefault: true, isInput: false, id: 'coreaudio:out', name: 'AirPods Pro' }

const live = (role: 'mic' | 'system', name: string, level = 0.5): SourceStatus => ({ role, name, state: 'live', level })

function finishEvent(overrides: Partial<RecordFinishEvent> = {}): RecordFinishEvent {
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

function harness(options: { saved?: { inputId: string | null; outputId: string | null }; devices?: AudioDevice[] } = {}) {
	const calls: string[] = []
	let recorderListeners: RecorderListeners = {}
	let dictation = false
	let windowVisible = true
	let recorderState: RecorderState = { state: 'idle' }
	const toast = { success: vi.fn(), warning: vi.fn(), error: vi.fn() }
	const notify = vi.fn()
	const reportError = vi.fn()
	const deviceFallback = vi.fn()
	const startImpl = vi.fn(async (_devices: AudioDevice[], _name: string | null) => ({ deviceFallbacks: [] }))
	const stopImpl = vi.fn(async () => undefined)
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
			state: async () => recorderState,
			complete,
			listInterrupted,
			recover,
			listen: (listeners) => {
				recorderListeners = listeners
				return () => {
					recorderListeners = {}
				}
			},
		},
		loadSources: async (choice?: RecordingSourceChoice) =>
			resolveRecordingSources(options.devices ?? [mic, speakers], options.saved ?? { inputId: null, outputId: null }, { platform: 'macos', choice }),
		ensureSystemAudioPermission: permission,
		keepAwake: { hold: () => calls.push('hold'), release: () => calls.push('release') },
		isDictationActive: () => dictation,
		isWindowVisible: async () => windowVisible,
		notify,
		toast,
		deviceFallback,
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
		startImpl,
		stopImpl,
		complete,
		recover,
		listInterrupted,
		saveProject,
		permission,
		flush,
		emit: () => recorderListeners,
		setDictation: (value: boolean) => (dictation = value),
		setWindowVisible: (value: boolean) => (windowVisible = value),
		setRecorderState: (value: RecorderState) => (recorderState = value),
		holds: () => calls.filter((call) => call === 'hold').length - calls.filter((call) => call === 'release').length,
	}
}

describe('recording state machine', () => {
	let h: ReturnType<typeof harness>
	beforeEach(() => {
		h = harness()
	})

	it('goes start → status → stop → saving → finish → complete', async () => {
		const saved: SavedRecording[] = []
		h.controller.setSavedHandler((recording) => saved.push(recording))

		expect(await h.controller.start('button', { name: ' Standup ' })).toBe(true)
		expect(h.startImpl).toHaveBeenCalledWith([mic, speakers], 'Standup')
		expect(h.controller.getSnapshot()).toMatchObject({ phase: 'recording', origin: 'button' })
		expect(h.controller.getSnapshot().sources.map((source) => [source.role, source.name])).toEqual([
			['mic', mic.name],
			['system', speakers.name],
		])
		expect(h.holds()).toBe(1)

		h.emit().onStatus?.({ sessionId: 's1', elapsedMs: 1200, sources: [live('mic', mic.name, 0.4), live('system', speakers.name, 0.2)] })
		expect(h.controller.getSnapshot().sessionId).toBe('s1')
		expect(h.controller.getLevels()).toMatchObject({ elapsedMs: 1200, levels: { mic: 0.4, system: 0.2 } })

		await h.controller.stop()
		expect(h.controller.getSnapshot().phase).toBe('saving')
		expect(h.stopImpl).toHaveBeenCalledTimes(1)

		h.emit().onProcessing?.({ sessionId: 's1', stage: 'mixing' })
		expect(h.controller.getSnapshot().phase).toBe('saving')

		h.emit().onFinish?.(finishEvent())
		await h.flush()
		expect(h.controller.getSnapshot()).toMatchObject({ phase: 'idle', sessionId: null, sources: [] })
		expect(h.holds()).toBe(0)
		expect(h.saveProject).toHaveBeenCalledTimes(1)
		// Raw captures are only released once the project exists.
		expect(h.complete).toHaveBeenCalledWith('s1')
		expect(saved).toHaveLength(1)
		expect(saved[0]).toMatchObject({ recovered: false, open: true, startedAt: '2026-12-01T14:32:10+02:00', durationMs: 47 * 60_000 })
		expect(h.toast.success).toHaveBeenCalledWith('Recording saved', { description: '47 min · Microphone + System audio' })
	})

	it('ignores a second stop, and a stop when nothing is recording', async () => {
		await h.controller.stop()
		expect(h.stopImpl).not.toHaveBeenCalled()
		await h.controller.start('button')
		await Promise.all([h.controller.stop(), h.controller.stop()])
		await h.controller.stop()
		expect(h.stopImpl).toHaveBeenCalledTimes(1)
	})

	it('refuses a second start while one is live', async () => {
		await h.controller.start('button')
		expect(await h.controller.start('shortcut')).toBe(false)
		expect(h.startImpl).toHaveBeenCalledTimes(1)
		expect(h.holds()).toBe(1)
	})

	it('releases keep-awake when the recorder refuses to start', async () => {
		h.startImpl.mockRejectedValueOnce(new Error('device busy'))
		expect(await h.controller.start('button')).toBe(false)
		expect(h.controller.getSnapshot().phase).toBe('idle')
		expect(h.holds()).toBe(0)
		expect(h.reportError).toHaveBeenCalledWith('device busy')
	})

	it('never takes the hold when permission is refused or nothing is selected', async () => {
		h.permission.mockResolvedValueOnce(false)
		expect(await h.controller.start('button')).toBe(false)
		expect(h.calls).toEqual([])

		const none = harness({ saved: { inputId: '', outputId: '' } })
		expect(await none.controller.start('shortcut')).toBe(false)
		expect(none.calls).toEqual([])
		expect(none.startImpl).not.toHaveBeenCalled()
		expect(none.toast.error).toHaveBeenCalledWith('Could not start recording', {
			description: 'No recording source is selected. Choose a microphone or speakers on the Record tab.',
		})
	})

	it('keeps recording, and the hold, when stop fails', async () => {
		await h.controller.start('button')
		h.stopImpl.mockRejectedValueOnce(new Error('ipc'))
		await h.controller.stop()
		expect(h.controller.getSnapshot().phase).toBe('recording')
		expect(h.holds()).toBe(1)
		await h.controller.stop()
		expect(h.controller.getSnapshot().phase).toBe('saving')
	})

	it('releases keep-awake on a capture error', async () => {
		await h.controller.start('shortcut')
		h.emit().onError?.('Recording stopped without any captured audio')
		expect(h.controller.getSnapshot().phase).toBe('idle')
		expect(h.holds()).toBe(0)
		expect(h.reportError).toHaveBeenCalledWith('Recording stopped without any captured audio')
	})

	it('releases keep-awake when the project cannot be saved, and keeps the raw captures', async () => {
		await h.controller.start('button')
		h.saveProject.mockResolvedValueOnce(null)
		h.emit().onFinish?.(finishEvent())
		await h.flush()
		expect(h.holds()).toBe(0)
		expect(h.complete).not.toHaveBeenCalled()
		expect(h.toast.error).toHaveBeenCalledWith(
			'The recording could not be saved as a project',
			expect.objectContaining({ description: expect.stringContaining('/data/recordings/s1/') }),
		)
	})

	it('adopts a recording that was already running, with its hold and its Stop', async () => {
		const adopted = harness()
		adopted.emit().onStatus?.({ sessionId: 's9', elapsedMs: 5000, sources: [live('mic', mic.name)] })
		expect(adopted.controller.getSnapshot()).toMatchObject({ phase: 'recording', origin: 'external', sessionId: 's9' })
		expect(adopted.holds()).toBe(1)
		await adopted.controller.stop()
		expect(adopted.stopImpl).toHaveBeenCalledTimes(1)
		adopted.emit().onFinish?.(finishEvent({ sessionId: 's9' }))
		await adopted.flush()
		expect(adopted.holds()).toBe(0)
		// A status that arrives after the finish must not start the clock again.
		adopted.emit().onStatus?.({ sessionId: 's9', elapsedMs: 5100, sources: [live('mic', mic.name)] })
		expect(adopted.controller.getSnapshot().phase).toBe('idle')
	})

	it('follows a stop made elsewhere (the floating indicator)', async () => {
		await h.controller.start('shortcut')
		h.emit().onProcessing?.({ sessionId: 's1', stage: 'finalizing' })
		expect(h.controller.getSnapshot().phase).toBe('saving')
		expect(h.stopImpl).not.toHaveBeenCalled()
	})

	it('leaves dictation alone: no state, no hold, no project', async () => {
		h.setDictation(true)
		h.emit().onStatus?.({ sessionId: 'd1', elapsedMs: 300, sources: [live('mic', mic.name)] })
		h.emit().onFinish?.(finishEvent({ sessionId: 'd1' }))
		await h.flush()
		expect(h.controller.getSnapshot().phase).toBe('idle')
		expect(h.calls).toEqual([])
		expect(h.saveProject).not.toHaveBeenCalled()
		expect(await h.controller.start('shortcut')).toBe(false)
		expect(h.startImpl).not.toHaveBeenCalled()
	})

	it('holds a recording saved with no page to show it until one arrives', async () => {
		await h.controller.start('shortcut')
		h.emit().onFinish?.(finishEvent())
		await h.flush()
		const saved: SavedRecording[] = []
		h.controller.setSavedHandler((recording) => saved.push(recording))
		expect(saved).toHaveLength(1)
	})

	it('waits for the project before quitting', async () => {
		await h.controller.start('button')
		let done = false
		const quitting = h.controller.stopAndSave().then((ok) => {
			done = true
			return ok
		})
		await h.flush()
		expect(done).toBe(false)
		h.emit().onFinish?.(finishEvent())
		expect(await quitting).toBe(true)
		expect(h.saveProject).toHaveBeenCalledTimes(1)
	})
})

describe('recording notifications', () => {
	it('names the sources when the shortcut starts a recording, and only then', async () => {
		const h = harness()
		await h.controller.start('shortcut')
		expect(h.notify).toHaveBeenCalledWith('Recording started', 'Microphone (MacBook Pro Microphone) + System audio')

		const button = harness()
		await button.controller.start('button')
		expect(button.notify).not.toHaveBeenCalled()

		const micOnly = harness({ saved: { inputId: null, outputId: '' } })
		await micOnly.controller.start('shortcut')
		expect(micOnly.notify).toHaveBeenCalledWith('Recording started', 'Microphone (MacBook Pro Microphone)')
	})

	it('never notifies for a quiet microphone or silent system audio', async () => {
		const h = harness()
		await h.controller.start('button')
		h.emit().onStatus?.({
			sessionId: 's1',
			elapsedMs: 9000,
			sources: [
				{ role: 'mic', name: mic.name, state: 'quiet', level: 0 },
				{ role: 'system', name: speakers.name, state: 'no_data', level: 0 },
			],
		})
		// The recorder never raises `no_signal` for system audio; if one arrived it would still be ignored.
		h.emit().onWarning?.({ sessionId: 's1', role: 'system', kind: 'no_signal', message: '' })
		expect(h.notify).not.toHaveBeenCalled()
		expect(h.toast.warning).not.toHaveBeenCalled()
		expect(h.controller.getSnapshot().sources.every((source) => source.problem === null)).toBe(true)
	})

	it('maps each warning to its source, once', async () => {
		const h = harness()
		await h.controller.start('shortcut')
		h.notify.mockClear()
		h.emit().onStatus?.({ sessionId: 's1', elapsedMs: 100, sources: [live('mic', mic.name), live('system', speakers.name)] })

		const noSignal = { sessionId: 's1', role: 'mic' as const, kind: 'no_signal' as const, message: '' }
		h.emit().onWarning?.(noSignal)
		h.emit().onWarning?.(noSignal)
		expect(h.notify).toHaveBeenCalledTimes(1)
		expect(h.notify).toHaveBeenLastCalledWith('The microphone is not being recorded', "No signal is coming from it. Check that it isn't muted.")
		expect(h.controller.getSnapshot().sources.find((source) => source.role === 'mic')?.problem).toBe('no_signal')

		h.emit().onWarning?.({ sessionId: 's1', role: 'system', kind: 'device_lost', message: '' })
		expect(h.notify).toHaveBeenLastCalledWith('System audio is not being recorded', 'The device was disconnected. The microphone is still recording.')
		expect(h.controller.getSnapshot().sources.find((source) => source.role === 'system')?.problem).toBe('failed')

		h.emit().onWarning?.({ sessionId: 's1', role: null, kind: 'disk_full', message: '' })
		expect(h.notify).toHaveBeenLastCalledWith('The disk is full', 'There is no space left to keep recording. Free up some space.')
	})

	it('sends a failed shortcut start to the OS when the window is not in view', async () => {
		const h = harness()
		h.startImpl.mockRejectedValue(new Error('no device'))
		await h.controller.start('shortcut')
		expect(h.toast.error).toHaveBeenCalledWith('Could not start recording', { description: 'no device' })
		expect(h.notify).not.toHaveBeenCalled()

		h.setWindowVisible(false)
		await h.controller.start('shortcut')
		expect(h.notify).toHaveBeenCalledWith('Could not start recording', 'no device')
	})

	it('warns per source at the end: a live microphone does not hide an empty system source', async () => {
		const h = harness()
		await h.controller.start('button')
		h.emit().onFinish?.(
			finishEvent({
				sources: [
					{ role: 'mic', name: mic.name, durationMs: 60_000, peak: 0.5, hadSignal: true },
					{ role: 'system', name: speakers.name, durationMs: 60_000, peak: 0, hadSignal: false },
				],
			}),
		)
		await h.flush()
		expect(h.toast.success).toHaveBeenCalledTimes(1)
		expect(h.toast.warning).toHaveBeenCalledWith(
			'System audio captured no sound',
			expect.objectContaining({ description: 'The recording was saved with the microphone only.' }),
		)
	})

	it('says so when the projects folder was unavailable and the default one stood in', async () => {
		const h = harness()
		await h.controller.start('button')
		h.saveProject.mockImplementationOnce(async (finish: RecordFinishEvent) => ({
			record: { version: 1, name: finish.name, sourcePath: '/d/audio.wav', createdAt: '', segments: [] },
			recordPath: '/d/transcript.vibe.json',
			mediaPath: '/d/audio.wav',
			usedDefaultFolder: true,
		}))
		h.emit().onFinish?.(finishEvent())
		await h.flush()
		expect(h.toast.warning).toHaveBeenCalledWith(
			"Your projects folder isn't available",
			expect.objectContaining({ description: 'The recording was saved in Documents/Vibe instead.' }),
		)
		expect(h.complete).toHaveBeenCalledWith('s1')
	})
})

describe('interrupted recordings', () => {
	const interrupted = (sessionId: string, startedAt: string) => ({
		sessionId,
		startedAt,
		name: null,
		durationMs: 47 * 60_000,
		sources: [{ role: 'mic' as const, name: mic.name }],
	})

	it('recovers the newest first and opens only that one, without a summary toast', async () => {
		const h = harness()
		h.listInterrupted.mockResolvedValueOnce([interrupted('old', '2026-11-30T09:00:00Z'), interrupted('new', '2026-12-01T14:32:00Z')])
		h.recover.mockImplementation(async (sessionId: string) => {
			h.emit().onProcessing?.({ sessionId, stage: 'finalizing' })
			setTimeout(() => h.emit().onFinish?.(finishEvent({ sessionId, recovered: true })), 0)
		})
		const saved: SavedRecording[] = []
		h.controller.setSavedHandler((recording) => saved.push(recording))

		await h.controller.recoverInterrupted()
		expect(h.recover.mock.calls.map(([sessionId]) => sessionId)).toEqual(['new', 'old'])
		expect(saved.map((recording) => [recording.recovered, recording.open])).toEqual([
			[true, true],
			[true, false],
		])
		expect(h.complete.mock.calls.map(([sessionId]) => sessionId)).toEqual(['new', 'old'])
		expect(h.toast.success).toHaveBeenCalledTimes(1)
		expect(h.toast.success).toHaveBeenCalledWith('Another interrupted recording was recovered', expect.anything())
		// A recovery is not a live recording: the panel never showed "Saving…" and nothing held the machine awake.
		expect(h.calls).toEqual([])

		// Once per launch.
		await h.controller.recoverInterrupted()
		expect(h.listInterrupted).toHaveBeenCalledTimes(1)
	})

	it('says where the files are when recovery fails, and deletes nothing', async () => {
		const h = harness()
		h.listInterrupted.mockResolvedValueOnce([interrupted('broken', '2026-12-01T14:32:00Z')])
		h.recover.mockRejectedValueOnce(new Error('unreadable'))
		await h.controller.recoverInterrupted()
		expect(h.toast.error).toHaveBeenCalledWith(
			'An interrupted recording could not be recovered',
			expect.objectContaining({ description: 'Its files are still here: /data/recordings/broken' }),
		)
		expect(h.complete).not.toHaveBeenCalled()
		expect(h.saveProject).not.toHaveBeenCalled()
	})
})
