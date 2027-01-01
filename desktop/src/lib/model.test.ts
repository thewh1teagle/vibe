import { describe, expect, it } from 'vitest'
import { languageForModel, withoutUnsupportedOptions, type ModelCapabilities } from './model'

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
})
