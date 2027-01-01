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
	calls: [] as { path: string; resolve: (value: unknown) => void; reject: (error: unknown) => void }[],
	save: vi.fn(),
	update: vi.fn(),
	updateSegments: vi.fn(async () => true),
	reload: null as Promise<unknown> | null,
	exported: vi.fn(async (_input: { summary?: string }) => ({ status: 'exported', paths: [], formats: [], folder: '' })),
	loadError: null as unknown,
}))
vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (command: string, args: { options: { path: string } }) => {
		if (command === 'load_model' && mocks.loadError) throw mocks.loadError
		if (command === 'load_model' && mocks.reload && mocks.calls.length > 0) return mocks.reload
		if (command === 'missing_files') return []
		if (command !== 'transcribe') return 'ok'
		return new Promise((resolve, reject) => mocks.calls.push({ path: args.options.path, resolve, reject }))
	}),
}))
vi.mock('@tauri-apps/api/event', () => ({
	emit: vi.fn(),
	listen: vi.fn(async (event: string, handler: (event: { payload: unknown }) => void) => {
		mocks.listeners.set(event, handler)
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
	notifyTranscriptsChanged: vi.fn(),
	renameTranscript: vi.fn(async () => null),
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
		dictionary: [],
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
	mocks.loadError = null
	mocks.reload = null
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
		expect(mocks.update).toHaveBeenCalledExactlyOnceWith(saved.recordPath, lines('one', 'two', 'three'), undefined)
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
		expect(mocks.update).toHaveBeenLastCalledWith(saved.recordPath, lines('one', 'two'), undefined)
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
		await settle(() => result.current.retryJob(id))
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
