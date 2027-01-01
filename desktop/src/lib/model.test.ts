import { describe, expect, it } from 'vitest'
import {
	downloadErrorMessage,
	downloadStoppedMessage,
	languageAfterSelecting,
	languageForModel,
	withoutUnsupportedOptions,
	type ModelCapabilities,
} from './model'

const whisper: ModelCapabilities = {
	engine: 'whisper',
	requires_vad: false,
	languages: ['en'],
	language_detection: true,
	streaming: true,
	translation: true,
	timestamps: true,
	text_prompts: true,
}

const options = { lang: 'en', init_prompt: 'Punctuate. Use full sentences.', translate: true, n_threads: 4 }

describe('withoutUnsupportedOptions', () => {
	it('sends everything to a model that takes prompts and translation', () => {
		expect(withoutUnsupportedOptions(options, whisper)).toEqual(options)
	})

	it('drops the prompt and translation for engines that reject them, keeping the rest', () => {
		expect(withoutUnsupportedOptions(options, { ...whisper, engine: 'parakeet', text_prompts: false, translation: false })).toEqual({
			lang: 'en',
			n_threads: 4,
		})
	})

	it('leaves the options alone when no capabilities are known yet', () => {
		expect(withoutUnsupportedOptions(options, null)).toEqual(options)
		expect(withoutUnsupportedOptions(options, undefined)).toBe(options)
	})

	it('names the language as the model does, and never sends one it lacks', () => {
		const nemotron = { ...whisper, engine: 'nemotron', languages: ['en-US', 'zh-CN', 'zh-TW'] }
		const sent = (lang: string, capabilities: ModelCapabilities) => withoutUnsupportedOptions({ ...options, lang }, capabilities).lang
		expect(sent('zh-TW', nemotron)).toBe('zh-TW')
		expect(sent('zh', nemotron)).toBe('zh-CN')
		expect(sent('auto', nemotron)).toBe('auto')
		expect(sent('vi', nemotron)).toBe('auto')
		// Nothing to fall back to: the engine refuses it rather than guess another language.
		expect(sent('vi', { ...nemotron, language_detection: false })).toBe('vi')
	})
})

describe('languageForModel', () => {
	const nemotron = { ...whisper, engine: 'nemotron', languages: ['en-US', 'zh-CN', 'nb-NO'] }

	it('keeps the language across models that name it differently', () => {
		expect(languageForModel('zh', nemotron)).toBe('zh-CN')
		expect(languageForModel('no', nemotron)).toBe('nb-NO')
		expect(languageForModel('nb-NO', { ...whisper, languages: ['en', 'no'] })).toBe('no')
		expect(languageForModel('auto', nemotron)).toBe('auto')
	})

	it('falls back to detection, or to the first language of a model without it', () => {
		expect(languageForModel('vi', nemotron)).toBe('auto')
		const hebrew = { ...nemotron, languages: ['he'], language_detection: false }
		expect(languageForModel('auto', hebrew)).toBe('he')
		expect(languageForModel('en', hebrew)).toBe('he')
	})

	it('prefers the likely language where the model cannot detect one', () => {
		const three = { ...nemotron, languages: ['en', 'ru', 'uk'], language_detection: false }
		expect(languageForModel('auto', three, 'uk')).toBe('uk')
		expect(languageForModel('ru', three, 'uk')).toBe('ru')
		expect(languageForModel('auto', three, 'he-IL')).toBe('en')
		expect(languageForModel('auto', nemotron, 'zh')).toBe('auto')
	})
})

describe('languageAfterSelecting', () => {
	const four = { ...whisper, languages: ['en', 'es', 'it', 'pt'], language_detection: false }

	it('takes the language the model was looked for in, even when the model knows the saved one', () => {
		expect(languageAfterSelecting('en', four, 'en-US', 'es')).toBe('es')
		expect(languageAfterSelecting('auto', four, 'en-US', 'es')).toBe('es')
	})

	it('keeps the saved language when none was chosen or the model detects it', () => {
		expect(languageAfterSelecting('pt', four, 'en-US')).toBe('pt')
		expect(languageAfterSelecting('auto', four, 'it-IT')).toBe('it')
		expect(languageAfterSelecting('en', { ...four, language_detection: true }, 'en-US', 'es')).toBe('en')
	})
})

describe('downloadErrorMessage', () => {
	const full = { code: 'disk_full', message: 'Not enough disk space in /models', needed: 1_624_555_275, available: 212_000_000, folder: '/models' }

	it('says how much a full disk is short of, rounded up, and where', () => {
		const message = downloadErrorMessage(full)
		expect(message).toContain('1.7 GB')
		// 1412.6 MB are missing: "1.4 GB" would not be enough.
		expect(message).toContain('1.5 GB')
		expect(message).toContain('/models')
	})

	it('still says the disk is full when the size of the file is not known', () => {
		expect(downloadErrorMessage({ ...full, needed: null, available: 0 })).toBe('Not enough disk space')
	})

	it('asks for no amount when the drive reports enough room for a write that failed', () => {
		expect(downloadErrorMessage({ ...full, available: full.needed })).toBe('Not enough disk space')
	})

	it('leaves other failures to the error report', () => {
		expect(downloadStoppedMessage({ code: 'download_interrupted', message: '' })).toBe('Connection lost.')
		expect(downloadStoppedMessage('Corrupt download: expected sha256 aa, got bb')).toBeNull()
	})
})
