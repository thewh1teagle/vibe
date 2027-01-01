// @vitest-environment jsdom

import { act, cleanup, render, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { trackTranscribeFailed, trackTranscribeStarted, trackTranscribeSucceeded } from '~/lib/analytics'
import { dictationSession } from '~/lib/dictation-session'
import * as clipboard from '@tauri-apps/plugin-clipboard-manager'
import { showDictationIndicator } from '~/lib/dictation-indicator'
import { notify } from '~/lib/notify'
import { saveRecordingProject, type SavedRecordingFiles } from '~/lib/recording-save'
import { preflight } from '~/lib/run-preflight'
import { HotkeyProvider } from './hotkey'

type Listener = (event: { payload: unknown }) => unknown

const tauri = vi.hoisted(() => ({
	invokes: [] as string[],
	discarded: [] as unknown[],
	listeners: new Map<string, Listener>(),
	shortcut: null as ((event: { state: 'Pressed' | 'Released' }) => void) | null,
	/** What `recording_state` answers, in order; the last answer repeats. */
	states: [] as { state: string; sessionId?: string }[],
	startRecord: null as (() => Promise<unknown>) | null,
	/** The saved output mode; `undefined` leaves the default. */
	outputMode: undefined as string | undefined,
	/** Where the dictated text went, in order. */
	outputs: [] as string[],
	heard: 'hello',
	indicatorEnabled: true,
	/** What `transcribe` rejects with, in order; it works once they run out. */
	transcribeErrors: [] as unknown[],
	/** `noGpu` of every model load. */
	loads: [] as unknown[],
	/** Models known not to fit the GPU. */
	onCpu: [] as string[],
}))

vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (command: string, args?: Record<string, unknown>) => {
		tauri.invokes.push(command)
		if (command === 'recording_state') return tauri.states.length > 1 ? tauri.states.shift() : (tauri.states[0] ?? { state: 'idle' })
		if (command === 'get_audio_devices') return [{ isDefault: true, isInput: true, id: 'mic', name: 'Mic' }]
		if (command === 'start_record') return tauri.startRecord ? tauri.startRecord() : { deviceFallbacks: [] }
		if (command === 'type_text') tauri.outputs.push(`type:${args?.text}`)
		if (command === 'discard_recording') tauri.discarded.push(args?.sessionId)
		if (command === 'load_model') tauri.loads.push(args?.noGpu)
		if (command === 'transcribe' && tauri.transcribeErrors.length > 0) throw tauri.transcribeErrors.shift()
		if (command === 'transcribe') return { segments: [{ start: 0, stop: 100, text: tauri.heard }] }
		return null
	}),
}))
vi.mock('@tauri-apps/api/event', () => ({
	listen: vi.fn(async (event: string, handler: Listener) => {
		tauri.listeners.set(event, handler)
		return () => tauri.listeners.delete(event)
	}),
}))
vi.mock('@tauri-apps/plugin-global-shortcut', () => ({
	register: vi.fn(async (_shortcut: string, handler: (event: { state: 'Pressed' | 'Released' }) => void) => void (tauri.shortcut = handler)),
	unregister: vi.fn(async () => undefined),
	isRegistered: vi.fn(async () => false),
}))
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({
	writeText: vi.fn(async (text: string) => void tauri.outputs.push(`copy:${text}`)),
}))
vi.mock('~/lib/notify', () => ({ notify: vi.fn(async () => undefined) }))
vi.mock('~/lib/analytics', () => ({
	errorCode: vi.fn(),
	newAttemptId: () => '0123abcdef',
	trackTranscribeFailed: vi.fn(),
	trackTranscribeStarted: vi.fn(),
	trackTranscribeSucceeded: vi.fn(),
}))
vi.mock('~/lib/dictation-indicator', () => ({
	getDictationIndicatorEnabled: vi.fn(async () => tauri.indicatorEnabled),
	hideDictationIndicator: vi.fn(),
	showDictationIndicator: vi.fn(),
}))
vi.mock('~/lib/recording-save', () => ({ saveRecordingProject: vi.fn(async () => ({})) }))
vi.mock('~/lib/run-preflight', () => ({ preflight: vi.fn(async (preference: object) => ({ preference })) }))
vi.mock('~/lib/gpu-memory', () => ({
	runsOnCpuHere: (model: string) => tauri.onCpu.includes(model),
	rememberGpuOutOfMemory: (model: string) => void tauri.onCpu.push(model),
}))
vi.mock('~/lib/ai', () => ({ createClient: vi.fn(), fillPrompt: vi.fn() }))
vi.mock('~/lib/config-store', () => ({
	readConfig: (_key: string, fallback: unknown) => fallback,
	// Dictation on, push-to-talk, every other setting at its default unless a test saved one.
	usePersisted: (key: string, initial: unknown) => {
		if (key === 'hotkey.enabled') return [true, vi.fn()]
		if (key === 'dictation.outputMode') return [tauri.outputMode ?? initial, vi.fn()]
		return [initial, vi.fn()]
	},
}))
vi.mock('~/lib/config-keys', async (original) => {
	const actual = await original<typeof import('~/lib/config-keys')>()
	return { ...actual, CONFIG_KEYS: { ...actual.CONFIG_KEYS, hotkeyEnabled: 'hotkey.enabled' } }
})
vi.mock('~/providers/preference', () => {
	const preference = {
		modelPath: '/models/model.bin',
		noGpu: false,
		gpuDevice: null,
		unloadTimeoutMinutes: 5,
		modelMetadata: null,
		modelOptions: {},
		projectsPath: null,
		dictionary: [{ from: 'cooper netties', to: 'Kubernetes' }],
		saveTranscripts: true,
		ai: { connection: {}, tasks: { dictation: { enabled: false, prompt: '' } } },
	}
	return { usePreferenceProvider: () => preference }
})

const count = (command: string) => tauri.invokes.filter((name) => name === command).length
const press = () => act(async () => tauri.shortcut?.({ state: 'Pressed' }))
const release = () => act(async () => tauri.shortcut?.({ state: 'Released' }))
const deliver = (event: string, payload: unknown) => act(async () => void (await tauri.listeners.get(event)?.({ payload })))

async function mount() {
	render(
		<HotkeyProvider>
			<span />
		</HotkeyProvider>,
	)
	await waitFor(() => expect(tauri.shortcut).not.toBeNull())
	await waitFor(() => expect(tauri.listeners.has('record_finish') && tauri.listeners.has('record_error')).toBe(true))
}

describe('dictation owns only its own recorder session', () => {
	beforeEach(() => {
		tauri.invokes.length = 0
		tauri.discarded.length = 0
		tauri.listeners.clear()
		tauri.shortcut = null
		tauri.states = [{ state: 'idle' }, { state: 'recording', sessionId: 'd1' }]
		tauri.startRecord = null
		tauri.indicatorEnabled = true
		vi.mocked(notify).mockClear()
		dictationSession.reset()
		vi.mocked(notify).mockClear()
	})
	afterEach(cleanup)

	it('learns its session id from the recorder once its own start succeeded', async () => {
		await mount()
		await press()
		await waitFor(() => expect(dictationSession.current()).toBe('d1'))
		expect(count('start_record')).toBe(1)
		await release()
		expect(count('stop_recording')).toBe(1)
	})

	it('touches nothing when a recording is live: no flags, no start, and key-up stops nothing', async () => {
		tauri.states = [{ state: 'recording', sessionId: 's1' }]
		await mount()
		await press()
		expect(dictationSession.isActive()).toBe(false)
		expect(count('start_record')).toBe(0)
		await release()
		expect(count('stop_recording')).toBe(0)
	})

	it('never stops a recording on key-up after its own start failed', async () => {
		tauri.startRecord = async () => {
			throw new Error('A recording is already in progress')
		}
		await mount()
		await press()
		await waitFor(() => expect(count('start_record')).toBe(1))
		expect(dictationSession.isActive()).toBe(false)
		await release()
		expect(count('stop_recording')).toBe(0)
	})

	it('stops as soon as the capture has started when the key was released during the start', async () => {
		let started: (value: unknown) => void = () => undefined
		tauri.startRecord = () => new Promise((resolve) => (started = resolve))
		await mount()
		await press()
		await waitFor(() => expect(count('start_record')).toBe(1))
		await release()
		// Not before the start is known to have worked: `stop_recording` stops whatever is live.
		expect(count('stop_recording')).toBe(0)
		await act(async () => started({ deviceFallbacks: [] }))
		await waitFor(() => expect(count('stop_recording')).toBe(1))
		expect(dictationSession.current()).toBe('d1')
	})

	it("leaves a recording's finish alone, recovered or not, and never discards it", async () => {
		await mount()
		await press()
		await waitFor(() => expect(dictationSession.current()).toBe('d1'))
		await deliver('record_finish', { path: '/r/crashed/mixed.wav', name: 'a.wav', sessionId: 'crashed', recovered: true })
		await deliver('record_finish', { path: '/r/s1/mixed.wav', name: 'b.wav', sessionId: 's1', recovered: false })
		await deliver('record_error', { sessionId: 'crashed', message: 'could not be processed' })
		expect(count('transcribe')).toBe(0)
		expect(tauri.discarded).toEqual([])
		expect(dictationSession.current()).toBe('d1')

		// Its own finish is transcribed, and only its own capture is discarded.
		await deliver('record_finish', { path: '/r/d1/mixed.wav', name: 'd.wav', sessionId: 'd1', recovered: false })
		await waitFor(() => expect(tauri.discarded).toEqual(['d1']))
		expect(count('transcribe')).toBe(1)
		expect(dictationSession.isActive()).toBe(false)
		expect(dictationSession.owns('d1')).toBe(true)
	})

	it('keeps the audio as a recording when it cannot be transcribed, and discards the capture only then', async () => {
		for (const track of [trackTranscribeStarted, trackTranscribeFailed, trackTranscribeSucceeded]) vi.mocked(track).mockClear()
		vi.mocked(preflight).mockResolvedValueOnce({ stop: 'The file could not be downloaded' })
		await mount()
		await press()
		await waitFor(() => expect(dictationSession.current()).toBe('d1'))
		const finish = { path: '/r/d1/mixed.wav', name: 'd.wav', sessionId: 'd1', recovered: false }
		await deliver('record_finish', finish)
		await waitFor(() => expect(tauri.discarded).toEqual(['d1']))
		expect(saveRecordingProject).toHaveBeenCalledExactlyOnceWith(finish, expect.anything())
		expect(notify).toHaveBeenLastCalledWith('Recording saved', 'The file could not be downloaded')
		expect(count('transcribe')).toBe(0)
		// One start and one outcome, under the same attempt id.
		const attemptId = vi.mocked(trackTranscribeStarted).mock.calls[0][2]
		expect(attemptId).toBeTruthy()
		expect(trackTranscribeStarted).toHaveBeenCalledTimes(1)
		expect(trackTranscribeFailed).toHaveBeenCalledExactlyOnceWith('hotkey', finish.path, expect.objectContaining({ attemptId }))
		expect(trackTranscribeSucceeded).not.toHaveBeenCalled()
	})

	it('says so when the projects folder was not available and the audio went to the default one', async () => {
		vi.mocked(preflight).mockResolvedValueOnce({ stop: 'The file could not be downloaded' })
		vi.mocked(saveRecordingProject).mockResolvedValueOnce({ usedDefaultFolder: true } as SavedRecordingFiles)
		await mount()
		await press()
		await waitFor(() => expect(dictationSession.current()).toBe('d1'))
		await deliver('record_finish', { path: '/r/d1/mixed.wav', name: 'd.wav', sessionId: 'd1', recovered: false })
		await waitFor(() => expect(tauri.discarded).toEqual(['d1']))
		expect(notify).toHaveBeenCalledWith('Recording saved', 'The file could not be downloaded')
		expect(notify).toHaveBeenLastCalledWith("Your projects folder isn't available", 'The recording was saved in Documents/Vibe instead.')
	})

	it('leaves the capture on disk when it could not be saved either', async () => {
		vi.mocked(preflight).mockResolvedValueOnce({ stop: 'The file could not be downloaded' })
		vi.mocked(saveRecordingProject).mockResolvedValueOnce(null)
		await mount()
		await press()
		await waitFor(() => expect(dictationSession.current()).toBe('d1'))
		await deliver('record_finish', { path: '/r/d1/mixed.wav', name: 'd.wav', sessionId: 'd1', recovered: false })
		await waitFor(() => expect(dictationSession.isActive()).toBe(false))
		expect(tauri.discarded).toEqual([])
		expect(notify).toHaveBeenLastCalledWith('The recording could not be saved as a project', 'The audio is still here: /r/d1/mixed.wav')
	})

	it('does not wait long for a download it cannot get', async () => {
		vi.mocked(preflight).mockImplementationOnce(
			(_preference, _notice, signal) =>
				new Promise((resolve) => signal?.addEventListener('abort', () => resolve({ stop: 'The file could not be downloaded' }))),
		)
		await mount()
		await press()
		await waitFor(() => expect(dictationSession.current()).toBe('d1'))
		vi.useFakeTimers()
		try {
			const finished = deliver('record_finish', { path: '/r/d1/mixed.wav', name: 'd.wav', sessionId: 'd1', recovered: false })
			expect(dictationSession.isActive()).toBe(true)
			await vi.advanceTimersByTimeAsync(10_000)
			await finished
			expect(dictationSession.isActive()).toBe(false)
		} finally {
			vi.useRealTimers()
		}
	})

	it('names a microphone that stands in where the dictating user looks', async () => {
		tauri.startRecord = async () => ({ deviceFallbacks: [{ requested: 'Headset', used: 'Built-in', isInput: true, reason: 'refused' }] })
		await mount()
		await press()
		await waitFor(() =>
			expect(showDictationIndicator).toHaveBeenLastCalledWith(expect.objectContaining({ status: 'recording', replacementMicrophone: 'Built-in' })),
		)
		expect(notify).not.toHaveBeenCalled()
		await release()
		await deliver('record_error', { sessionId: 'd1', message: 'over' })
		vi.mocked(notify).mockClear()

		// With the indicator turned off, a notification says it.
		tauri.indicatorEnabled = false
		tauri.states = [{ state: 'idle' }, { state: 'recording', sessionId: 'd2' }]
		await press()
		await waitFor(() => expect(notify).toHaveBeenCalledWith('Vibe', expect.stringContaining('Built-in')))
	})

	it('ends on its own error and frees the recorder', async () => {
		await mount()
		await press()
		await waitFor(() => expect(dictationSession.current()).toBe('d1'))
		await deliver('record_error', { sessionId: 'd1', message: 'the microphone went away' })
		expect(dictationSession.isActive()).toBe(false)
		await release()
		expect(count('stop_recording')).toBe(0)
	})
})

describe('dictated text goes where the output mode says', () => {
	beforeEach(() => {
		tauri.listeners.clear()
		tauri.shortcut = null
		tauri.states = [{ state: 'idle' }, { state: 'recording', sessionId: 'd1' }]
		tauri.startRecord = null
		tauri.outputMode = undefined
		tauri.outputs.length = 0
		tauri.transcribeErrors = []
		tauri.loads.length = 0
		tauri.onCpu.length = 0
		dictationSession.reset()
		vi.mocked(notify).mockClear()
	})
	afterEach(() => {
		cleanup()
		tauri.outputMode = undefined
	})

	async function dictate() {
		await mount()
		await press()
		await waitFor(() => expect(dictationSession.current()).toBe('d1'))
		await deliver('record_finish', { path: '/r/d1/mixed.wav', name: 'd.wav', sessionId: 'd1', recovered: false })
		await waitFor(() => expect(dictationSession.isActive()).toBe(false))
	}

	it.each([
		[undefined, ['copy:hello'], 1],
		['clipboard', ['copy:hello'], 1],
		['type', ['type:hello'], 0],
		// Copied before typing, and quietly: the text already shows up at the cursor.
		['both', ['copy:hello', 'type:hello'], 0],
	])('saved mode %s', async (mode, outputs, notifications) => {
		tauri.outputMode = mode
		await dictate()
		expect(tauri.outputs).toEqual(outputs)
		expect(notify).toHaveBeenCalledTimes(notifications)
	})

	it.each([
		['the first try', []],
		['the retry on the CPU', [{ code: 'gpu_out_of_memory', message: 'out of GPU memory' }]],
	])('goes through the dictionary after %s', async (_name, errors) => {
		tauri.heard = 'deploy it to cooper netties.'
		tauri.transcribeErrors = [...errors]
		await dictate()
		tauri.heard = 'hello'
		expect(tauri.loads).toHaveLength(errors.length + 1)
		expect(tauri.outputs).toEqual(['copy:deploy it to Kubernetes.'])
	})

	it('moves to the CPU, for good, when the GPU has no room for the model', async () => {
		tauri.transcribeErrors = [{ code: 'gpu_out_of_memory', message: 'out of GPU memory' }]
		await dictate()
		expect(tauri.loads).toEqual([false, true])
		expect(tauri.onCpu).toEqual(['/models/model.bin'])
		expect(tauri.outputs).toEqual(['copy:hello'])
	})

	it.each([
		['another failure', 'internal_error', [], [false]],
		['a model already on the CPU', 'gpu_out_of_memory', ['/models/model.bin'], [true]],
	])('does not retry %s', async (_name, code, onCpu, loads) => {
		tauri.transcribeErrors = [{ code, message: 'no' }]
		tauri.onCpu.push(...onCpu)
		await dictate()
		expect(tauri.loads).toEqual(loads)
		expect(tauri.onCpu).toEqual(onCpu)
		expect(tauri.outputs).toEqual([])
	})

	it('still types when the copy fails', async () => {
		tauri.outputMode = 'both'
		vi.mocked(clipboard.writeText).mockRejectedValueOnce(new Error('clipboard is busy'))
		await dictate()
		expect(tauri.outputs).toEqual(['type:hello'])
	})
})
