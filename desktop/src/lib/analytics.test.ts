import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(), convertFileSrc: (path: string) => path }))
vi.mock('@tauri-apps/plugin-store', () => ({ load: vi.fn() }))

const { invoke } = await import('@tauri-apps/api/core')
const { load } = await import('@tauri-apps/plugin-store')
const { errorCode, fileExt, newAttemptId, trackFasterModel, trackTranscribeCancelled, trackTranscribeFailed } = await import('./analytics')

describe('fileExt', () => {
	it('reports a known media extension, lowercase', () => {
		expect(fileExt('/tmp/interview.mp3')).toBe('mp3')
		expect(fileExt('/tmp/interview.MP3')).toBe('mp3')
		expect(fileExt('C:\\Users\\me\\call 17.8.2026.MOV')).toBe('mov')
		expect(fileExt('relative.name.m4a')).toBe('m4a')
	})

	it('never returns part of the path', () => {
		expect(fileExt('/Users/john.doe/rec')).toBe('none')
		expect(fileExt('C:\\Users\\john.doe\\rec')).toBe('none')
		expect(fileExt('/Users/john/recording')).toBe('none')
		expect(fileExt('recording')).toBe('none')
		expect(fileExt('/Users/john/.hidden')).toBe('none')
		expect(fileExt('/Users/john/trailing.')).toBe('none')
		expect(fileExt('')).toBe('none')
	})

	it('reports anything off the media list as other', () => {
		expect(fileExt('/tmp/notes.pdf')).toBe('other')
		expect(fileExt('/tmp/name.john-doe')).toBe('other')
		expect(fileExt('/tmp/x.verylongextension')).toBe('other')
		expect(fileExt('/tmp/x.mp3 copy')).toBe('other')
	})
})

describe('errorCode', () => {
	it('keeps a plain backend code', () => {
		expect(errorCode({ code: 'invalid_audio', message: 'Audio file not found: /Users/a b/x.wav' })).toBe('invalid_audio')
	})

	it('falls back to unknown', () => {
		expect(errorCode(new Error('boom'))).toBe('unknown')
		expect(errorCode('Audio file not found: /Users/a/x.wav')).toBe('unknown')
		expect(errorCode({ code: '/Users/a/x.wav' })).toBe('unknown')
		expect(errorCode({ code: 3 })).toBe('unknown')
		expect(errorCode(null)).toBe('unknown')
	})
})

describe('attempts', () => {
	// Reading the setting also asks Rust where the config file is: only what is sent counts.
	const sent = () =>
		vi
			.mocked(invoke)
			.mock.calls.filter(([command]) => command !== 'get_config_path')
			.map(([, args]) => args)
	const analyticsEnabled = (enabled: boolean) => vi.mocked(load).mockResolvedValue({ get: async () => enabled } as never)

	it('has an id the backend accepts, new for every attempt', () => {
		const ids = Array.from({ length: 50 }, newAttemptId)
		for (const id of ids) expect(id).toMatch(/^[0-9a-f]{10}$/)
		expect(new Set(ids).size).toBe(50)
	})

	it('puts the id on the outcome, and the elapsed time on a cancel', async () => {
		analyticsEnabled(true)
		vi.mocked(invoke).mockReset().mockResolvedValue(undefined)
		await trackTranscribeCancelled('main', '/Users/john/a.mp3', { attemptId: '0123abcdef', elapsedSeconds: 42 })
		await trackTranscribeFailed('main', '/Users/john/a.mp3', { attemptId: '0123abcdef', errorCode: 'busy', errorMessage: 'busy' })
		expect(sent()).toEqual([
			{ name: 'transcribe_cancelled', props: { attempt_id: '0123abcdef', source: 'main', file_ext: 'mp3', elapsed_seconds: 42 } },
			{
				name: 'transcribe_failed',
				props: {
					attempt_id: '0123abcdef',
					source: 'main',
					error_code: 'busy',
					error_message: 'busy',
					file_ext: 'mp3',
					error_kind: 'internal',
				},
			},
		])
	})

	it('says what became of an offered model, and not which', async () => {
		analyticsEnabled(true)
		vi.mocked(invoke).mockReset().mockResolvedValue(undefined)
		await trackFasterModel('ACCEPTED', 'switch')
		expect(sent()).toEqual([{ name: 'faster_model_accepted', props: { kind: 'switch' } }])
	})

	it('sends nothing when analytics is off', async () => {
		analyticsEnabled(false)
		vi.mocked(invoke).mockReset()
		await trackTranscribeCancelled('main', '/a.mp3', { attemptId: '0123abcdef', elapsedSeconds: 1 })
		expect(sent()).toEqual([])
	})
})
