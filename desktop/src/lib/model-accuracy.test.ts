import { describe, expect, it } from 'vitest'
import bundled from '../../../website/public/models.json'
import { normalizeAccuracy } from './model-accuracy'
import { normalizeCatalog } from './model-catalog'

const SHA = 'ab'.repeat(32)
const he = { metric: 'wer', errors: 11.2, low: 9.8, high: 12.9, recordings: 500, engine: '0.6.19' }
const accuracy = (overrides: Record<string, unknown> = {}) => ({ test: 'fleurs', sha256: SHA, languages: { he }, ...overrides })

describe('normalizeAccuracy', () => {
	it('reads a measurement', () => {
		expect(normalizeAccuracy(accuracy(), SHA)).toEqual({ he: { metric: 'wer', errors: 11.2, low: 9.8, high: 12.9, recordings: 500 } })
	})

	it('drops numbers measured on another file or on a test the app cannot describe', () => {
		expect(normalizeAccuracy(accuracy(), 'cd'.repeat(32))).toEqual({})
		expect(normalizeAccuracy(accuracy(), undefined)).toEqual({})
		expect(normalizeAccuracy(accuracy({ test: 'meetings' }), SHA)).toEqual({})
		expect(normalizeAccuracy(undefined, SHA)).toEqual({})
	})

	it('drops a malformed language and keeps the others', () => {
		const languages = { he, en: { ...he, errors: '5' }, de: { ...he, low: 12 }, fr: { ...he, metric: 'bleu' }, es: { ...he, recordings: 0 }, 'x y': he }
		expect(Object.keys(normalizeAccuracy(accuracy({ languages }), SHA))).toEqual(['he'])
	})

	it('accepts every measurement in the published catalog', () => {
		const models: { id: string; accuracy?: { languages: object } }[] = bundled.models
		for (const model of normalizeCatalog(bundled)!.models) {
			const published = models.find((entry) => entry.id === model.id)?.accuracy
			expect(Object.keys(model.accuracy)).toEqual(Object.keys(published?.languages ?? {}))
		}
	})
})
