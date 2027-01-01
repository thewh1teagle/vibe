import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { Preference } from '~/providers/preference'
import type { ModelCapabilities } from './model'
import { preflight } from './run-preflight'

const backend = vi.hoisted(() => ({
	emitted: [] as unknown[][],
	downloadHangs: false,
	vadOnDisk: true,
	downloadFails: false,
	metadata: null as unknown,
	downloads: [] as Record<string, unknown>[],
}))

vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async (...event: unknown[]) => void backend.emitted.push(event)) }))
vi.mock('@tauri-apps/plugin-fs', () => ({ exists: vi.fn(async () => backend.vadOnDisk) }))
vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (command: string, args: Record<string, unknown>) => {
		if (command === 'get_models_folder') return '/models'
		if (command === 'get_model_metadata') return backend.metadata
		if (command === 'check_model_files') return (args.paths as string[]).map((path) => ({ path, valid: true, size: 1, reason: null }))
		if (command === 'download_model') {
			backend.downloads.push(args)
			if (backend.downloadHangs) return new Promise(() => undefined)
			if (backend.downloadFails) throw new Error('offline')
			return { status: 'completed', path: args.path }
		}
		return null
	}),
}))

const model = (changes: Partial<ModelCapabilities>) => ({
	format: 'gguf',
	capabilities: {
		engine: 'nemotron',
		requires_vad: false,
		languages: ['en-US', 'zh-CN'],
		language_detection: true,
		streaming: true,
		translation: false,
		timestamps: true,
		text_prompts: false,
		...changes,
	},
})

async function check(changes: Record<string, unknown>, signal?: AbortSignal) {
	const notices: string[] = []
	const preference = { modelPath: '/models/m.gguf', modelMetadata: model({}), modelOptions: { lang: 'auto' }, stableTimestampsEnabled: false, ...changes }
	return { result: await preflight(preference as unknown as Preference, (message) => notices.push(message), signal), notices }
}

beforeEach(() => {
	Object.assign(backend, { vadOnDisk: true, downloadFails: false, downloadHangs: false, metadata: null, downloads: [], emitted: [] })
})

describe('preflight', () => {
	it('says so when the language falls back to automatic detection', async () => {
		const { result, notices } = await check({ modelOptions: { lang: 'he' } })
		expect(result).toHaveProperty('preference')
		expect(notices).toEqual(['The selected model does not support this language: Hebrew. Detecting the language automatically instead.'])
	})

	it('stops when the model lacks the language and cannot detect one', async () => {
		const { result } = await check({ modelOptions: { lang: 'zh' }, modelMetadata: model({ languages: ['he'], language_detection: false }) })
		expect(result).toEqual({ stop: 'The selected model does not support this language: Chinese. Choose another language or model.' })
	})

	it('is silent when the model knows the language under a regional code', async () => {
		expect((await check({ modelOptions: { lang: 'zh' } })).notices).toEqual([])
	})

	it('downloads a missing VAD file, and leaves one that is there alone', async () => {
		const needsVad = { modelMetadata: model({ requires_vad: true }) }
		await check(needsVad)
		expect(backend.downloads).toHaveLength(0)

		backend.vadOnDisk = false
		const { result, notices } = await check(needsVad)
		expect(result).toHaveProperty('preference')
		expect(notices).toEqual(['Downloading VAD model...'])
		expect(backend.downloads[0]).toMatchObject({ path: '/models/ggml-silero-v6.2.0.bin', integrity: { size: 885098 } })
	})

	it('stops without the VAD file only when the model needs it', async () => {
		Object.assign(backend, { vadOnDisk: false, downloadFails: true })
		expect((await check({ modelMetadata: model({ requires_vad: true }) })).result).toHaveProperty('stop')

		const { result, notices } = await check({ stableTimestampsEnabled: true })
		expect(result).toMatchObject({ preference: { stableTimestampsEnabled: false } })
		expect(notices[1]).toContain('without stable timestamps')
	})

	it('ends at once when the run is cancelled during the download, and not a later one', async () => {
		Object.assign(backend, { vadOnDisk: false, downloadHangs: true })
		const abort = new AbortController()
		const pending = check({ stableTimestampsEnabled: true }, abort.signal)
		await vi.waitFor(() => expect(backend.downloads).toHaveLength(1))
		abort.abort()
		expect((await pending).notices).toEqual(['Downloading VAD model...'])
		expect(backend.emitted).toEqual([['abort_download', 'ggml-silero-v6.2.0.bin']])

		// A model that cannot work without the file gets the reason, so dictation can say it.
		const needed = new AbortController()
		const stopped = check({ modelMetadata: model({ requires_vad: true }) }, needed.signal)
		await vi.waitFor(() => expect(backend.downloads).toHaveLength(2))
		needed.abort()
		expect((await stopped).result).toHaveProperty('stop')
		backend.emitted.length = 0

		// Once the file is here, cancelling the transcription leaves other downloads alone.
		backend.downloadHangs = false
		const later = new AbortController()
		await check({ stableTimestampsEnabled: true }, later.signal)
		later.abort()
		expect(backend.emitted).toHaveLength(0)
	})

	it('reads the metadata when a run starts before it is known', async () => {
		Object.assign(backend, { vadOnDisk: false, metadata: model({ requires_vad: true }) })
		const { result } = await check({ modelMetadata: null })
		expect(result).toMatchObject({ preference: { modelMetadata: backend.metadata } })
		expect(backend.downloads).toHaveLength(1)
	})
})
