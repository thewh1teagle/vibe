// Mock handlers for the transcription / model commands (Server backend).
// Simulates model loading, streaming transcription and downloads with real timers
// so the UI exercises the same progress/abort code paths as the desktop runtime.
import { emitMockEvent, onMockEvent } from '../event-bus'
import { ytDlpAssetNames } from '~/lib/config'
import {
	APP_LOCAL_DATA,
	DEFAULT_MODEL_FILE,
	DOWNLOAD_TICKS,
	DOWNLOAD_TICK_MS,
	MODELS_FOLDER,
	TRANSCRIBE_SEGMENT_INTERVAL_MS,
	TRANSCRIBE_STAGE_MS,
	mockArch,
	mockPlatform,
	sampleSegments,
	virtualFs,
} from '../state'
import type { CommandHandlerMap } from '../types'

interface Segment {
	start: number
	stop: number
	text: string
	speaker?: number
}

interface ServerError {
	code: string
	message: string
}

function serverError(code: string, message: string): ServerError {
	return { code, message }
}

function sleep(ms: number) {
	return new Promise<void>((resolve) => setTimeout(resolve, ms))
}

const MOCK_LANGUAGES = [
	'en',
	'zh',
	'de',
	'es',
	'ru',
	'ko',
	'fr',
	'ja',
	'pt',
	'tr',
	'pl',
	'ca',
	'nl',
	'ar',
	'sv',
	'it',
	'id',
	'hi',
	'fi',
	'vi',
	'he',
	'uk',
	'el',
	'ms',
	'cs',
	'ro',
	'da',
	'hu',
	'ta',
	'no',
	'th',
	'ur',
	'hr',
	'bg',
	'lt',
	'la',
	'mi',
	'ml',
	'cy',
	'sk',
	'te',
	'fa',
	'lv',
	'bn',
	'sr',
	'az',
	'sl',
	'kn',
	'et',
	'mk',
]

// Module level state, reset only by the mock itself.
let apiBaseUrl: string | null = null
let loadedModel: string | null = null
/** Ticks already on disk per target path: an interrupted download resumes from here. */
const partialDownloads = new Map<string, number>()
/** Failures injected through a knob happen once, so "Continue" and "Retry" can then succeed. */
const injected = new Set<string>()

function knob(name: string) {
	try {
		return localStorage.getItem(name) ?? ''
	} catch {
		return ''
	}
}

/** True the first time a knob holds this value; the next attempt goes through. */
function injectOnce(name: string, value: string) {
	const key = `${name}=${value}`
	if (knob(name) !== value || injected.has(key)) return false
	injected.add(key)
	return true
}

function fileExists(path: unknown): boolean {
	return typeof path === 'string' && virtualFs.has(path)
}

/**
 * Emits `download_progress` tuples in absolute bytes, starting at `fromTick` (a resumed download).
 * Resolves false when aborted mid-flight; `onTick` may throw to cut the connection.
 */
async function runDownloadTicks(abortEvent: string, fromTick = 0, onTick?: (tick: number) => void, filename?: string): Promise<boolean> {
	const total = 100_000_000
	let aborted = false
	const unsub = onMockEvent(abortEvent, (only) => {
		// Like the backend: a named file stops only its own download.
		if (typeof only !== 'string' || only === filename) aborted = true
	})
	try {
		for (let tick = fromTick + 1; tick <= DOWNLOAD_TICKS; tick += 1) {
			await sleep(DOWNLOAD_TICK_MS)
			if (aborted) return false
			const current = Math.round((total * tick) / DOWNLOAD_TICKS)
			emitMockEvent('download_progress', [current, total])
			onTick?.(tick)
		}
		return !aborted
	} finally {
		unsub()
	}
}

function runTranscribe(
	options: Record<string, unknown>,
	transcriptionId: unknown,
): Promise<{ processing_time: { secs: number; nanos: number }; segments: Segment[]; word_segments: undefined }> {
	return new Promise((resolve, reject) => {
		if (!fileExists(options.path)) {
			reject(serverError('invalid_request', `File not found: ${String(options.path ?? '')}`))
			return
		}
		// `localStorage['mock-transcribe-error'] = 'disk_full' | 'busy' | 'out_of_memory' |
		// 'server_binary_missing' | 'cannot_resume'` fails the next transcription once with that code.
		for (const [code, message] of Object.entries(INJECTABLE_ERRORS)) {
			if (!injectOnce('mock-transcribe-error', code)) continue
			setTimeout(() => reject(serverError(code, message)), 400)
			return
		}
		// `gpu_error` is the one the backend handles by itself: it runs the job again on the CPU and
		// reports whether that worked, so the model starts on the CPU next time.
		if (injectOnce('mock-transcribe-error', 'gpu_error')) {
			setTimeout(() => {
				emitMockEvent('transcribe_restart', transcriptionId)
				emitMockEvent('gpu_fallback_result', { model: loadedModel, succeeded: true })
			}, 600)
		}

		const diarize = typeof options.diarize_model === 'string' && options.diarize_model.length > 0
		// The real engines time every word; share each line's time out evenly so the mock carries them too.
		const segments: Segment[] = sampleSegments.map((segment, index) => {
			const texts = segment.text.split(' ')
			const step = (segment.stop - segment.start) / texts.length
			const words = texts.map((text, at) => ({
				start: Math.round(segment.start + step * at),
				stop: Math.round(segment.start + step * (at + 1)),
				text: at === 0 ? text : ` ${text}`,
			}))
			return { start: segment.start, stop: segment.stop, text: segment.text, words, ...(diarize ? { speaker: index % 2 } : {}) }
		})

		const startedAt = Date.now()
		let timer: ReturnType<typeof setInterval> | null = null
		let unsub: (() => void) | null = null
		// Like the engine: a checkpoint continues after the lines before it, and only the rest comes back.
		const first = options.resume_from === undefined ? 0 : Number(options.resume_from)
		let index = first
		let settled = false

		function finish(written: Segment[]) {
			resolve({
				processing_time: { secs: Math.max(1, Math.round((Date.now() - startedAt) / 1000)), nanos: 0 },
				segments: written,
				word_segments: undefined,
			})
		}

		function cleanup() {
			if (timer !== null) {
				clearInterval(timer)
				timer = null
			}
			if (unsub) {
				unsub()
				unsub = null
			}
		}

		// Like the backend: only an abort naming this transcription stops it, and it resolves with the lines so far.
		function onAbort(payload?: unknown) {
			if (settled || typeof transcriptionId !== 'string' || payload !== transcriptionId) return
			settled = true
			cleanup()
			finish(segments.slice(first, index))
		}

		// `localStorage['mock-transcribe-minutes'] = '10'` is a long file: one percent at a time over that
		// many minutes, so the time left shows after the first one.
		const longMinutes = Number(knob('mock-transcribe-minutes'))
		const steps = longMinutes > 0 ? 100 : segments.length
		let step = Math.round((first / segments.length) * steps)

		function tick() {
			if (settled) return
			step += 1
			emitMockEvent('transcribe_progress', Math.round((step / steps) * 100))
			while (index < Math.ceil((step / steps) * segments.length)) {
				const segment = segments[index]
				index += 1
				emitMockEvent('new_segment', segment)
				if (options.checkpoints) emitMockEvent('transcribe_checkpoint', { state: String(index), time: segment.stop / 100, segments: index - first })
			}
			if (step >= steps) {
				settled = true
				cleanup()
				finish(segments.slice(first))
			}
		}

		unsub = onMockEvent('abort_transcribe', onAbort)
		// The real server reports these before the first word; walk them so the waiting state shows.
		const stages = ['preparing', 'speakers', 'transcribing']
		stages.forEach((stage, at) => setTimeout(() => !settled && emitMockEvent('transcribe_stage', stage), at * TRANSCRIBE_STAGE_MS))
		setTimeout(() => {
			if (settled) return
			emitMockEvent('transcribe_progress', Math.round((first / segments.length) * 100))
			timer = setInterval(tick, longMinutes > 0 ? (longMinutes * 60_000) / steps : TRANSCRIBE_SEGMENT_INTERVAL_MS)
		}, stages.length * TRANSCRIBE_STAGE_MS)
	})
}

const INJECTABLE_ERRORS: Record<string, string> = {
	disk_full: 'failed to write the converted audio: No space left on device (os error 28)',
	busy: 'another transcription is still running',
	out_of_memory: 'failed to allocate 3.1 GiB for the model',
	server_binary_missing: 'vibe-server was not found next to the app',
	cannot_resume: 'the audio is not the same',
}

export const serverHandlers: CommandHandlerMap = {
	get_models_folder: () => MODELS_FOLDER,

	// ({ modelPath }) - every mock model reports the same whisper capabilities.
	get_model_metadata: () => ({
		format: 'gguf',
		capabilities: {
			engine: 'whisper',
			requires_vad: false,
			languages: MOCK_LANGUAGES,
			language_detection: true,
			streaming: true,
			translation: true,
			timestamps: true,
			text_prompts: true,
		},
	}),

	load_model: async (args) => {
		await sleep(300)
		loadedModel = typeof args.modelPath === 'string' ? args.modelPath : null
		return 'ok'
	},

	transcribe: (args) => {
		const options = (args.options ?? {}) as Record<string, unknown>
		return runTranscribe(options, args.transcriptionId)
	},

	// `localStorage['mock-model-download'] = 'corrupt'` makes the next downloads fail verification
	// the way the backend words it, to try the retry path. `= 'interrupted'` cuts the connection
	// at 62% once: the partial file is kept, and the retry carries on from there. `= 'disk_full'`
	// finds no room for the file once.
	download_model: async (args) => {
		const path = String(args.path ?? `${MODELS_FOLDER}/${DEFAULT_MODEL_FILE}`)
		if (injectOnce('mock-model-download', 'disk_full')) {
			await sleep(400)
			throw { ...serverError('disk_full', 'Not enough disk space'), needed: 1_624_555_275, available: 212_000_000, folder: MODELS_FOLDER }
		}
		const cutAt = injectOnce('mock-model-download', 'interrupted') ? Math.round(DOWNLOAD_TICKS * 0.62) : -1
		const completed = await runDownloadTicks(
			'abort_download',
			partialDownloads.get(path) ?? 0,
			(tick) => {
				partialDownloads.set(path, tick)
				if (tick === cutAt)
					throw serverError(
						'download_interrupted',
						`connection lost; tried ${1 + (Array.isArray(args.mirrors) ? args.mirrors.length : 0)} address(es)`,
					)
			},
			path.split('/').pop(),
		)
		if (!completed) {
			// Cancelling is the user giving up on the file: the partial goes with it.
			partialDownloads.delete(path)
			return { status: 'cancelled' }
		}
		partialDownloads.delete(path)
		if (localStorage.getItem('mock-model-download') === 'corrupt') {
			throw 'Corrupt download: expected sha256 00, got ff'
		}
		virtualFs.set(path, null)
		return { status: 'completed', path }
	},

	check_model_files: (args) => ((args.paths ?? []) as string[]).map((path) => ({ path, valid: true, size: 0, reason: null })),

	cleanup_partial_downloads: () => [],

	// ({ version }) - the backend owns the URL and the destination; mirror where it lands.
	download_ytdlp: async () => {
		const completed = await runDownloadTicks('abort_download')
		if (!completed) throw 'Download cancelled'
		virtualFs.set(`${APP_LOCAL_DATA}/${ytDlpAssetNames[`${mockPlatform}-${mockArch}`]}`, null)
		return undefined
	},

	// `localStorage['mock-gpu'] = 'none'` is an Intel Mac: the engine lists no device.
	get_gpu_devices: () => (knob('mock-gpu') === 'none' ? [] : [{ index: 0, name: 'Mock GPU (Apple M-series)', description: 'mock', type: 'integrated' }]),

	// `localStorage['mock-engine'] = 'missing'` shows the "engine is missing" dialog at launch.
	engine_status: () => ({ present: knob('mock-engine') !== 'missing', dir: '/mock/app', ffmpegPresent: true }),

	// `localStorage['mock-rosetta'] = '1'` is the Intel build on Apple silicon.
	is_rosetta: () => knob('mock-rosetta') === '1',

	// The store mock already keeps every value; the atomic file write has nothing left to do here.
	save_app_config: () => undefined,
	get_config_path: () => 'app_config.json',

	get_api_base_url: () => apiBaseUrl,

	start_api_server: () => {
		apiBaseUrl = 'http://127.0.0.1:33333'
		return apiBaseUrl
	},

	stop_api_server: () => {
		apiBaseUrl = null
		return true
	},

	is_avx2_enabled: () => true,

	get_commit_hash: () => 'mockhash',

	get_cargo_features: () => ['vulkan'],

	get_logs: () =>
		[
			{ fields: { message: 'mock log line' } },
			{ fields: { message: 'mock log line: model loaded' } },
			{ fields: { message: 'mock log line: ERROR simulated failure' } },
		]
			.map((line) => JSON.stringify(line))
			.join('\n'),
}
