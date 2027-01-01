// @vitest-environment jsdom

import { act, renderHook, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TranscriptRecord } from '~/lib/transcripts-store'
import { useTranscribeQueue } from './use-transcribe-queue'

const engine = vi.hoisted(() => ({
	listeners: new Map<string, (event: { payload: unknown }) => void>(),
	emitted: [] as [string, unknown][],
	calls: [] as { path: string; lang?: string; diarize_model?: string; max_speakers?: number }[],
	loads: [] as string[],
	broken: '',
	missing: [] as string[],
	metadata: {} as Record<string, unknown>,
	running: 0,
	mostAtOnce: 0,
	finish: null as ((value: unknown) => void) | null,
	fail: null as ((error: unknown) => void) | null,
}))
const gates = vi.hoisted(() => ({ ready: true }))
const store = vi.hoisted(() => ({
	save: vi.fn(async (..._args: unknown[]) => null),
	updateSegments: vi.fn(async (..._args: unknown[]) => true),
	updateText: vi.fn(async (..._args: unknown[]) => true),
	rename: vi.fn(async (..._args: unknown[]) => null as unknown),
	updateSummary: vi.fn(async (..._args: unknown[]) => true),
}))
const preference = vi.hoisted(() => ({
	modelPath: '/models/model.bin',
	diarizeEnabled: false,
	maxSpeakers: null as number | null,
	setDiarizeEnabled: vi.fn(),
	stableTimestampsEnabled: false,
	modelMetadata: null as unknown,
	modelOptions: { lang: 'en' } as Record<string, unknown>,
	autoExport: { enabled: false },
	dictionary: [],
	saveTranscripts: false,
}))

vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (command: string, args: { modelPath: string; options: { path: string } }) => {
		if (command === 'load_model') {
			engine.loads.push(args.modelPath)
			if (args.modelPath === engine.broken) throw { code: 'internal_error', message: 'cannot load' }
		}
		if (command === 'missing_files') return engine.missing
		if (command === 'get_models_folder') return '/models'
		if (command === 'get_model_metadata') return engine.metadata[args.modelPath] ?? null
		if (command !== 'transcribe') return 'ok'
		engine.calls.push(args.options)
		engine.running += 1
		engine.mostAtOnce = Math.max(engine.mostAtOnce, engine.running)
		return new Promise((resolve, reject) => {
			engine.finish = resolve
			engine.fail = reject
		}).finally(() => (engine.running -= 1))
	}),
}))
vi.mock('@tauri-apps/api/event', () => ({
	emit: vi.fn(async (event: string, payload?: unknown) => void engine.emitted.push([event, payload])),
	listen: vi.fn(async (event: string, handler: (event: { payload: unknown }) => void) => {
		engine.listeners.set(event, handler)
		return () => engine.listeners.delete(event)
	}),
}))
vi.mock('@tauri-apps/api/webviewWindow', () => ({ getCurrentWebviewWindow: vi.fn() }))
vi.mock('sonner', () => ({ toast: { error: vi.fn(), warning: vi.fn(), success: vi.fn() } }))
vi.mock('~/assets/success.mp3', () => ({ default: '' }))
vi.mock('~/lib/analytics', () => ({
	errorCode: vi.fn(),
	newAttemptId: () => 'attempt',
	trackGpuOutOfMemory: vi.fn(),
	trackTranscribeCancelled: vi.fn(),
	trackTranscribeFailed: vi.fn(),
	trackTranscribeStarted: vi.fn(),
	trackTranscribeSucceeded: vi.fn(),
}))
vi.mock('~/lib/keep-awake', () => ({ KEEP_AWAKE: { queue: 'queue' }, startKeepAwake: vi.fn(), stopKeepAwake: vi.fn() }))
vi.mock('~/lib/notify', () => ({ notify: vi.fn() }))
vi.mock('~/lib/engine', () => ({ reportEngineMissing: vi.fn() }))
vi.mock('~/lib/gpu-memory', () => ({ runsOnCpuHere: () => false, rememberGpuOutOfMemory: vi.fn() }))
vi.mock('~/lib/transcripts-store', () => ({
	notifyTranscriptsChanged: vi.fn(),
	saveTranscript: store.save,
	updateTranscriptSegments: store.updateSegments,
	updateTranscriptText: store.updateText,
	renameTranscript: store.rename,
	updateTranscriptSummary: store.updateSummary,
}))
vi.mock('~/providers/model-gates', () => ({ useModelGates: () => ({ ensureDiarizeModel: vi.fn(async () => gates.ready) }) }))
vi.mock('~/providers/preference', () => ({ usePreferenceProvider: () => ({ ...preference }) }))

const segment = (text: string) => ({ start: 0, stop: 100, text })
const file = (name: string) => ({ name: `${name}.wav`, path: `/media/${name}.wav` })
const saved = (name: string, segments = [segment(`${name} text`)]): [TranscriptRecord, string] => [
	{ version: 1, name, sourcePath: `/media/${name}.mp3`, createdAt: '', segments },
	`/projects/${name}/transcript.vibe.json`,
]

/** What the settings, or the pickers on home, do while the queue runs. */
let choose: (changes: Record<string, unknown>) => void

async function start(...names: string[]) {
	const { result, rerender } = renderHook(() => useTranscribeQueue())
	choose = (changes) => {
		Object.assign(preference, changes)
		rerender()
	}
	await waitFor(() => expect(engine.listeners.has('transcribe_restart')).toBe(true))
	act(() => result.current.enqueue(names.map(file)))
	await waitFor(() => expect(engine.calls).toHaveLength(1))
	return result
}
type Queue = Awaited<ReturnType<typeof start>>

const finish = (text = 'done') => act(async () => engine.finish?.({ segments: [segment(text)] }))
const idle = (queue: Queue) => waitFor(() => expect(queue.current.running).toBe(false))
const paths = () => engine.calls.map((call) => call.path)
const open = (queue: Queue, name: string) => act(() => void queue.current.hydrate(...saved(name)))

beforeEach(() => {
	engine.listeners.clear()
	engine.emitted.length = 0
	engine.calls.length = 0
	engine.metadata = {}
	engine.loads.length = 0
	engine.broken = ''
	engine.missing = []
	engine.running = 0
	engine.mostAtOnce = 0
	gates.ready = true
	Object.assign(preference, {
		modelPath: '/models/model.bin',
		diarizeEnabled: false,
		maxSpeakers: null,
		modelMetadata: null,
		modelOptions: { lang: 'en' },
		saveTranscripts: false,
	})
	store.save.mockClear()
	store.updateSegments.mockClear()
	store.updateSummary.mockClear()
	store.updateText.mockClear()
})

describe('home while the queue works', () => {
	it('shows home, keeps the run going, and offers the way back', async () => {
		const queue = await start('a')
		const job = queue.current.activeId
		expect(queue.current.background).toBeNull()

		act(() => queue.current.reset())
		expect(queue.current.selectedJob).toBeNull()
		expect(queue.current.running).toBe(true)
		expect(engine.emitted).toEqual([])
		expect(queue.current.background?.id).toBe(job)

		act(() => queue.current.showRun())
		expect(queue.current.selectedId).toBe(job)
		expect(queue.current.background).toBeNull()
	})

	it('a file added there joins the queue and its progress, and runs after the current one', async () => {
		const queue = await start('a')
		act(() => queue.current.reset())
		act(() => queue.current.enqueue([file('b')]))
		expect(queue.current.selectedId).toBe(queue.current.activeId)
		expect(queue.current.files.map((job) => job.status)).toEqual(['running', 'queued'])
		expect(queue.current.batch).toMatchObject({ total: 2, done: 0 })

		await finish()
		await waitFor(() => expect(paths()).toEqual(['/media/a.wav', '/media/b.wav']))
		expect(queue.current.batch).toMatchObject({ total: 2, done: 1 })
		await finish()
		await idle(queue)
		expect(engine.mostAtOnce).toBe(1)
		await waitFor(() => expect(queue.current.batchSummary?.total).toBe(2))
	})

	it('each file runs with the options it was queued with', async () => {
		const queue = await start('a', 'b')
		choose({ diarizeEnabled: true, maxSpeakers: 2, modelOptions: { lang: 'he' }, saveTranscripts: true })
		act(() => queue.current.enqueue([{ ...file('old'), projectName: 'old' }]))
		choose({ diarizeEnabled: false, maxSpeakers: 5, modelOptions: { lang: 'fr' } })
		await finish()
		await waitFor(() => expect(engine.calls).toHaveLength(2))
		await finish()
		await waitFor(() => expect(engine.calls).toHaveLength(3))
		await finish()
		await idle(queue)
		expect(engine.calls.map((call) => call.lang)).toEqual(['en', 'en', 'he'])
		expect(engine.calls.map((call) => Boolean(call.diarize_model))).toEqual([false, false, true])
		expect(engine.calls.map((call) => call.max_speakers)).toEqual([undefined, undefined, 2])
		expect(store.save.mock.calls.map(([input]) => (input as { language: string }).language)).toEqual(['en', 'en', 'he'])
	})

	it('a model picked mid-run changes neither the options nor the record of files on the loaded one', async () => {
		const capabilities = (on: boolean) => ({ capabilities: { languages: [], text_prompts: on, translation: on, requires_vad: !on } })
		engine.metadata = { '/models/model.bin': capabilities(true), '/models/other.gguf': capabilities(false) }
		Object.assign(preference, {
			modelOptions: { lang: 'en', init_prompt: 'names', translate: true },

			// Not read yet: the preference learns what a model can do a moment after it is picked.
			modelMetadata: null,
			saveTranscripts: true,
		})
		const queue = await start('a', 'b')
		choose({ modelPath: '/models/other.gguf', modelMetadata: capabilities(false) })
		await finish()
		await waitFor(() => expect(engine.calls).toHaveLength(2))
		await finish()
		await idle(queue)
		expect(engine.calls[1]).toEqual({ ...engine.calls[0], path: '/media/b.wav' })
		expect(engine.calls[1]).toMatchObject({ init_prompt: 'names', translate: true })
		expect(engine.calls[1]).not.toHaveProperty('vad_model')
		expect(store.save.mock.calls.map(([input]) => (input as { modelPath: string }).modelPath)).toEqual(['/models/model.bin', '/models/model.bin'])
	})

	it('a file added after the model was switched waits for that model, within the same run', async () => {
		const queue = await start('a', 'b')
		choose({ modelPath: '/models/whisper.bin', modelOptions: { lang: 'he' } })
		act(() => queue.current.enqueue([file('c')]))
		await finish()
		await waitFor(() => expect(engine.calls).toHaveLength(2))
		expect(engine.loads).toEqual(['/models/model.bin'])
		await finish()
		await waitFor(() => expect(engine.calls).toHaveLength(3))
		expect(engine.loads).toEqual(['/models/model.bin', '/models/whisper.bin'])
		expect(engine.calls.map((call) => call.lang)).toEqual(['en', 'en', 'he'])
		expect(queue.current.batch).toMatchObject({ total: 3, done: 2 })
		expect(queue.current.batchSummary).toBeNull()
		await finish()
		await idle(queue)
		await waitFor(() => expect(queue.current.batchSummary?.total).toBe(3))
	})

	it('a paused queue continues on the model its files were added with', async () => {
		const queue = await start('a', 'b')
		await act(async () => engine.fail?.({ code: 'disk_full', message: '' }))
		await idle(queue)
		choose({ modelPath: '/models/parakeet.gguf' })
		act(() => queue.current.resume())
		await waitFor(() => expect(engine.calls).toHaveLength(2))
		expect(engine.loads).toEqual(['/models/model.bin', '/models/model.bin'])
	})

	it('a missing file is skipped before its model is loaded', async () => {
		const queue = await start('a')
		choose({ modelPath: '/models/whisper.bin' })
		act(() => queue.current.enqueue([file('gone')]))
		choose({ modelPath: '/models/model.bin' })
		act(() => queue.current.enqueue([file('c')]))
		engine.missing = ['/media/gone.wav']
		await finish()
		await waitFor(() => expect(paths()).toEqual(['/media/a.wav', '/media/c.wav']))
		expect(queue.current.files.map((job) => job.status)).toEqual(['done', 'error', 'running'])
		expect(engine.loads).toEqual(['/models/model.bin'])
	})

	it('checks each file by its own language and model, also one that joins the run later', async () => {
		const speaks = (...languages: string[]) => ({ capabilities: { languages, language_detection: false, requires_vad: false } })
		engine.metadata = { '/models/model.bin': speaks('en'), '/models/hebrew.bin': speaks('he-IL') }
		const queue = await start('a')
		// The selected model knows Hebrew; the one running does not.
		choose({ modelOptions: { lang: 'he' } })
		act(() => queue.current.enqueue([file('b')]))
		choose({ modelPath: '/models/hebrew.bin', modelMetadata: engine.metadata['/models/hebrew.bin'] })
		act(() => queue.current.enqueue([file('c')]))
		choose({ modelOptions: { lang: 'en' } })
		act(() => queue.current.enqueue([file('d')]))
		await finish()
		await waitFor(() => expect(engine.calls).toHaveLength(2))
		await finish()
		await idle(queue)
		expect(queue.current.files.map((job) => job.status)).toEqual(['done', 'error', 'done', 'error'])
		expect(engine.calls.map((call) => call.lang)).toEqual(['en', 'he-IL'])
		expect(engine.loads).toEqual(['/models/model.bin', '/models/hebrew.bin'])
	})

	it('a model that does not load fails only its own files', async () => {
		engine.broken = '/models/broken.bin'
		const queue = await start('a')
		choose({ modelPath: engine.broken })
		act(() => queue.current.enqueue([file('b')]))
		choose({ modelPath: '/models/model.bin' })
		act(() => queue.current.enqueue([file('c')]))
		await finish()
		await waitFor(() => expect(paths()).toEqual(['/media/a.wav', '/media/c.wav']))
		expect(queue.current.files.map((job) => job.status)).toEqual(['done', 'error', 'running'])
	})

	it('an engine that memory killed and that does not come back fails only the files of its model', async () => {
		const queue = await start('a', 'b')
		choose({ modelPath: '/models/other.bin' })
		act(() => queue.current.enqueue([file('c')]))
		engine.broken = '/models/model.bin'
		const message = 'vibe-server process died during transcription\n\nvibe-server stderr: memory allocation of 536870912 bytes failed'
		await act(async () => engine.fail?.({ code: 'internal_error', message }))
		await waitFor(() => expect(paths()).toEqual(['/media/a.wav', '/media/c.wav']))
		expect(queue.current.files.map((job) => job.status)).toEqual(['error', 'error', 'running'])
		expect(engine.loads).toEqual(['/models/model.bin', '/models/model.bin', '/models/other.bin'])
	})

	it('a declined speaker model turns speakers off for every waiting file', async () => {
		preference.diarizeEnabled = true
		gates.ready = false
		const queue = await start('a', 'b')
		await finish()
		await waitFor(() => expect(engine.calls).toHaveLength(2))
		expect(preference.setDiarizeEnabled).toHaveBeenCalledWith(false)
		expect(engine.calls.some((call) => call.diarize_model)).toBe(false)
		expect(queue.current.running).toBe(true)
	})

	it('stays home when a file finishes and the next one starts', async () => {
		const queue = await start('a', 'b')
		act(() => queue.current.reset())
		await finish()
		await waitFor(() => expect(engine.calls).toHaveLength(2))
		expect(queue.current.selectedId).toBeNull()
		await finish()
		await idle(queue)
		expect(queue.current.selectedId).toBeNull()
	})

	it('keeps a result nobody has seen until they look, then clears it as before', async () => {
		const queue = await start('a')
		act(() => queue.current.reset())
		await finish('only copy')
		await idle(queue)
		expect(queue.current.background).toMatchObject({ status: 'done' })

		act(() => queue.current.reset())
		open(queue, 'older')
		expect(queue.current.background?.segments[0].text).toBe('only copy')

		act(() => queue.current.showRun())
		expect(queue.current.selectedJob?.segments[0].text).toBe('only copy')
		act(() => queue.current.reset())
		expect(queue.current.jobs).toEqual([])
		expect(queue.current.background).toBeNull()
	})

	it('a paused queue keeps its files and its Continue', async () => {
		const queue = await start('a', 'b')
		act(() => queue.current.reset())
		await act(async () => engine.fail?.({ code: 'disk_full', message: '' }))
		await idle(queue)
		expect(queue.current.selectedId).toBeNull()
		act(() => queue.current.reset())
		expect(queue.current.background).toMatchObject({ status: 'error', path: '/media/a.wav' })
		expect(queue.current.files.map((job) => job.status)).toEqual(['error', 'queued'])

		act(() => queue.current.showRun())
		act(() => queue.current.resume())
		await waitFor(() => expect(paths()).toEqual(['/media/a.wav', '/media/a.wav']))
	})
})

describe('reading a saved transcript while the queue works', () => {
	it('opens it without touching the queue, and nothing that finishes moves the reader', async () => {
		const queue = await start('a', 'b')
		open(queue, 'older')
		expect(queue.current.selectedJob).toMatchObject({ name: 'older', status: 'done' })
		expect(queue.current.files).toHaveLength(2)
		expect(queue.current.batch?.total).toBe(2)
		expect(queue.current.background?.id).toBe(queue.current.activeId)

		await finish()
		await waitFor(() => expect(engine.calls).toHaveLength(2))
		await finish()
		await idle(queue)
		expect(queue.current.selectedJob?.name).toBe('older')
		expect(queue.current.files.map((job) => job.status)).toEqual(['done', 'done'])
		expect(queue.current.unexportedCount).toBe(2)
	})

	it('sends streamed lines to the running file, and edits and summaries to the one they belong to', async () => {
		const queue = await start('a')
		const running = queue.current.activeId as string
		open(queue, 'older')
		const older = queue.current.selectedId as string
		act(() => engine.listeners.get('new_segment')?.({ payload: segment('live') }))
		act(() => queue.current.setSegments(older, [segment('edited')]))
		// Another transcript opens while the first one's summary is still being written.
		open(queue, 'newer')
		act(() => queue.current.setJobSummary(older, 'short'))

		const texts = (id: string) => queue.current.jobs.find((job) => job.id === id)?.segments.map((line) => line.text)
		expect(texts(running)).toEqual(['live'])
		expect(texts(older)).toEqual(['edited'])
		await waitFor(() => expect(store.updateSegments).toHaveBeenCalledWith('/projects/older/transcript.vibe.json', [segment('edited')]))
		await waitFor(() => expect(store.updateSummary).toHaveBeenCalledWith('/projects/older/transcript.vibe.json', 'short'))
	})

	it('opens a project the session already holds as that job, not as a second copy', async () => {
		const queue = await start('a')
		open(queue, 'older')
		const older = queue.current.selectedId as string
		act(() => queue.current.setSegments(older, [segment('edited')]))
		act(() => queue.current.showRun())
		open(queue, 'older')
		expect(queue.current.selectedId).toBe(older)
		expect(queue.current.selectedJob?.segments[0].text).toBe('edited')
		expect(queue.current.jobs).toHaveLength(2)
	})

	it('a file added meanwhile waits in the queue and leaves the reader alone', async () => {
		const queue = await start('a')
		open(queue, 'older')
		act(() => queue.current.enqueue([file('b')]))
		expect(queue.current.selectedJob?.name).toBe('older')
		expect(queue.current.files.map((job) => job.status)).toEqual(['running', 'queued'])
	})

	it('cancelling the queue leaves the open transcript as it is', async () => {
		const queue = await start('a', 'b')
		open(queue, 'older')
		act(() => queue.current.cancelAll())
		await finish('partial')
		await idle(queue)
		expect(queue.current.files.map((job) => job.status)).toEqual(['cancelled', 'cancelled'])
		expect(queue.current.selectedJob).toMatchObject({ name: 'older', status: 'done' })
	})
})

it('a recording that ends while a file transcribes waits for its turn', async () => {
	const queue = await start('a')
	act(() => queue.current.reset())
	act(() => {
		const id = queue.current.hydrate(...saved('Record-standup', []), '/projects/Record-standup/audio.wav', 'record')
		queue.current.transcribeJob(id)
	})
	expect(queue.current.files.map((job) => job.status)).toEqual(['running', 'queued'])
	expect(queue.current.selectedJob?.status).toBe('queued')
	expect(engine.calls).toHaveLength(1)

	await finish()
	await waitFor(() => expect(paths()).toEqual(['/media/a.wav', '/projects/Record-standup/audio.wav']))
	expect(engine.mostAtOnce).toBe(1)
	await finish('spoken')
	await idle(queue)
	await waitFor(() => expect(store.updateText).toHaveBeenCalledWith('/projects/Record-standup/transcript.vibe.json', [segment('spoken')], undefined))
})

describe('the queue itself', () => {
	it('does not leave a file with text for the next one', async () => {
		const queue = await start('a', 'b')
		const first = queue.current.selectedId
		await finish()
		await waitFor(() => expect(engine.calls).toHaveLength(2))
		expect(queue.current.selectedId).toBe(first)
	})

	it('takes one waiting file out and runs the rest (#200)', async () => {
		const queue = await start('a', 'b', 'c')
		const [a, b] = queue.current.files
		act(() => queue.current.selectJob(b.id))
		act(() => queue.current.removeJob(b.id))
		expect(queue.current.files.map((job) => job.path)).toEqual(['/media/a.wav', '/media/c.wav'])
		expect(queue.current.selectedId).toBe(a.id)
		expect(queue.current.batch?.total).toBe(2)

		// The running file is cancelled, never removed.
		act(() => queue.current.removeJob(a.id))
		expect(queue.current.files).toHaveLength(2)
		await finish()
		await waitFor(() => expect(paths()).toEqual(['/media/a.wav', '/media/c.wav']))
	})

	it('runs a file added while a cancel winds down', async () => {
		const queue = await start('a', 'b')
		act(() => queue.current.cancelAll())
		act(() => queue.current.reset())
		act(() => queue.current.enqueue([file('c')]))
		await finish('partial')
		await waitFor(() => expect(paths()).toEqual(['/media/a.wav', '/media/c.wav']))
		expect(queue.current.files.map((job) => job.status)).toEqual(['cancelled', 'cancelled', 'running'])
		expect(queue.current.isAborting).toBe(false)
		expect(queue.current.batch).toBeNull()
	})

	it('keeps the lines of a cancelled file nobody has looked at', async () => {
		const queue = await start('a')
		act(() => queue.current.cancelAll())
		act(() => queue.current.reset())
		await finish('only copy')
		await idle(queue)
		open(queue, 'older')
		expect(queue.current.background).toMatchObject({ status: 'cancelled', segments: [segment('only copy')] })
	})

	it('tries a file again with the settings of now, and taking it out of the line keeps its text', async () => {
		const queue = await start('a', 'b')
		const [a] = queue.current.files
		act(() => queue.current.cancelCurrent())
		await finish('only copy')
		await waitFor(() => expect(engine.calls).toHaveLength(2))
		choose({ modelOptions: { lang: 'he' }, modelPath: '/models/other.bin' })
		act(() => queue.current.retryJob(a.id))
		act(() => queue.current.removeJob(a.id))
		expect(queue.current.files[0]).toMatchObject({ status: 'cancelled', segments: [segment('only copy')] })
		expect(queue.current.selectedId).toBe(a.id)

		act(() => queue.current.retryJob(a.id))
		await finish()
		await waitFor(() => expect(engine.calls).toHaveLength(3))
		expect(engine.calls[2]).toMatchObject({ path: '/media/a.wav', lang: 'he' })
		expect(engine.loads).toEqual(['/models/model.bin', '/models/other.bin'])
	})

	it('a waiting file follows its media when the project that holds it is renamed', async () => {
		const queue = await start('a')
		const inside = { name: 'Record', path: '/projects/Record/audio.wav', projectName: 'Record' }
		act(() => queue.current.enqueue([inside]))
		store.rename.mockResolvedValueOnce({ path: '/projects/Standup/transcript.vibe.json', mediaPath: '/projects/Standup/audio.wav' })
		await act(async () => void (await queue.current.renameProject('/projects/Record/transcript.vibe.json', 'Standup')))
		await finish()
		await waitFor(() => expect(paths()).toEqual(['/media/a.wav', '/projects/Standup/audio.wav']))
	})

	it('a transcript that could not be saved stays one click away, and opens as itself', async () => {
		preference.saveTranscripts = true
		const queue = await start('a')
		const { id } = queue.current.files[0]
		await finish('only copy')
		await waitFor(() => expect(queue.current.files[0].saveFailed).toBe(true))
		expect(queue.current.keepsJobs()).toBe(false)
		open(queue, 'older')
		open(queue, 'newer')
		expect(queue.current.jobs).toHaveLength(2)
		expect(queue.current.background?.id).toBe(id)
		act(() => queue.current.showRun())
		expect(queue.current.selectedJob?.segments[0].text).toBe('only copy')
	})
})
