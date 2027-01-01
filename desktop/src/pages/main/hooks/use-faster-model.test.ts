// @vitest-environment jsdom

import { act, renderHook } from '@testing-library/react'
import { useState } from 'react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { readConfig, writeConfig } from '~/lib/config-store'
import type { Preference } from '~/providers/preference'
import type { Job, JobStatus, TranscribeQueue } from './queue-types'
import { useFasterModel } from './use-faster-model'
import { useTimeLeft } from './use-time-left'

const TURBO = '/models/ggml-large-v3-turbo.bin'
const PARAKEET = '/models/parakeet-tdt-0.6b-v3.gguf'
const AUDIO_SECONDS = 600

const fake = vi.hoisted(() => ({
	modelPath: '',
	lang: 'en',
	files: [] as string[],
	seconds: null as number | null,
	install: vi.fn(),
	track: vi.fn(),
	toast: vi.fn(),
}))
vi.mock('sonner', () => ({ toast: { success: fake.toast, error: fake.toast } }))
vi.mock('~/lib/analytics', () => ({ trackFasterModel: fake.track }))
vi.mock('~/lib/logs', () => ({ getVersionNumber: async () => '9.0.0' }))
vi.mock('~/lib/media', () => ({ getMediaDurationSeconds: vi.fn(async () => fake.seconds) }))
vi.mock('~/lib/model-install', () => ({ installCatalogModel: fake.install, cancelInstall: vi.fn(), useInstallState: () => ({ active: null }) }))
vi.mock('~/lib/model', async (original) => ({
	...(await original<typeof import('~/lib/model')>()),
	listInstalledModels: async () => fake.files.map((path) => ({ path, name: path.split('/').pop(), valid: true, reason: null })),
}))
vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (command: string) =>
		command === 'get_model_metadata' ? { format: 'gguf', capabilities: { languages: ['en', 'de'], language_detection: true } } : null,
	),
}))
vi.mock('~/providers/preference', () => ({
	usePreferenceProvider: () => {
		const [modelPath, setModelPath] = useState(fake.modelPath)
		const set = (path: string) => setModelPath((fake.modelPath = path))
		return { ...settings(), modelPath, setModelPath: set, setModelMetadata: () => undefined, setModelDisplayNames: () => undefined }
	},
}))

const settings = () =>
	({ modelOptions: { lang: fake.lang }, diarizeEnabled: false, stableTimestampsEnabled: false, modelPath: fake.modelPath }) as unknown as Preference

function job(id: string, status: JobStatus = 'running', modelPath = TURBO): Job {
	const { modelOptions, diarizeEnabled, stableTimestampsEnabled } = settings()
	return {
		id,
		name: id,
		path: `/media/${id}.mp3`,
		status,
		progress: 50,
		segments: [],
		options: { modelPath, modelOptions, diarizeEnabled, stableTimestampsEnabled },
	}
}

/** A queue and how many times the length of the recording its running file takes; null while it is not measured. */
async function start(times: number | null, ...first: Job[]) {
	const calls = { cancelCurrent: vi.fn(), retryJob: vi.fn() }
	const props = (jobs: Job[], factor: number | null, changes: Partial<TranscribeQueue> = {}) => ({
		queue: {
			jobs,
			running: jobs.some((each) => each.status === 'running'),
			isAborting: false,
			batch: null,
			...calls,
			...changes,
		} as unknown as TranscribeQueue,
		whole: factor === null ? null : factor * AUDIO_SECONDS * 1000,
	})
	let current = first.length ? first : [job('a')]
	const view = renderHook(({ queue, whole }) => useFasterModel(queue, whole), { initialProps: props(current, null) })
	const show = async (factor: number | null, jobs = current, changes?: Partial<TranscribeQueue>) => {
		current = jobs
		await act(async () => view.rerender(props(jobs, factor, changes)))
		await act(async () => undefined)
	}
	await show(times)
	return { ...calls, show, hint: () => view.result.current, unmount: view.unmount }
}

beforeEach(() => {
	vi.clearAllMocks()
	Object.assign(fake, { modelPath: TURBO, lang: 'en', files: [TURBO], seconds: AUDIO_SECONDS })
	writeConfig(CONFIG_KEYS.fasterModelOffered, [])
})

describe('useFasterModel', () => {
	it('says nothing on a computer that keeps up, before the pace is known, or without a length', async () => {
		const run = await start(null)
		expect(run.hint()).toBeNull()
		await run.show(0.3)
		await run.show(1.99)
		expect(run.hint()).toBeNull()
		fake.seconds = null
		expect((await start(5)).hint()).toBeNull()
	})

	it('offers a download on a slow one, once per model', async () => {
		const run = await start(2)
		expect(run.hint()).toMatchObject({ model: { id: 'parakeet-tdt-0.6b-v3' }, installed: false, ready: false, startOver: null })
		act(() => run.hint()?.markShown())
		act(() => run.hint()?.markShown())
		expect(fake.track.mock.calls).toEqual([['SHOWN', 'download']])
		expect(readConfig(CONFIG_KEYS.fasterModelOffered, [])).toEqual(['whisper-large-v3-turbo'])
		// It stays for the run it came up in, and for no other.
		await run.show(3)
		expect(run.hint()).not.toBeNull()
		await run.show(null, [job('a', 'done')])
		expect(run.hint()).toBeNull()
		await run.show(3, [job('b')])
		expect(run.hint()).toBeNull()
		expect(fake.install).not.toHaveBeenCalled()
	})

	it('comes again when it was never in front of the user', async () => {
		const run = await start(3)
		await run.show(null, [job('a', 'done')])
		await run.show(3, [job('b')])
		expect(run.hint()).not.toBeNull()
	})

	it('is gone for good once dismissed', async () => {
		const run = await start(3)
		act(() => run.hint()?.dismiss())
		expect(run.hint()).toBeNull()
		expect(fake.track.mock.calls).toEqual([['DISMISSED', 'download']])
		await run.show(4)
		expect(run.hint()).toBeNull()
		run.unmount()
		expect((await start(4)).hint()).toBeNull()
	})

	it('is silent with automatic language detection and without results for the language', async () => {
		for (const lang of ['auto', 'tr']) {
			fake.lang = lang
			expect((await start(5)).hint()).toBeNull()
		}
	})

	it('is taken back when the run speeds up, and does not flicker around the limit', async () => {
		const run = await start(2.1)
		await run.show(1.8)
		await run.show(null)
		expect(run.hint()).not.toBeNull()
		await run.show(1.4)
		expect(run.hint()).toBeNull()
	})

	it('stays through a batch until a file has another model', async () => {
		const run = await start(3, job('a'), job('b', 'queued'), job('c', 'queued', '/models/other.bin'))
		await run.show(null, [job('a', 'done'), job('b', 'queued')], { running: true })
		await run.show(null, [job('a', 'done'), job('b')])
		expect(run.hint()).not.toBeNull()
		await run.show(null, [job('b', 'done'), job('c', 'running', '/models/other.bin')])
		expect(run.hint()).toBeNull()
	})

	it('switches to a model that is there already, on a click, and leaves the run alone', async () => {
		fake.files = [TURBO, PARAKEET]
		const run = await start(3)
		expect(run.hint()).toMatchObject({ installed: true })
		expect(fake.modelPath).toBe(TURBO)
		await act(async () => run.hint()?.accept())
		expect(fake.modelPath).toBe(PARAKEET)
		expect(fake.install).not.toHaveBeenCalled()
		expect(fake.track.mock.calls).toEqual([['ACCEPTED', 'switch']])
		expect(run.hint()).toMatchObject({ ready: true })
		expect(run.cancelCurrent).not.toHaveBeenCalled()
	})

	it('downloads on a click and then selects it, unless the download failed', async () => {
		const run = await start(3)
		fake.install.mockResolvedValueOnce({ status: 'offline' })
		await act(async () => run.hint()?.accept())
		expect(fake.modelPath).toBe(TURBO)
		expect(run.hint()).toMatchObject({ ready: false })
		fake.install.mockResolvedValueOnce({ status: 'installed', path: PARAKEET })
		await act(async () => run.hint()?.accept())
		expect(fake.modelPath).toBe(PARAKEET)
		expect(run.hint()).toMatchObject({ ready: true })
	})

	it('selects a download that outlives the run, and says so', async () => {
		const run = await start(3)
		let finish = (_result: unknown) => {}
		fake.install.mockReturnValueOnce(new Promise((resolve) => (finish = resolve)))
		await act(async () => void run.hint()?.accept())
		await run.show(null, [job('a', 'done')])
		await act(async () => finish({ status: 'installed', path: PARAKEET }))
		expect(fake.modelPath).toBe(PARAKEET)
		expect(fake.toast).toHaveBeenCalledOnce()
		expect(run.hint()).toBeNull()
	})

	it('starts over only on a click, once the run has stopped, and never on a double click', async () => {
		fake.files = [TURBO, PARAKEET]
		const clock = vi.spyOn(performance, 'now').mockReturnValue(10_000)
		const run = await start(3)
		await act(async () => run.hint()?.accept())
		act(() => run.hint()?.startOver?.())
		expect(run.cancelCurrent).not.toHaveBeenCalled()
		clock.mockReturnValue(11_000)
		act(() => run.hint()?.startOver?.())
		expect(run.cancelCurrent).toHaveBeenCalledOnce()
		await run.show(3, [job('a')], { isAborting: true })
		expect(run.retryJob).not.toHaveBeenCalled()
		await run.show(null, [job('a', 'cancelled')])
		expect(run.retryJob.mock.calls).toEqual([['a']])
		clock.mockRestore()
	})

	it('does not offer to start over in a batch, or when other settings changed since', async () => {
		fake.files = [TURBO, PARAKEET]
		const run = await start(3)
		await act(async () => run.hint()?.accept())
		expect(run.hint()?.startOver).not.toBeNull()
		await run.show(3, [job('a'), job('b', 'queued')], { batch: { total: 2, done: 0, startedAt: 0, secondsPerFile: null } })
		expect(run.hint()).toMatchObject({ ready: true, startOver: null })
		const before = [job('a')]
		fake.lang = 'de'
		await run.show(3, before)
		expect(run.hint()).toMatchObject({ ready: true, startOver: null })
	})
})

it('needs about a minute of steady work before it speaks', async () => {
	vi.useFakeTimers()
	const queueOf = (progress: number) => ({ jobs: [{ ...job('a'), progress }], running: true, isAborting: false, batch: null }) as unknown as TranscribeQueue
	const view = renderHook(({ queue }) => useFasterModel(queue, useTimeLeft(queue.jobs, null).wholeMs), { initialProps: { queue: queueOf(0) } })
	let since = 0
	for (let progress = 1; !view.result.current && progress < 30; progress += 1) {
		// Ten minutes of audio at 15 seconds a percent: two and a half times its length.
		await act(async () => vi.advanceTimersByTimeAsync(15_000))
		await act(async () => view.rerender({ queue: queueOf(progress) }))
		since += 15
	}
	expect(view.result.current).not.toBeNull()
	expect(since).toBeGreaterThanOrEqual(60)
	expect(since).toBeLessThanOrEqual(120)
	vi.useRealTimers()
})
