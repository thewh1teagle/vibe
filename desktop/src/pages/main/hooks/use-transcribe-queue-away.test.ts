// @vitest-environment jsdom

import { act, renderHook, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TranscriptRecord } from '~/lib/transcripts-store'
import { useTranscribeQueue } from './use-transcribe-queue'

const engine = vi.hoisted(() => ({
	listeners: new Map<string, (event: { payload: unknown }) => void>(),
	emitted: [] as [string, unknown][],
	calls: [] as { path: string; diarize_model?: string }[],
	running: 0,
	mostAtOnce: 0,
	finish: null as ((value: unknown) => void) | null,
	fail: null as ((error: unknown) => void) | null,
}))
const store = vi.hoisted(() => ({ updateSegments: vi.fn(async (..._args: unknown[]) => true), updateSummary: vi.fn(async (..._args: unknown[]) => true) }))
const preference = vi.hoisted(() => ({
	modelPath: '/models/model.bin',
	diarizeEnabled: false,
	stableTimestampsEnabled: false,
	modelMetadata: null,
	modelOptions: { lang: 'en' },
	autoExport: { enabled: false },
	saveTranscripts: false,
}))

vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (command: string, args: { options: { path: string } }) => {
		if (command === 'get_models_folder') return '/models'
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
	updateTranscriptSegments: store.updateSegments,
	updateTranscriptSummary: store.updateSummary,
}))
vi.mock('~/providers/model-gates', () => ({ useModelGates: () => ({ ensureDiarizeModel: vi.fn(async () => true) }) }))
vi.mock('~/providers/preference', () => ({ usePreferenceProvider: () => preference }))

const segment = (text: string) => ({ start: 0, stop: 100, text })
const file = (name: string) => ({ name: `${name}.wav`, path: `/media/${name}.wav` })
const saved = (name: string, segments = [segment(`${name} text`)]): [TranscriptRecord, string] => [
	{ version: 1, name, sourcePath: `/media/${name}.mp3`, createdAt: '', segments },
	`/projects/${name}/transcript.vibe.json`,
]

async function start(...names: string[]) {
	const { result } = renderHook(() => useTranscribeQueue())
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
	engine.running = 0
	engine.mostAtOnce = 0
	preference.diarizeEnabled = false
	store.updateSegments.mockClear()
	store.updateSummary.mockClear()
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

	it('options switched on there apply to the files still waiting', async () => {
		const queue = await start('a', 'b')
		preference.diarizeEnabled = true
		await finish()
		await waitFor(() => expect(engine.calls).toHaveLength(2))
		expect(engine.calls[0].diarize_model).toBeUndefined()
		expect(engine.calls[1].diarize_model).toMatch(/^\/models\//)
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
		expect(store.updateSegments).toHaveBeenCalledWith('/projects/older/transcript.vibe.json', [segment('edited')])
		expect(store.updateSummary).toHaveBeenCalledWith('/projects/older/transcript.vibe.json', 'short')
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
		expect(queue.current.files.map((job) => job.status)).toEqual(['done', 'cancelled'])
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
	await waitFor(() => expect(store.updateSegments).toHaveBeenCalledWith('/projects/Record-standup/transcript.vibe.json', [segment('spoken')]))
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
})
