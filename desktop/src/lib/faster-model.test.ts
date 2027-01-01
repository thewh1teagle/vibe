import { describe, expect, it } from 'vitest'
import { findFasterModel, hasRecovered, isSlow } from './faster-model'
import { catalogFilename, type CatalogModel } from './model-catalog'
import { bundledCatalog } from './model-catalog-source'

type RunOptions = NonNullable<Parameters<typeof findFasterModel>[1]>

const { models } = bundledCatalog
const byId = (id: string) => models.find((model) => model.id === id) as CatalogModel

function options(file: string, lang: string, changes: Partial<RunOptions> = {}, modelOptions = {}): RunOptions {
	return {
		modelPath: `C:\\models\\${file}`,
		modelOptions: { lang, ...modelOptions },
		diarizeEnabled: false,
		stableTimestampsEnabled: false,
		...changes,
	} as RunOptions
}
const offered = (id: string, lang: string, among = models) => findFasterModel(among, options(catalogFilename(byId(id)), lang))?.to.id ?? null

describe('the faster model offered', () => {
	it('is about as accurate in the language spoken', () => {
		const from = (id: string, languages: string[]) => Object.fromEntries(languages.map((language) => [language, offered(id, language)]))
		expect(from('whisper-large-v3-turbo', ['en', 'de', 'es', 'it', 'pt', 'he', 'hi'])).toEqual({
			en: 'parakeet-tdt-0.6b-v3',
			de: 'parakeet-tdt-0.6b-v3',
			es: 'parakeet-tdt-0.6b-v3',
			it: 'parakeet-tdt-0.6b-v3',
			pt: 'parakeet-tdt-0.6b-v3',
			he: 'parakeet-tdt-0.6b-v3-he',
			hi: 'nemotron-3.5-asr-streaming-0.6b',
		})
		expect(offered('whisper-large-v3-turbo-he', 'he')).toBe('parakeet-tdt-0.6b-v3-he')
	})

	it('is none where every faster model makes clearly more mistakes', () => {
		expect(['fr', 'nl', 'pl'].map((language) => offered('whisper-large-v3-turbo', language))).toEqual([null, null, null])
	})

	it('is none without results to compare', () => {
		expect(['tr', 'ja', 'sv', 'auto', ''].map((language) => offered('whisper-large-v3-turbo', language))).toEqual([null, null, null, null, null])
		expect(offered('nb-whisper-large', 'no')).toBeNull()
		const otherTests = models.map((model) =>
			model.id === 'parakeet-tdt-0.6b-v3' ? { ...model, accuracy: { de: { ...model.accuracy.de, tests: ['Common Voice'] } } } : model,
		)
		expect(offered('whisper-large-v3-turbo', 'de', otherTests)).toBeNull()
	})

	it('is none for a model that is fast already, or that the catalog does not know', () => {
		expect(offered('parakeet-tdt-0.6b-v3', 'en')).toBeNull()
		expect(offered('whisper-tiny', 'en')).toBeNull()
		expect(findFasterModel(models, options('my-model.bin', 'en'))).toBeNull()
		// Several catalog models are published under this name.
		expect(findFasterModel(models, options('ggml-model.bin', 'he'))).toBeNull()
		expect(findFasterModel(models, undefined)).toBeNull()
	})

	it('has to be tagged fast and be at most half the size', () => {
		const changed = (changes: Partial<CatalogModel>) => models.map((model) => (model.id === 'parakeet-tdt-0.6b-v3' ? { ...model, ...changes } : model))
		expect(offered('whisper-large-v3-turbo', 'de', changed({ tags: [] }))).toBeNull()
		expect(offered('whisper-large-v3-turbo', 'de', changed({ size: 1_000_000_000 }))).toBeNull()
		expect(offered('whisper-large-v3-turbo', 'de', changed({ size: undefined }))).toBeNull()
	})

	it('is none when the run asks for what only the slow model does, or is slow for another reason', () => {
		const file = 'ggml-large-v3-turbo.bin'
		expect(findFasterModel(models, options(file, 'en'))).not.toBeNull()
		expect(findFasterModel(models, options(file, 'en', {}, { translate: true }))).toBeNull()
		expect(findFasterModel(models, options(file, 'en', {}, { init_prompt: 'Vibe, Tauri' }))).toBeNull()
		expect(findFasterModel(models, options(file, 'en', { stableTimestampsEnabled: true }))).toBeNull()
		expect(findFasterModel(models, options(file, 'en', {}, { word_timestamps: true, max_sentence_len: 32 }))).toBeNull()
	})
})

it('calls a run slow from twice the length of the recording, and recovered under one and a half', () => {
	expect([isSlow(119_000, 60), isSlow(120_000, 60)]).toEqual([false, true])
	expect([hasRecovered(90_000, 60), hasRecovered(89_000, 60)]).toEqual([false, true])
})
