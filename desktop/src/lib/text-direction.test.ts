import { describe, expect, it } from 'vitest'
import { lineDirection } from './text-direction'

describe('lineDirection', () => {
	it('lets each line decide for itself', () => {
		expect(lineDirection('Hello there.', 'ltr')).toBe('auto')
		expect(lineDirection('שלום לכולם.', 'ltr')).toBe('auto')
		expect(lineDirection('Hello there.', 'rtl')).toBe('auto')
		expect(lineDirection('12:30', 'rtl')).toBe('auto')
	})

	it('keeps a mixed line right-to-left when the text direction is set to it', () => {
		expect(lineDirection('Vibe הוא כלי תמלול.', 'rtl')).toBe('rtl')
		expect(lineDirection('Vibe أداة رائعة.', 'rtl')).toBe('rtl')
	})
})
