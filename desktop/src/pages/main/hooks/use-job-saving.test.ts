// @vitest-environment jsdom

import { act, renderHook, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { toast } from 'sonner'
import { rememberGpuOutOfMemory } from '~/lib/gpu-memory'
import { m } from '~/paraglide/messages.js'
import { hasUnsavedText } from './queue-engine'
import { reconcileProjectName } from './use-job-saving'
import { useTranscribeQueue } from './use-transcribe-queue'

const mocks = vi.hoisted(() => ({
	listeners: new Map<string, (event: { payload: unknown }) => void>(),
	calls: [] as { path: string; options: Record<string, unknown>; resolve: (value: unknown) => void; reject: (error: unknown) => void }[],
	save: vi.fn(),
	update: vi.fn(),
	updateSegments: vi.fn(async () => true),
	rename: vi.fn(async (_path: string, _name: string, _createdAt?: Date): Promise<object | null> => null),
	removeStaged: vi.fn(async () => undefined),
	changed: vi.fn(),
	dictionary: [] as { from: string; to: string }[],
	reload: null as Promise<unknown> | null,
	exported: vi.fn(async (_input: { summary?: string; segments: { text: string }[] }) => ({ status: 'exported', paths: [], formats: [], folder: '' })),
	loadError: null as unknown,
}))
vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (command: string, args: { options: { path: string } }) => {
		if (command === 'load_model' && mocks.loadError) throw mocks.loadError
		if (command === 'load_model' && mocks.reload && mocks.calls.length > 0) return mocks.reload
		if (command === 'missing_files') return []
		if (command !== 'transcribe') return 'ok'
		return new Promise((resolve, reject) => mocks.calls.push({ path: args.options.path, options: args.options, resolve, reject }))
	}),
}))
vi.mock('@tauri-apps/api/event', () => ({
	emit: vi.fn(),
	listen: vi.fn(async (event: string, handler: (event: { payload: unknown }) => void) => {
		// The queue and its parts can listen to the same event.
		const earlier = mocks.listeners.get(event)
		mocks.listeners.set(event, (payload) => {
			earlier?.(payload)
			handler(payload)
		})
		return () => mocks.listeners.delete(event)
	}),
}))
vi.mock('@tauri-apps/api/webviewWindow', () => ({ getCurrentWebviewWindow: vi.fn() }))
vi.mock('sonner', () => ({ toast: { error: vi.fn(), warning: vi.fn(), success: vi.fn() } }))
vi.mock('~/assets/success.mp3', () => ({ default: '' }))
vi.mock('~/lib/analytics', () => ({
	errorCode: vi.fn(),
	newAttemptId: () => 'a1b2c3d4e5',
	trackGpuOutOfMemory: vi.fn(),
	trackTranscribeCancelled: vi.fn(),
	trackTranscribeFailed: vi.fn(),
	trackTranscribeStarted: vi.fn(),
	trackTranscribeSucceeded: vi.fn(),
}))
vi.mock('~/lib/keep-awake', () => ({ KEEP_AWAKE: { queue: 'queue' }, startKeepAwake: vi.fn(), stopKeepAwake: vi.fn() }))
vi.mock('~/lib/notify', () => ({ notify: vi.fn() }))
vi.mock('~/lib/config-store', () => ({ readConfig: (_key: string, fallback: unknown) => fallback }))
vi.mock('~/lib/auto-export', () => ({ exportTranscript: mocks.exported, tauriExportIo: vi.fn(), sharedFolder: vi.fn(), summarizeResults: () => ({}) }))
vi.mock('~/lib/engine', () => ({ reportEngineMissing: vi.fn() }))
vi.mock('~/lib/gpu-memory', () => ({ runsOnCpuHere: () => false, rememberGpuOutOfMemory: vi.fn() }))
vi.mock('~/providers/model-gates', () => ({ useModelGates: () => ({ ensureDiarizeModel: vi.fn(async () => true) }) }))
vi.mock('~/lib/transcripts-store', () => ({
	notifyTranscriptsChanged: mocks.changed,
	renameTranscript: mocks.rename,
	removeStagedMedia: mocks.removeStaged,
	saveTranscript: mocks.save,
	updateTranscriptText: mocks.update,
	updateTranscriptSegments: mocks.updateSegments,
	updateTranscriptSummary: vi.fn(async () => true),
}))
vi.mock('~/lib/run-preflight', () => ({ preflight: vi.fn(async (preference: object) => ({ preference })) }))
vi.mock('~/providers/preference', () => {
	const preference = {
		modelPath: '/model.bin',
		modelOptions: { lang: 'en' },
		autoExport: { enabled: true },
		exportOptions: {},
		get dictionary() {
			return mocks.dictionary
		},
		saveTranscripts: true,
	}
	return { usePreferenceProvider: () => preference }
})

const lines = (...texts: string[]) => texts.map((text, index) => ({ start: index * 100, stop: index * 100 + 90, text }))
const texts = (segments: { text: string }[]) => segments.map((segment) => segment.text)
const saved = { recordPath: '/vibe/a/transcript.vibe.json', mediaPath: '/vibe/a/audio.wav' }
const settle = (action: () => void) => act(async () => action())

async function start(...names: string[]) {
	const { result } = renderHook(() => useTranscribeQueue())
	await waitFor(() => expect(mocks.listeners.has('transcribe_restart')).toBe(true))
	await settle(() => result.current.enqueue(names.map((name) => ({ name: `${name}.wav`, path: `/media/${name}.wav` }))))
	return result
}

beforeEach(() => {
	vi.clearAllMocks()
	mocks.calls.length = 0
	mocks.listeners.clear()
	mocks.loadError = null
	mocks.reload = null
	mocks.dictionary = []
	mocks.save.mockResolvedValue(saved)
	mocks.update.mockResolvedValue(true)
})

describe('running a stopped file again', () => {
	it('keeps and saves the partial text of a cancelled file, then replaces it on retry', async () => {
		const result = await start('a')
		act(() => result.current.cancelCurrent())
		// The backend answers a cancel with what it has, as a success.
		await settle(() => mocks.calls[0].resolve({ segments: lines('one', 'two') }))
		const job = () => result.current.jobs[0]
		expect(job()).toMatchObject({ status: 'cancelled', savedPath: saved.recordPath })
		expect(texts(job().segments)).toEqual(['one', 'two'])

		await settle(() => result.current.retryJob(job().id))
		expect(job().status).toBe('running')
		// The save moved the media into the project, and the run follows it there.
		expect(mocks.calls[1].path).toBe(saved.mediaPath)
		await settle(() => mocks.calls[1].resolve({ segments: lines('one', 'two', 'three') }))
		expect(job().status).toBe('done')
		expect(mocks.save).toHaveBeenCalledTimes(1)
		expect(mocks.update).toHaveBeenCalledExactlyOnceWith(saved.recordPath, { segments: lines('one', 'two', 'three') })
		// The partial text was not exported, and the finished one is, once.
		expect(mocks.exported).toHaveBeenCalledTimes(1)
		expect(mocks.exported.mock.calls[0][0]).toMatchObject({ segments: lines('one', 'two', 'three') })
	})

	it('a retry cancelled early brings back the longer text and leaves the saved file alone', async () => {
		const result = await start('a')
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[0].resolve({ segments: lines('one', 'two') }))
		await settle(() => result.current.retryJob(result.current.jobs[0].id))
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[1].resolve({ segments: [] }))
		expect(texts(result.current.jobs[0].segments)).toEqual(['one', 'two'])
		expect(mocks.update).not.toHaveBeenCalled()
	})

	it('drops the summary of the partial text when a retry replaces it, on disk and in the export', async () => {
		const result = await start('a')
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[0].resolve({ segments: lines('one') }))
		const { id } = result.current.jobs[0]
		act(() => result.current.setJobSummary(id, 'Only the start.'))

		// A retry that brings nothing keeps the text and its summary.
		await settle(() => result.current.retryJob(id))
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[1].resolve({ segments: [] }))
		expect(result.current.jobs[0].summary).toBe('Only the start.')

		await settle(() => result.current.retryJob(id))
		await settle(() => mocks.calls[2].resolve({ segments: lines('one', 'two') }))
		expect(result.current.jobs[0]).toMatchObject({ status: 'done', summary: undefined })
		expect(mocks.update).toHaveBeenLastCalledWith(saved.recordPath, { segments: lines('one', 'two') })
		expect(mocks.exported.mock.calls[0][0].summary).toBeUndefined()
	})

	it('saves the lines a failed file wrote, and waits for that before running it again', async () => {
		let finishSave!: (value: unknown) => void
		mocks.save.mockImplementation(() => new Promise((resolve) => (finishSave = resolve)))
		const result = await start('a')
		act(() => mocks.listeners.get('new_segment')?.({ payload: lines('one')[0] }))
		await settle(() => mocks.calls[0].reject({ code: 'internal_error', message: 'boom' }))
		expect(mocks.save).toHaveBeenCalledWith(expect.objectContaining({ segments: lines('one') }))
		expect(hasUnsavedText(result.current.jobs[0])).toBe(true)

		await settle(() => result.current.retryJob(result.current.jobs[0].id))
		expect(mocks.calls).toHaveLength(1)
		await settle(() => finishSave(saved))
		await waitFor(() => expect(mocks.calls).toHaveLength(2))
		expect(mocks.calls[1].path).toBe(saved.mediaPath)
	})

	it('saves the lines of a GPU attempt even when the CPU retry is cancelled with fewer', async () => {
		const result = await start('a')
		const stream = (text: string) => act(() => mocks.listeners.get('new_segment')?.({ payload: lines(text)[0] }))
		stream('one')
		stream('two')
		await settle(() => mocks.calls[0].reject({ code: 'gpu_out_of_memory', message: '' }))
		await waitFor(() => expect(mocks.calls).toHaveLength(2))
		stream('one')
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[1].resolve({ segments: lines('one') }))
		const [job] = result.current.jobs
		expect([job.status, texts(job.segments), hasUnsavedText(job)]).toEqual(['cancelled', ['one', 'two'], false])
		expect(texts(mocks.save.mock.calls[0][0].segments)).toEqual(['one', 'two'])
	})

	it('keeps the lines of an attempt the backend started over when the next one is cancelled early', async () => {
		const result = await start('a')
		const { id } = result.current.jobs[0]
		act(() => lines('one', 'two').forEach((payload) => mocks.listeners.get('new_segment')?.({ payload })))
		act(() => mocks.listeners.get('transcribe_restart')?.({ payload: id }))
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[0].resolve({ segments: [] }))
		expect(result.current.jobs[0].status).toBe('cancelled')
		expect(texts(result.current.jobs[0].segments)).toEqual(['one', 'two'])
		expect(mocks.save).toHaveBeenCalledTimes(1)
	})

	it('keeps edited text when a stopped retry wrote no more lines than it had', async () => {
		const result = await start('a')
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[0].resolve({ segments: lines('one') }))
		const { id } = result.current.jobs[0]
		await settle(() => result.current.setSegments(id, lines('One, edited')))
		await settle(() => result.current.retryJob(id, { startOver: true }))
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[1].resolve({ segments: lines('one') }))
		expect(texts(result.current.jobs[0].segments)).toEqual(['One, edited'])
		expect(mocks.update).not.toHaveBeenCalled()
	})

	it('cancels a file that is still waiting for its own save', async () => {
		let finishSave!: (value: unknown) => void
		mocks.save.mockImplementation(() => new Promise((resolve) => (finishSave = resolve)))
		const result = await start('a')
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[0].resolve({ segments: lines('one') }))
		await settle(() => result.current.retryJob(result.current.jobs[0].id))
		act(() => result.current.cancelAll())
		expect(result.current.jobs[0].status).toBe('cancelled')
		await settle(() => finishSave(saved))
		await waitFor(() => expect(result.current.running).toBe(false))
		expect(result.current.jobs[0]).toMatchObject({ status: 'cancelled', segments: lines('one') })
		expect(result.current.isAborting).toBe(false)
		expect(mocks.calls).toHaveLength(1)
	})

	it('cancels a file while the model is reloaded on the CPU', async () => {
		let finishReload!: (value: unknown) => void
		mocks.reload = new Promise((resolve) => (finishReload = resolve))
		const result = await start('a')
		await settle(() => mocks.calls[0].reject({ code: 'gpu_out_of_memory', message: '' }))
		act(() => result.current.cancelCurrent())
		await settle(() => finishReload('ok'))
		await waitFor(() => expect(result.current.running).toBe(false))
		expect(result.current.jobs[0].status).toBe('cancelled')
		expect(mocks.calls).toHaveLength(1)
	})

	it('remembers a model as too big for the GPU only when the engine says so', async () => {
		const systemMemory =
			'vibe-server process died during transcription (exited with code -1)\n\nvibe-server stderr: memory allocation of 536870912 bytes failed'
		await start('a')
		await settle(() => mocks.calls[0].reject({ code: 'internal_error', message: systemMemory }))
		expect(rememberGpuOutOfMemory).not.toHaveBeenCalled()

		mocks.calls.length = 0
		await start('b')
		await settle(() => mocks.calls[0].reject({ code: 'gpu_out_of_memory', message: '' }))
		expect(rememberGpuOutOfMemory).toHaveBeenCalledExactlyOnceWith('/model.bin')
	})

	it('retries a failed file, and marks the ones that ran out of memory', async () => {
		const result = await start('a', 'b')
		await settle(() => mocks.calls[0].reject({ code: 'out_of_memory', message: 'failed to allocate' }))
		await settle(() => mocks.calls[1].reject({ code: 'invalid_request', message: 'not audio' }))
		expect(result.current.jobs.map((job) => [job.status, job.outOfMemory])).toEqual([
			['error', true],
			['error', false],
		])
		await settle(() => result.current.retryJob(result.current.jobs[0].id))
		expect(result.current.jobs[0]).toMatchObject({ status: 'running', error: undefined, outOfMemory: undefined })
	})

	it('marks every file when the model itself does not fit', async () => {
		mocks.loadError = { code: 'out_of_memory', message: 'failed to allocate' }
		const result = await start('a', 'b')
		await waitFor(() => expect(result.current.jobs.every((job) => job.status === 'error' && job.outOfMemory)).toBe(true))
	})

	it('continues a paused run', async () => {
		const result = await start('a', 'b')
		await settle(() => mocks.calls[0].reject({ code: 'disk_full', message: '' }))
		await waitFor(() => expect(result.current.pause).not.toBeNull())
		await settle(() => result.current.retryJob(result.current.jobs[0].id))
		expect(result.current.pause).toBeNull()
		expect(result.current.jobs.map((job) => job.status)).toEqual(['running', 'queued'])
	})
})

describe('continuing a stopped file', () => {
	const place: Record<string, number> = { one: 0, two: 100, thr: 200, three: 200, fo: 300 }
	const stream = (text: string) => act(() => mocks.listeners.get('new_segment')?.({ payload: { start: place[text], stop: place[text] + 90, text } }))
	const checkpoint = (state: string, segments: number) =>
		act(() => mocks.listeners.get('transcribe_checkpoint')?.({ payload: { state, segments, time: segments * 10 } }))
	const progress = (payload: number) => act(() => mocks.listeners.get('transcribe_progress')?.({ payload }))

	/** Cancelled after two lines and the start of a third that no checkpoint covers. */
	async function stopped() {
		const result = await start('a')
		expect(mocks.calls[0].options).toMatchObject({ checkpoints: true })
		expect(mocks.calls[0].options).not.toHaveProperty('resume_from')
		stream('one')
		stream('two')
		progress(40)
		checkpoint('after two', 2)
		stream('thr')
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[0].resolve({ segments: lines('one', 'two', 'thr') }))
		return result
	}

	it('keeps what the last checkpoint covers, goes on from there and joins the rest', async () => {
		const result = await stopped()
		const job = () => result.current.jobs[0]
		expect(texts(job().segments)).toEqual(['one', 'two'])
		expect(mocks.save.mock.calls[0][0]).toMatchObject({ segments: lines('one', 'two'), resume: { state: 'after two', time: 20, progress: 40 } })

		await settle(() => result.current.retryJob(job().id))
		expect(mocks.calls[1].options).toMatchObject({ resume_from: 'after two' })
		expect(job()).toMatchObject({ status: 'running', progress: 40 })
		expect(texts(job().segments)).toEqual(['one', 'two'])
		stream('three')
		await settle(() => mocks.calls[1].resolve({ segments: lines('three') }))
		expect(job()).toMatchObject({ status: 'done', resume: undefined })
		expect(texts(job().segments)).toEqual(['one', 'two', 'three'])
		expect(texts(mocks.exported.mock.calls[0][0].segments)).toEqual(['one', 'two', 'three'])
		expect(mocks.update.mock.lastCall?.[1].resume).toBeUndefined()
	})

	it('can stop and continue again, counting lines from the whole text', async () => {
		const result = await stopped()
		const { id } = result.current.jobs[0]
		await settle(() => result.current.retryJob(id))
		stream('three')
		checkpoint('after three', 1)
		stream('fo')
		await settle(() => mocks.calls[1].reject({ code: 'internal_error', message: 'the engine died' }))
		expect(result.current.jobs[0]).toMatchObject({ status: 'error', resume: { state: 'after three', lines: 3 } })
		expect(texts(result.current.jobs[0].segments)).toEqual(['one', 'two', 'three'])
		await settle(() => result.current.retryJob(id))
		expect(mocks.calls[2].options).toMatchObject({ resume_from: 'after three' })
	})

	it("keeps the user's edits when it goes on", async () => {
		const result = await stopped()
		const { id } = result.current.jobs[0]
		await settle(() => result.current.setSegments(id, lines('one and two, merged')))
		await settle(() => result.current.retryJob(id))
		// Stopped before the next checkpoint: this line will come again, so it is not kept.
		stream('three')
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[1].resolve({ segments: lines('three') }))
		expect(texts(result.current.jobs[0].segments)).toEqual(['one and two, merged'])
		await settle(() => result.current.retryJob(id))
		await settle(() => mocks.calls[2].resolve({ segments: lines('three') }))
		expect(texts(result.current.jobs[0].segments)).toEqual(['one and two, merged', 'three'])
	})

	it('starts over by itself when the engine refuses, and asks first when the text was edited', async () => {
		const result = await stopped()
		const { id } = result.current.jobs[0]
		const refuse = (call: number) => settle(() => mocks.calls[call].reject({ code: 'cannot_resume', message: 'the audio is not the same' }))
		await settle(() => result.current.retryJob(id))
		await refuse(1)
		await waitFor(() => expect(mocks.calls).toHaveLength(3))
		expect(mocks.calls[2].options).not.toHaveProperty('resume_from')
		expect(result.current.jobs[0].segments).toEqual([])
		stream('one')
		stream('two')
		stream('three')
		checkpoint('again', 3)
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[2].resolve({ segments: lines('one', 'two', 'three') }))

		await settle(() => result.current.setSegments(id, lines('mine')))
		await settle(() => result.current.retryJob(id))
		await refuse(3)
		expect(mocks.calls).toHaveLength(4)
		expect(result.current.jobs[0]).toMatchObject({ status: 'error', error: m.cannotContinue(), resume: undefined })
		expect(texts(result.current.jobs[0].segments)).toEqual(['mine'])
	})

	it('starts over when asked, and brings the text back when that is cancelled early', async () => {
		const result = await stopped()
		const { id } = result.current.jobs[0]
		await settle(() => result.current.retryJob(id, { startOver: true }))
		expect(mocks.calls[1].options).not.toHaveProperty('resume_from')
		expect(result.current.jobs[0]).toMatchObject({ segments: [], progress: 0 })
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[1].resolve({ segments: [] }))
		expect(texts(result.current.jobs[0].segments)).toEqual(['one', 'two'])
		await settle(() => result.current.retryJob(id))
		expect(mocks.calls[2].options).toMatchObject({ resume_from: 'after two' })
	})

	/** The backend moved the engine to the CPU: what the GPU wrote is not continued there. */
	async function gpuFails(id: string, call: number) {
		act(() => mocks.listeners.get('transcribe_restart')?.({ payload: id }))
		await settle(() => mocks.calls[call].reject({ code: 'cannot_resume', message: 'the model was loaded in another setup' }))
	}

	it('starts over on the CPU when the GPU fails in the backend, and keeps what the GPU wrote until there is more', async () => {
		const result = await stopped()
		const { id } = result.current.jobs[0]
		await settle(() => result.current.retryJob(id))
		stream('three')
		checkpoint('after three', 1)
		await gpuFails(id, 1)
		await waitFor(() => expect(mocks.calls).toHaveLength(3))
		expect(texts(mocks.update.mock.lastCall?.[1].segments)).toEqual(['one', 'two', 'three'])
		expect(mocks.calls[2].options).not.toHaveProperty('resume_from')
		expect(result.current.jobs[0]).toMatchObject({ status: 'running', segments: [], progress: 0 })
		stream('one')
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[2].resolve({ segments: lines('one') }))
		expect(texts(result.current.jobs[0].segments)).toEqual(['one', 'two', 'three'])
	})

	it('asks before the CPU replaces edited text, and keeps the edits with what the GPU added', async () => {
		const result = await stopped()
		const { id } = result.current.jobs[0]
		await settle(() => result.current.setSegments(id, lines('mine')))
		await settle(() => result.current.retryJob(id))
		stream('three')
		checkpoint('after three', 1)
		await gpuFails(id, 1)
		expect(mocks.calls).toHaveLength(2)
		expect(result.current.jobs[0]).toMatchObject({ status: 'error', error: m.cannotContinue(), edited: true })
		expect(texts(result.current.jobs[0].segments)).toEqual(['mine', 'three'])
		// Not finished: without this the saved project would open as if it were.
		expect(mocks.update.mock.lastCall?.[1]).toMatchObject({ edited: true, resume: { state: 'after three' } })
	})

	it('starts over on the CPU when the GPU runs out of memory', async () => {
		const result = await start('a')
		stream('one')
		checkpoint('on the GPU', 1)
		await settle(() => mocks.calls[0].reject({ code: 'gpu_out_of_memory', message: '' }))
		await waitFor(() => expect(mocks.calls).toHaveLength(2))
		expect(mocks.calls[1].options).not.toHaveProperty('resume_from')
		expect(result.current.jobs[0]).toMatchObject({ status: 'running', segments: [] })
	})

	describe('while it runs', () => {
		const line = (text: string, start: number) => ({ start, stop: start + 90, text })
		const write = (segment: object) => act(() => mocks.listeners.get('new_segment')?.({ payload: segment }))
		/** A checkpoint when the next write to disk is due. */
		async function saveDue(state: string, segments: number) {
			const now = vi.spyOn(Date, 'now').mockReturnValue(Date.now() + 31_000 * ++due)
			await settle(() => mocks.listeners.get('transcribe_checkpoint')?.({ payload: { state, segments, time: segments * 10 } }))
			now.mockRestore()
		}
		let due = 0
		beforeEach(() => void (due = 0))

		it('never writes less than it wrote before the backend started over', async () => {
			const result = await start('a')
			const { id } = result.current.jobs[0]
			for (const [index, text] of ['one', 'two', 'three'].entries()) write(line(text, index * 100))
			await saveDue('gpu', 3)
			expect(texts(mocks.save.mock.calls[0][0].segments)).toEqual(['one', 'two', 'three'])

			act(() => mocks.listeners.get('transcribe_restart')?.({ payload: id }))
			// Split differently, so as many lines do not mean as much text.
			for (const [index, text] of ['o', 'n', 'e', 't'].entries()) write(line(text, index * 30))
			await saveDue('cpu early', 4)
			expect(mocks.update).not.toHaveBeenCalled()
			write(line('wo three four', 220))
			await saveDue('cpu later', 5)
			expect(mocks.update).toHaveBeenCalledTimes(1)
			expect(mocks.update.mock.calls[0][1].segments).toHaveLength(5)
		})

		it('shows nothing of its first write, and becomes that project at the end', async () => {
			const result = await start('a')
			const { id } = result.current.jobs[0]
			write(line('one', 0))
			const before = result.current.jobs[0]
			await saveDue('first', 1)
			expect(mocks.save).toHaveBeenCalledTimes(1)
			const running = result.current.jobs[0]
			// Everything that is drawn or played: the player starts again when the path changes.
			expect({ ...running, resume: undefined, partial: undefined }).toEqual({ ...before, resume: undefined, partial: undefined })
			expect(running.path).toBe('/media/a.wav')
			expect(running.savedPath).toBeUndefined()
			expect(mocks.changed).not.toHaveBeenCalled()
			expect(hasUnsavedText(running)).toBe(true)

			await act(async () => void (await result.current.renameJob(id, 'Interview')))
			expect(mocks.rename).not.toHaveBeenCalled()
			act(() => result.current.setSpeakerName(id, 0, 'Dana'))
			mocks.rename.mockResolvedValueOnce({ path: '/vibe/Interview/transcript.vibe.json', mediaPath: '/vibe/Interview/audio.wav' })
			await settle(() => mocks.calls[0].resolve({ segments: [line('one', 0), line('two', 100)] }))
			expect(mocks.save).toHaveBeenCalledTimes(1)
			expect(mocks.update).toHaveBeenLastCalledWith(
				saved.recordPath,
				expect.objectContaining({ segments: [line('one', 0), line('two', 100)], speakerNames: { 0: 'Dana' }, resume: undefined }),
			)
			expect(mocks.rename).toHaveBeenCalledExactlyOnceWith(saved.recordPath, 'Interview', expect.any(Date))
			expect(result.current.jobs[0]).toMatchObject({
				status: 'done',
				savedPath: '/vibe/Interview/transcript.vibe.json',
				path: '/vibe/Interview/audio.wav',
				partial: undefined,
			})
		})

		it('ends with one project when the file is left before its first write is done', async () => {
			let finishSave!: (value: unknown) => void
			mocks.save.mockImplementationOnce(() => new Promise((resolve) => (finishSave = resolve)))
			const result = await start('a')
			write(line('one', 0))
			await saveDue('first', 1)
			await settle(() => mocks.calls[0].resolve({ segments: [line('one', 0), line('two', 100)] }))
			await waitFor(() => expect(result.current.running).toBe(false))
			await settle(() => result.current.reset())
			expect(result.current.jobs).toEqual([])
			await settle(() => finishSave(saved))
			await waitFor(() => expect(mocks.changed).toHaveBeenCalled())
			expect(mocks.save).toHaveBeenCalledTimes(1)
			expect(mocks.update).toHaveBeenCalledExactlyOnceWith(
				saved.recordPath,
				expect.objectContaining({ segments: [line('one', 0), line('two', 100)], resume: undefined }),
			)
		})

		it('leaves downloaded media to the run, and removes it at the end', async () => {
			const { result } = renderHook(() => useTranscribeQueue())
			await waitFor(() => expect(mocks.listeners.has('transcribe_restart')).toBe(true))
			await settle(() => result.current.enqueue([{ name: 'talk', path: '/temp/talk.m4a', source: 'url' }]))
			write(line('one', 0))
			await saveDue('first', 1)
			expect(mocks.save.mock.calls[0][0]).toMatchObject({ moveSourceMedia: true, sourceInUse: true })
			expect(mocks.removeStaged).not.toHaveBeenCalled()
			await settle(() => mocks.calls[0].resolve({ segments: [line('one', 0)] }))
			expect(mocks.removeStaged).toHaveBeenCalledExactlyOnceWith('/temp/talk.m4a')
			expect(result.current.jobs[0].path).toBe(saved.mediaPath)
		})
	})

	it('writes the whole text with the dictionary as it is when it goes on', async () => {
		mocks.dictionary = [{ from: 'two', to: 'two two' }]
		const result = await stopped()
		const { id } = result.current.jobs[0]
		expect(texts(result.current.jobs[0].segments)).toEqual(['one', 'two two'])
		// The project keeps the engine's own words, so no entry is applied to what another one wrote.
		expect(mocks.save.mock.calls[0][0].resume.original).toEqual([[1, expect.objectContaining({ text: 'two' })]])

		mocks.dictionary = [
			{ from: 'one', to: 'ONE' },
			{ from: 'three', to: 'THREE' },
			{ from: 'two', to: 'two two' },
		]
		await settle(() => result.current.retryJob(id))
		expect(texts(result.current.jobs[0].segments)).toEqual(['ONE', 'two two'])
		stream('three')
		// Added while it runs: at the end it is in all of the text, as in a run that never stopped.
		mocks.dictionary = [{ from: 'two', to: 'TWO' }, ...mocks.dictionary.slice(0, 2)]
		await settle(() => mocks.calls[1].resolve({ segments: lines('three') }))
		expect(texts(result.current.jobs[0].segments)).toEqual(['ONE', 'TWO', 'THREE'])
	})

	it('does not bring back a speaker the user merged before going on', async () => {
		const said = (text: string, speaker: number) => ({ start: place[text], stop: place[text] + 90, text, speaker })
		const say = (text: string, speaker: number) => act(() => mocks.listeners.get('new_segment')?.({ payload: said(text, speaker) }))
		const speakers = () => result.current.jobs[0].segments.map((segment) => segment.speaker)
		const result = await start('a')
		const { id } = result.current.jobs[0]
		say('one', 0)
		say('two', 1)
		checkpoint('after two', 2)
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[0].resolve({ segments: [said('one', 0), said('two', 1)] }))

		await settle(() => result.current.setSegments(id, [said('one', 0), said('two', 0)], { 0: 'Dana' }, { 1: 0 }))
		await settle(() => result.current.retryJob(id))
		// The engine still hears two people, here and after the next stop.
		say('three', 1)
		expect(speakers()).toEqual([0, 0, 0])
		checkpoint('after three', 1)
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[1].resolve({ segments: [said('three', 1)] }))
		expect(mocks.update.mock.lastCall?.[1]).toMatchObject({ edited: true, resume: { state: 'after three', merged: { 1: 0 } } })
		await settle(() => result.current.retryJob(id))
		await settle(() => mocks.calls[2].resolve({ segments: [said('fo', 1)] }))
		expect(speakers()).toEqual([0, 0, 0, 0])
		expect(result.current.jobs[0]).toMatchObject({ status: 'done', speakerNames: { 0: 'Dana' } })
	})

	it('detects speakers anew when the file starts over', async () => {
		const result = await stopped()
		const { id } = result.current.jobs[0]
		await settle(() => result.current.setSegments(id, lines('one', 'two'), {}, { 1: 0 }))
		await settle(() => result.current.retryJob(id, { startOver: true }))
		await settle(() => mocks.calls[1].resolve({ segments: [{ ...lines('one')[0], speaker: 1 }] }))
		expect(result.current.jobs[0].segments[0].speaker).toBe(1)
	})

	it('leaves edited lines as the user wrote them, whatever the dictionary says', async () => {
		mocks.dictionary = [{ from: 'two', to: 'TWO' }]
		const result = await stopped()
		const { id } = result.current.jobs[0]
		await settle(() => result.current.setSegments(id, lines('one', 'two, by hand')))
		await settle(() => result.current.retryJob(id))
		await settle(() => mocks.calls[1].resolve({ segments: lines('two') }))
		expect(texts(result.current.jobs[0].segments)).toEqual(['one', 'two, by hand', 'TWO'])
	})

	it('writes a running file to its project now and then, and offers to continue it after a restart', async () => {
		const now = vi.spyOn(Date, 'now')
		const result = await start('a')
		stream('one')
		checkpoint('early', 1)
		expect(mocks.save).not.toHaveBeenCalled()
		now.mockReturnValue(Date.now() + 31_000)
		stream('two')
		await settle(() => mocks.listeners.get('transcribe_checkpoint')?.({ payload: { state: 'later', segments: 2, time: 20 } }))
		now.mockRestore()
		expect(mocks.save).toHaveBeenCalledTimes(1)
		expect(texts(mocks.save.mock.calls[0][0].segments)).toEqual(['one', 'two'])
		expect(mocks.save.mock.calls[0][0].resume).toMatchObject({ state: 'later' })
		const { resume } = mocks.save.mock.calls[0][0]
		await settle(() => mocks.calls[0].resolve({ segments: lines('one', 'two', 'three') }))
		expect(mocks.update).toHaveBeenLastCalledWith(saved.recordPath, { segments: lines('one', 'two', 'three') })

		const record = { version: 1, name: 'A', sourcePath: '/a.wav', createdAt: '', segments: lines('one', 'two'), resume }
		let id: string | null = null
		act(() => void (id = result.current.hydrate(record, saved.recordPath)))
		expect(result.current.selectedJob).toMatchObject({ status: 'cancelled' })
		await settle(() => result.current.retryJob(id!))
		expect(mocks.calls[1].options).toMatchObject({ resume_from: 'later' })
	})
})

describe('a transcript that could not be saved', () => {
	it('says so, survives opening another project, and saves what is on screen on retry', async () => {
		mocks.save.mockResolvedValueOnce(null)
		const result = await start('a')
		await settle(() => mocks.calls[0].resolve({ segments: lines('one') }))
		const { id } = result.current.jobs[0]
		await waitFor(() => expect(result.current.jobs[0].saveFailed).toBe(true))
		expect(toast.error).toHaveBeenCalledWith(m.transcriptNotSaved(), expect.objectContaining({ description: result.current.jobs[0].name }))

		act(() => result.current.setSpeakerName(id, 0, 'Dana'))
		act(() => void result.current.hydrate({ version: 1, name: 'Older', sourcePath: '/o.wav', createdAt: '', segments: [] }, '/o/transcript.vibe.json'))
		expect(result.current.jobs).toHaveLength(2)

		await act(() => result.current.saveJob(id))
		expect(mocks.save).toHaveBeenLastCalledWith(expect.objectContaining({ segments: lines('one'), speakerNames: { 0: 'Dana' } }))
		expect(result.current.jobs[0]).toMatchObject({ saveFailed: undefined, savedPath: saved.recordPath })
	})

	it('writes an edit made while the project is still being created', async () => {
		let finishSave!: (value: unknown) => void
		mocks.save.mockImplementation(() => new Promise((resolve) => (finishSave = resolve)))
		const result = await start('a')
		await settle(() => mocks.calls[0].resolve({ segments: lines('one') }))
		await settle(() => result.current.setSegments(result.current.jobs[0].id, lines('edited')))
		expect(mocks.updateSegments).not.toHaveBeenCalled()
		await settle(() => finishSave(saved))
		await waitFor(() => expect(mocks.updateSegments).toHaveBeenCalledExactlyOnceWith(saved.recordPath, lines('edited')))
	})

	it('stops warning once every line of it was deleted', async () => {
		mocks.save.mockResolvedValueOnce(null)
		const result = await start('a')
		await settle(() => mocks.calls[0].resolve({ segments: lines('one') }))
		const { id } = result.current.jobs[0]
		await settle(() => result.current.setSegments(id, []))
		await act(() => result.current.saveJob(id))
		expect(result.current.jobs[0].saveFailed).toBeUndefined()
	})

	it('saves a new project when the old one can no longer be written, without moving its media', async () => {
		const result = await start('a')
		act(() => result.current.cancelCurrent())
		await settle(() => mocks.calls[0].resolve({ segments: lines('one') }))
		mocks.update.mockResolvedValue(false)
		await settle(() => result.current.retryJob(result.current.jobs[0].id))
		await settle(() => mocks.calls[1].resolve({ segments: lines('one', 'two') }))
		expect(mocks.save).toHaveBeenLastCalledWith(expect.objectContaining({ segments: lines('one', 'two'), moveSourceMedia: false }))
	})
})

describe('project name reconciliation', () => {
	it('keeps reconciling when the live title changes during a slow rename', async () => {
		let liveName = 'Second draft'
		const rename = vi.fn(async (_path: string, name: string) => {
			if (name === 'Second draft') liveName = 'Final title'
			return {
				path: `/projects/${name}/transcript.vibe.json`,
				mediaPath: `/projects/${name}/audio.wav`,
				name,
				createdAt: new Date(0),
			}
		})

		const result = await reconcileProjectName(
			'Original',
			{ recordPath: '/projects/Original/transcript.vibe.json', mediaPath: '/projects/Original/audio.wav' },
			() => liveName,
			rename,
		)

		expect(rename.mock.calls.map(([, name]) => name)).toEqual(['Second draft', 'Final title'])
		expect(result).toEqual({
			recordPath: '/projects/Final title/transcript.vibe.json',
			mediaPath: '/projects/Final title/audio.wav',
		})
	})
})
