import { describe, expect, it } from 'vitest'
import { normalizeAccuracy } from './model-accuracy'

const source = { name: 'Board', url: 'https://example.com' }
const entry = { source, speech: 'natural', unit: 'words', errors: { he: 14.9 } }

describe('normalizeAccuracy', () => {
	it('reads each language with its source and kind of speech', () => {
		expect(normalizeAccuracy([entry, { ...entry, speech: 'read', unit: 'characters', errors: { zh: 4.84 } }])).toEqual({
			he: { errors: 14.9, unit: 'words', speech: 'natural', source },
			zh: { errors: 4.84, unit: 'characters', speech: 'read', source },
		})
	})

	it('drops what it cannot describe and keeps the rest', () => {
		const broken = [
			null,
			{ ...entry, speech: 'songs' },
			{ ...entry, unit: 'lines' },
			{ ...entry, source: { name: 'Board', url: 'javascript:alert(1)' } },
			{ ...entry, errors: { en: '5', de: -1, fr: 101, 'x y': 4 } },
		]
		expect(normalizeAccuracy([...broken, entry])).toEqual(normalizeAccuracy([entry]))
		expect(normalizeAccuracy(undefined)).toEqual({})
		expect(normalizeAccuracy({ test: 'fleurs' })).toEqual({})
	})
})
