// @vitest-environment jsdom

import { act, renderHook, waitFor } from '@testing-library/react'
import { createElement, type ReactNode } from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { toast } from 'sonner'
import { trackTranscribeCancelled, trackTranscribeFailed, trackTranscribeStarted } from '~/lib/analytics'
import { reportEngineMissing } from '~/lib/engine'
import { rememberGpuOutOfMemory } from '~/lib/gpu-memory'
import { ErrorModalContext } from '~/providers/error-modal'
import { preflight } from '~/lib/run-preflight'
import { renameTranscript, type TranscriptEntry } from '~/lib/transcripts-store'
import { useTranscribeQueue } from './use-transcribe-queue'

const tauri = vi.hoisted(() => ({
	preflightStop: null as string | null,
	preflightWaits: false,
	listeners: new Map<string, (event: { payload: unknown }) => void>(),
	emitted: [] as [string, unknown][],
	transcribeCalls: [] as Record<string, unknown>[],
	finishTranscribe: null as ((value: unknown) => void) | null,
	failTranscribe: null as ((error: unknown) => void) | null,
	loadModelError: null as unknown,
	loadModelCalls: [] as Record<string, unknown>[],
	missing: [] as string[],
}))
const exporting = vi.hoisted(() => ({
	settings: { enabled: false, summary: false },
	finish: null as ((result: unknown) => void) | null,
	inputs: [] as { path: string; summary?: string }[],
	addSummary: vi.fn(async (..._args: unknown[]) => undefined),
}))
vi.mock('~/lib/auto-export-run', () => ({
	autoExportTranscript: (input: { path: string; summary?: string }) => {
		if (!exporting.settings.enabled) return Promise.resolve(null)
		exporting.inputs.push(input)
		return new Promise((resolve) => (exporting.finish = resolve))
	},
	addSummaryToExport: exporting.addSummary,
}))

vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (command: string, args: Record<string, unknown>) => {
		if (command === 'missing_files') return (args.paths as string[]).filter((path) => tauri.missing.includes(path))
		if (command === 'load_model') {
			tauri.loadModelCalls.push(args)
			if (tauri.loadModelError) throw tauri.loadModelError
			return 'ok'
		}
		if (command === 'transcribe') {
			tauri.transcribeCalls.push(args)
			return new Promise((resolve, reject) => {
				tauri.finishTranscribe = resolve
				tauri.failTranscribe = reject
			})
		}
		return null
	}),
}))
vi.mock('@tauri-apps/api/event', () => ({
	emit: vi.fn(async (event: string, payload?: unknown) => void tauri.emitted.push([event, payload])),
	listen: vi.fn(async (event: string, handler: (event: { payload: unknown }) => void) => {
		tauri.listeners.set(event, handler)
		return () => tauri.listeners.delete(event)
	}),
}))
vi.mock('@tauri-apps/api/webviewWindow', () => ({ getCurrentWebviewWindow: () => ({ unminimize: vi.fn(), setFocus: vi.fn() }) }))
vi.mock('sonner', () => ({ toast: { error: vi.fn(), warning: vi.fn(), success: vi.fn() } }))
vi.mock('~/assets/success.mp3', () => ({ default: '' }))
vi.mock('~/lib/analytics', () => ({
	errorCode: vi.fn(),
	newAttemptId: () => '0123abcdef',
	trackGpuOutOfMemory: vi.fn(),
	trackTranscribeCancelled: vi.fn(),
	trackTranscribeFailed: vi.fn(),
	trackTranscribeStarted: vi.fn(),
	trackTranscribeSucceeded: vi.fn(),
}))
vi.mock('~/lib/transcripts-store', async (original) => ({
	...(await original<typeof import('~/lib/transcripts-store')>()),
	renameTranscript: vi.fn(async () => null),
}))
vi.mock('~/lib/keep-awake', () => ({ KEEP_AWAKE: { queue: 'queue' }, startKeepAwake: vi.fn(), stopKeepAwake: vi.fn() }))
vi.mock('~/lib/notify', () => ({ notify: vi.fn() }))
vi.mock('~/lib/engine', () => ({ reportEngineMissing: vi.fn() }))
vi.mock('~/lib/gpu-memory', () => ({ runsOnCpuHere: () => false, rememberGpuOutOfMemory: vi.fn() }))
vi.mock('~/providers/model-gates', () => ({ useModelGates: () => ({ ensureDiarizeModel: vi.fn(async () => true) }) }))
vi.mock('~/lib/run-preflight', () => ({
	preflight: vi.fn(async (preference: object, _notice: unknown, signal: AbortSignal) => {
		if (tauri.preflightWaits) await new Promise((resolve) => signal.addEventListener('abort', resolve))
		return tauri.preflightStop ? { stop: tauri.preflightStop } : { preference }
	}),
}))
vi.mock('~/providers/preference', () => {
	const preference = {
		modelPath: '/models/model.bin',
		noGpu: false,
		gpuDevice: 0,
		unloadTimeoutMinutes: 5,
		diarizeEnabled: false,
		maxSpeakers: null,
		stableTimestampsEnabled: false,
		modelMetadata: null,
		modelOptions: { lang: 'en' },
		autoExport: exporting.settings,
		dictionary: [{ from: 'cooper netties', to: 'Kubernetes' }],
		saveTranscripts: false,
		soundOnFinish: false,
		focusOnFinish: false,
	}
	return { usePreferenceProvider: () => preference }
})

const segment = (text: string) => ({ start: 0, stop: 100, text })

/** One file running in a fresh queue, with the backend's `transcribe` call still pending. */
async function startOne() {
	tauri.listeners.clear()
	tauri.emitted.length = 0
	tauri.transcribeCalls.length = 0
	const { result } = renderHook(() => useTranscribeQueue())
	await waitFor(() => expect(tauri.listeners.has('transcribe_restart')).toBe(true))
	act(() => result.current.enqueue([{ name: 'a.wav', path: '/media/a.wav' }]))
	await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(1))
	const jobId = result.current.activeId as string
	return { result, jobId }
}

const deliver = (event: string, payload: unknown) => act(() => tauri.listeners.get(event)?.({ payload }))

describe('transcription identity', () => {
	it('names each transcription and cancels only that one', async () => {
		const { result, jobId } = await startOne()
		expect(tauri.transcribeCalls[0].transcriptionId).toBe(jobId)

		act(() => result.current.cancelCurrent())
		expect(tauri.emitted).toEqual([['abort_transcribe', jobId]])

		await act(async () => tauri.finishTranscribe?.({ segments: [] }))
		const attemptId = '0123abcdef'
		expect(trackTranscribeStarted).toHaveBeenLastCalledWith('main', '/media/a.wav', attemptId)
		expect(trackTranscribeCancelled).toHaveBeenLastCalledWith('main', '/media/a.wav', { attemptId, elapsedSeconds: expect.any(Number) })
	})

	it('drops the streamed lines when the backend runs the job again, and only for that job', async () => {
		const { result, jobId } = await startOne()
		deliver('new_segment', segment('first try'))
		deliver('transcribe_progress', 40)
		deliver('transcribe_restart', 'another-job')
		expect(result.current.jobs[0].segments).toHaveLength(1)

		deliver('transcribe_restart', jobId)
		expect(result.current.jobs[0]).toMatchObject({ segments: [], progress: 0, stage: 'preparing', status: 'running' })

		deliver('new_segment', segment('on the cpu'))
		await act(async () => tauri.finishTranscribe?.({ segments: [segment('on the cpu')], processing_time_sec: 1 }))
		await waitFor(() => expect(result.current.jobs[0].status).toBe('done'))
		expect(result.current.jobs[0].segments.map((s) => s.text)).toEqual(['on the cpu'])
	})

	it('puts the dictionary on each line as it arrives and on the final text', async () => {
		const { result } = await startOne()
		const heard = {
			...segment(' Cooper netties runs'),
			speaker: 1,
			words: [
				{ start: 0, stop: 30, text: ' Cooper' },
				{ start: 30, stop: 60, text: ' netties' },
				{ start: 60, stop: 100, text: ' runs' },
			],
		}
		const written = {
			...segment(' Kubernetes runs'),
			speaker: 1,
			words: [
				{ start: 0, stop: 60, text: ' Kubernetes' },
				{ start: 60, stop: 100, text: ' runs' },
			],
		}
		deliver('new_segment', heard)
		expect(result.current.jobs[0].segments).toEqual([written])
		await act(async () => tauri.finishTranscribe?.({ segments: [heard] }))
		await waitFor(() => expect(result.current.jobs[0].status).toBe('done'))
		expect(result.current.jobs[0].segments).toEqual([written])
	})

	it('starting anew while a file runs keeps it running and queues the next behind it (#1477)', async () => {
		const { result, jobId } = await startOne()
		act(() => result.current.reset())
		expect(tauri.emitted).toEqual([])
		expect(result.current.jobs.map((job) => [job.id, job.status])).toEqual([[jobId, 'running']])

		act(() => result.current.enqueue([{ name: 'b.wav', path: '/media/b.wav' }]))
		expect(result.current.jobs.map((job) => job.status)).toEqual(['running', 'queued'])
		expect(tauri.transcribeCalls).toHaveLength(1)
	})
})

describe('a summary that arrives after the export (#1790)', () => {
	const exported = { status: 'exported', paths: ['/out/a.md'], formats: ['md'], folder: '/out' }

	beforeEach(() => {
		exporting.addSummary.mockClear()
		exporting.inputs.length = 0
	})
	afterEach(() => void Object.assign(exporting.settings, { enabled: false, summary: false }))

	async function finishOne(settings: { enabled: boolean; summary: boolean }) {
		Object.assign(exporting.settings, settings)
		const { result, jobId } = await startOne()
		await act(async () => tauri.finishTranscribe?.({ segments: [segment('hello')] }))
		await waitFor(() => expect(result.current.jobs[0].status).toBe('done'))
		return { result, jobId }
	}

	it('joins the exported files, even when it is there before they are written', async () => {
		const { result, jobId } = await finishOne({ enabled: true, summary: true })
		await act(async () => result.current.setJobSummary(jobId, 'They said hello.'))
		expect(exporting.addSummary).not.toHaveBeenCalled()
		await act(async () => exporting.finish?.(exported))
		await waitFor(() => expect(exporting.addSummary).toHaveBeenCalledTimes(1))
		expect(exporting.addSummary.mock.calls[0].slice(0, 2)).toEqual([expect.objectContaining({ summary: 'They said hello.' }), exported])

		// Summarized again: the same files follow.
		await act(async () => result.current.setJobSummary(jobId, 'Hello, twice.'))
		await waitFor(() => expect(exporting.addSummary).toHaveBeenCalledTimes(2))
	})

	it('stays out of the files when the option is off', async () => {
		const { result, jobId } = await finishOne({ enabled: true, summary: false })
		await act(async () => exporting.finish?.(exported))
		await act(async () => result.current.setJobSummary(jobId, 'They said hello.'))
		expect(result.current.jobs[0].summary).toBe('They said hello.')
		expect(exporting.addSummary).not.toHaveBeenCalled()
	})

	it('reaches each file of a batch while another transcript is open, in whatever order they come', async () => {
		Object.assign(exporting.settings, { enabled: true, summary: true })
		const { result, jobId: first } = await startOne()
		act(() => result.current.enqueue([{ name: 'b.wav', path: '/media/b.wav' }]))
		act(() => void result.current.hydrate({ version: 1, name: 'old', sourcePath: '/old.wav', createdAt: '', segments: [segment('old')] }, '/old.json'))
		await act(async () => tauri.finishTranscribe?.({ segments: [segment('from a')] }))
		const finishFirst = exporting.finish
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(2))
		const second = result.current.activeId as string
		await act(async () => tauri.finishTranscribe?.({ segments: [segment('from b')] }))
		await waitFor(() => expect(result.current.running).toBe(false))

		await act(async () => result.current.setJobSummary(second, 'About b.'))
		await act(async () => result.current.setJobSummary(first, 'About a.'))
		const exportedB = { ...exported, paths: ['/out/b.md'] }
		await act(async () => exporting.finish?.(exportedB))
		await act(async () => finishFirst?.(exported))
		await waitFor(() => expect(exporting.addSummary).toHaveBeenCalledTimes(2))
		expect(exporting.addSummary.mock.calls.map((call) => call.slice(0, 2))).toEqual([
			[expect.objectContaining({ path: '/media/b.wav', summary: 'About b.', segments: [segment('from b')] }), exportedB],
			[expect.objectContaining({ path: '/media/a.wav', summary: 'About a.', segments: [segment('from a')] }), exported],
		])
	})

	it('still joins the files when the transcript is closed before they are written', async () => {
		const { result, jobId } = await finishOne({ enabled: true, summary: true })
		await waitFor(() => expect(result.current.running).toBe(false))
		await act(async () => result.current.setJobSummary(jobId, 'They said hello.'))
		act(() => result.current.reset())
		expect(result.current.jobs).toEqual([])
		await act(async () => exporting.finish?.(exported))
		expect(exporting.addSummary).toHaveBeenCalledWith(expect.objectContaining({ summary: 'They said hello.' }), exported, expect.anything())
	})

	it('"Export all" writes the summary a transcript already has, whatever the option', async () => {
		const { result, jobId } = await finishOne({ enabled: false, summary: false })
		await act(async () => result.current.setJobSummary(jobId, 'They said hello.'))
		exporting.settings.enabled = true
		await act(async () => void result.current.exportFinished())
		expect(exporting.inputs).toEqual([expect.objectContaining({ path: '/media/a.wav', summary: 'They said hello.' })])
		await act(async () => exporting.finish?.(exported))
		expect(result.current.unexportedCount).toBe(0)
	})
})

describe('errors that stop the run', () => {
	const setErrorModal = vi.fn()
	const wrapper = ({ children }: { children: ReactNode }) =>
		createElement(ErrorModalContext.Provider, { value: { state: { open: false }, setState: setErrorModal } }, children)
	const files = ['a', 'b', 'c'].map((name) => ({ name: `${name}.wav`, path: `/media/${name}.wav` }))
	const paths = () => tauri.transcribeCalls.map((call) => (call.options as { path: string }).path)

	async function startThree() {
		tauri.listeners.clear()
		tauri.emitted.length = 0
		tauri.transcribeCalls.length = 0
		tauri.loadModelError = null
		setErrorModal.mockClear()
		vi.mocked(toast.error).mockClear()
		vi.mocked(reportEngineMissing).mockClear()
		const { result } = renderHook(() => useTranscribeQueue(), { wrapper })
		await waitFor(() => expect(tauri.listeners.has('transcribe_restart')).toBe(true))
		act(() => result.current.enqueue(files))
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(1))
		await act(async () => tauri.finishTranscribe?.({ segments: [segment('one')] }))
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(2))
		return result
	}

	it('stops on a full disk with the rest still pending, then continues from the failed file', async () => {
		const result = await startThree()
		await act(async () => tauri.failTranscribe?.({ code: 'disk_full', message: 'No space left on device (os error 28)' }))
		await waitFor(() => expect(result.current.running).toBe(false))

		expect(result.current.jobs.map((job) => job.status)).toEqual(['done', 'error', 'queued'])
		expect(result.current.jobs[1].error).toBe('Not enough disk space')
		expect(result.current.pause).toEqual({ reason: 'disk_full', jobId: result.current.jobs[1].id })
		// One banner for the run: no bug-report modal, no toast per file, and the third file never started.
		expect(setErrorModal).not.toHaveBeenCalled()
		expect(toast.error).not.toHaveBeenCalled()
		expect(tauri.transcribeCalls).toHaveLength(2)
		expect(result.current.batchSummary).toBeNull()

		// A file added while paused waits with the others instead of restarting the run.
		act(() => result.current.enqueue([{ name: 'd.wav', path: '/media/d.wav' }]))
		expect(tauri.transcribeCalls).toHaveLength(2)

		act(() => result.current.resume())
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(3))
		expect(result.current.pause).toBeNull()
		expect(paths()).toEqual(['/media/a.wav', '/media/b.wav', '/media/b.wav'])
		await act(async () => tauri.finishTranscribe?.({ segments: [segment('two')] }))
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(4))
		expect(paths()[3]).toBe('/media/c.wav')
		expect(result.current.jobs.map((job) => job.status)).toEqual(['done', 'done', 'running', 'queued'])
	})

	it('stops with one message when the engine is still busy, not one failure per file', async () => {
		const result = await startThree()
		await act(async () => tauri.failTranscribe?.({ code: 'busy', message: 'server is busy' }))
		await waitFor(() => expect(result.current.running).toBe(false))
		expect(result.current.jobs.map((job) => job.status)).toEqual(['done', 'error', 'queued'])
		expect(result.current.pause?.reason).toBe('busy')
		expect(setErrorModal).not.toHaveBeenCalled()
	})

	it('forgets the pause when the user cancels everything', async () => {
		const result = await startThree()
		await act(async () => tauri.failTranscribe?.({ code: 'disk_full', message: '' }))
		await waitFor(() => expect(result.current.pause).not.toBeNull())
		act(() => result.current.cancelAll())
		expect(result.current.pause).toBeNull()
		expect(result.current.jobs.map((job) => job.status)).toEqual(['done', 'error', 'cancelled'])
		// Nothing was running, so nothing is "being cancelled", and the next run starts clean.
		await waitFor(() => expect(result.current.running).toBe(false))
		expect(result.current.isAborting).toBe(false)
		act(() => result.current.enqueue([{ name: 'd.wav', path: '/media/d.wav' }]))
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(3))
		await act(async () => tauri.finishTranscribe?.({ segments: [segment('four')] }))
		await waitFor(() => expect(result.current.jobs[result.current.jobs.length - 1]?.status).toBe('done'))
		expect(result.current.isAborting).toBe(false)
	})

	it('keeps the waiting files when a project or a finished recording opens while paused', async () => {
		const result = await startThree()
		await act(async () => tauri.failTranscribe?.({ code: 'disk_full', message: '' }))
		await waitFor(() => expect(result.current.pause).not.toBeNull())
		const record = { version: 1, name: 'Record-standup', sourcePath: '/projects/r/audio.wav', createdAt: '', segments: [] }
		let opened: string | null = null
		act(() => {
			opened = result.current.hydrate(record, '/projects/r/transcript.vibe.json', '/projects/r/audio.wav', 'record')
		})
		expect(opened).not.toBeNull()
		expect(result.current.jobs.map((job) => job.status)).toEqual(['done', 'error', 'queued', 'done'])
		act(() => {
			result.current.hydrate({ ...record, name: 'Older' }, '/projects/o/transcript.vibe.json')
		})
		expect(result.current.jobs.map((job) => job.status)).toEqual(['done', 'error', 'queued', 'done', 'done'])
		// Continue still has its files.
		act(() => result.current.resume())
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(3))
	})

	it('says out of memory plainly and carries on, without the bug-report modal', async () => {
		const result = await startThree()
		await act(async () => tauri.failTranscribe?.({ code: 'out_of_memory', message: 'failed to allocate 3 GiB' }))
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(3))
		expect(result.current.jobs[1]).toMatchObject({
			status: 'error',
			error: 'Not enough memory for this file. Close other apps, or split the file into shorter parts.',
		})
		expect(toast.error).toHaveBeenCalledTimes(1)
		expect(setErrorModal).not.toHaveBeenCalled()
		expect(result.current.pause).toBeNull()
	})

	const ranOutOfMemory = {
		code: 'internal_error',
		message:
			'vibe-server process died during transcription (exited with code -1073740791)\n\nvibe-server stderr: memory allocation of 536870912 bytes failed',
	}

	it('starts the engine again for the next file when system memory killed it, still on the GPU', async () => {
		const result = await startThree()
		tauri.loadModelCalls.length = 0
		await act(async () => tauri.failTranscribe?.(ranOutOfMemory))
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(3))
		expect(result.current.jobs.map((job) => job.status)).toEqual(['done', 'error', 'running'])
		expect(tauri.loadModelCalls).toMatchObject([{ noGpu: false }])
		expect(rememberGpuOutOfMemory).not.toHaveBeenCalled()
		expect(setErrorModal).not.toHaveBeenCalled()
	})

	it('stops the run when the engine cannot be started again', async () => {
		const result = await startThree()
		tauri.loadModelError = { code: 'internal_error', message: 'no' }
		await act(async () => tauri.failTranscribe?.(ranOutOfMemory))
		await waitFor(() => expect(result.current.running).toBe(false))
		tauri.loadModelError = null
		expect(tauri.transcribeCalls).toHaveLength(2)
		expect(result.current.jobs.map((job) => job.status)).toEqual(['done', 'error', 'error'])
	})

	it('moves to the CPU, and remembers it, when the GPU ran out of memory', async () => {
		await startThree()
		tauri.loadModelCalls.length = 0
		await act(async () => tauri.failTranscribe?.({ code: 'gpu_out_of_memory', message: 'out of GPU memory' }))
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(3))
		expect(tauri.transcribeCalls[2].options).toEqual(tauri.transcribeCalls[1].options)
		expect(tauri.loadModelCalls).toMatchObject([{ noGpu: true }])
		expect(rememberGpuOutOfMemory).toHaveBeenCalledWith('/models/model.bin')
	})

	it('shows the missing-engine dialog instead of the bug-report modal', async () => {
		const result = await startThree()
		await act(async () => tauri.failTranscribe?.({ code: 'server_binary_missing', message: 'vibe-server was not found' }))
		await waitFor(() => expect(result.current.running).toBe(false))
		expect(reportEngineMissing).toHaveBeenCalledTimes(1)
		expect(setErrorModal).not.toHaveBeenCalled()
		expect(result.current.jobs.map((job) => job.status)).toEqual(['done', 'error', 'error'])
	})

	it('starts nothing when the preflight says the run cannot work', async () => {
		tauri.transcribeCalls.length = 0
		setErrorModal.mockClear()
		vi.mocked(toast.error).mockClear()
		vi.mocked(trackTranscribeStarted).mockClear()
		vi.mocked(trackTranscribeFailed).mockClear()
		tauri.preflightStop = 'This model cannot do that'
		const { result } = renderHook(() => useTranscribeQueue(), { wrapper })
		act(() => result.current.enqueue(files))
		await waitFor(() => expect(result.current.jobs.every((job) => job.error === 'This model cannot do that')).toBe(true))
		tauri.preflightStop = null
		expect(toast.error).toHaveBeenCalledTimes(1)
		expect(tauri.transcribeCalls).toHaveLength(0)
		expect(setErrorModal).not.toHaveBeenCalled()
		// No attempt began, so none is reported: neither a start nor an outcome.
		expect(trackTranscribeStarted).not.toHaveBeenCalled()
		expect(trackTranscribeFailed).not.toHaveBeenCalled()
	})

	it('cancels while the preflight is still working, without an error', async () => {
		tauri.transcribeCalls.length = 0
		vi.mocked(toast.error).mockClear()
		Object.assign(tauri, { preflightWaits: true, preflightStop: 'The download failed' })
		const { result } = renderHook(() => useTranscribeQueue(), { wrapper })
		act(() => result.current.enqueue(files))
		await act(async () => undefined)
		act(() => result.current.cancelAll())
		await waitFor(() => expect(result.current.running).toBe(false))
		Object.assign(tauri, { preflightWaits: false, preflightStop: null })
		expect(result.current.isAborting).toBe(false)
		expect(result.current.jobs.map((job) => job.status)).toEqual(['cancelled', 'cancelled', 'cancelled'])
		expect(toast.error).not.toHaveBeenCalled()
		expect(tauri.transcribeCalls).toHaveLength(0)
	})

	it('runs a file added after the cancel, while the preflight is still winding down', async () => {
		tauri.transcribeCalls.length = 0
		let finish: (checked: { stop: string }) => void = () => undefined
		vi.mocked(preflight).mockImplementationOnce(() => new Promise((resolve) => (finish = resolve)))
		const { result } = renderHook(() => useTranscribeQueue(), { wrapper })
		vi.mocked(preflight).mockClear()
		act(() => result.current.enqueue([files[0]]))
		await waitFor(() => expect(preflight).toHaveBeenCalledTimes(1))
		act(() => result.current.cancelAll())
		act(() => result.current.enqueue([files[1]]))
		await act(async () => finish({ stop: 'cancelled' }))
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(1))
		expect(result.current.jobs.map((job) => job.status)).toEqual(['cancelled', 'running'])
	})

	it('still reports an unexpected failure', async () => {
		const result = await startThree()
		await act(async () => tauri.failTranscribe?.({ code: 'internal_error', message: 'boom' }))
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(3))
		expect(setErrorModal).toHaveBeenCalledWith({ log: 'boom', open: true })
		expect(result.current.jobs[1].status).toBe('error')
	})

	it('treats a missing engine at model load the same way', async () => {
		tauri.listeners.clear()
		tauri.transcribeCalls.length = 0
		setErrorModal.mockClear()
		vi.mocked(reportEngineMissing).mockClear()
		tauri.loadModelError = { code: 'server_binary_missing', message: 'vibe-server was not found' }
		const { result } = renderHook(() => useTranscribeQueue(), { wrapper })
		await waitFor(() => expect(tauri.listeners.has('transcribe_restart')).toBe(true))
		act(() => result.current.enqueue(files))
		await waitFor(() => expect(result.current.jobs.every((job) => job.status === 'error')).toBe(true))
		expect(reportEngineMissing).toHaveBeenCalledTimes(1)
		expect(setErrorModal).not.toHaveBeenCalled()
		expect(tauri.transcribeCalls).toHaveLength(0)
		tauri.loadModelError = null
	})
})

describe('files that are gone', () => {
	const files = ['a', 'b', 'c', 'd'].map((name) => ({ name: `${name}.wav`, path: `/media/${name}.wav` }))
	const paths = () => tauri.transcribeCalls.map((call) => (call.options as { path: string }).path)

	async function start(missing: string[]) {
		tauri.listeners.clear()
		tauri.transcribeCalls.length = 0
		tauri.loadModelCalls.length = 0
		tauri.missing = missing
		vi.mocked(toast.error).mockClear()
		vi.mocked(trackTranscribeFailed).mockClear()
		const { result } = renderHook(() => useTranscribeQueue())
		await waitFor(() => expect(tauri.listeners.has('transcribe_restart')).toBe(true))
		act(() => result.current.enqueue(files))
		return result
	}

	it('skips them before the run with one message, and transcribes the rest', async () => {
		const result = await start(['/media/a.wav', '/media/c.wav'])
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(1))
		expect(result.current.jobs.map((job) => job.status)).toEqual(['error', 'running', 'error', 'queued'])
		expect(result.current.jobs[0].error).toBe('File not found. It was moved or deleted, or its drive is not connected.')
		expect(result.current.batch?.total).toBe(2)
		expect(toast.error).toHaveBeenCalledTimes(1)
		expect(toast.error).toHaveBeenLastCalledWith('Skipped files that were not found: 2', expect.anything())

		// One more goes while the queue works: the same message counts it.
		tauri.missing = ['/media/d.wav']
		await act(async () => tauri.finishTranscribe?.({ segments: [segment('b')] }))
		await waitFor(() => expect(result.current.running).toBe(false))
		expect(result.current.jobs.map((job) => job.status)).toEqual(['error', 'done', 'error', 'error'])
		expect(paths()).toEqual(['/media/b.wav'])
		expect(toast.error).toHaveBeenLastCalledWith('Skipped files that were not found: 3', expect.objectContaining({ id: 'files-missing' }))
		expect(trackTranscribeFailed).not.toHaveBeenCalled()
	})

	it('does not load the model when nothing is left to transcribe', async () => {
		const result = await start(files.map((file) => file.path))
		await waitFor(() => expect(result.current.running).toBe(false))
		expect(result.current.jobs.every((job) => job.status === 'error')).toBe(true)
		expect(tauri.loadModelCalls).toHaveLength(0)
		expect(toast.error).toHaveBeenCalledTimes(1)
		tauri.missing = []
	})

	it('follows a queued recording whose project is being renamed when its turn comes', async () => {
		const result = await start([])
		await waitFor(() => expect(tauri.transcribeCalls).toHaveLength(1))
		const old = '/projects/Record-a'
		const record = { version: 1, name: 'Record-a', sourcePath: `${old}/audio.wav`, createdAt: '', segments: [] }
		let id: string | null = null
		act(() => {
			id = result.current.hydrate(record, `${old}/transcript.vibe.json`, `${old}/audio.wav`, 'record')
		})
		act(() => result.current.transcribeJob(id as unknown as string))

		let finishRename = (_entry: TranscriptEntry) => {}
		vi.mocked(renameTranscript).mockReturnValueOnce(new Promise((resolve) => (finishRename = resolve)))
		let renamed: Promise<boolean> | undefined
		act(() => void (renamed = result.current.renameJob(id as unknown as string, 'Standup')))
		// The folder has moved, the job does not know yet, and its turn comes.
		tauri.missing = [`${old}/audio.wav`, ...files.slice(1).map((file) => file.path)]
		await act(async () => tauri.finishTranscribe?.({ segments: [segment('a')] }))
		await act(async () => {
			finishRename({ path: '/projects/Standup/transcript.vibe.json', mediaPath: '/projects/Standup/audio.wav', name: 'Standup', createdAt: new Date(0) })
			await renamed
		})
		await waitFor(() => expect(paths()).toEqual(['/media/a.wav', '/projects/Standup/audio.wav']))
		tauri.missing = []
	})
})
