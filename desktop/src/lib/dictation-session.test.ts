import { beforeEach, describe, expect, it } from 'vitest'
import { dictationSession } from './dictation-session'

describe('dictation session', () => {
	beforeEach(() => dictationSession.reset())

	it('is pending from key-down until it knows its session', () => {
		expect(dictationSession.isActive()).toBe(false)
		dictationSession.begin()
		expect(dictationSession.isActive()).toBe(true)
		expect(dictationSession.isPending()).toBe(true)
		expect(dictationSession.current()).toBeNull()
		dictationSession.claim('d1')
		expect(dictationSession.isPending()).toBe(false)
		expect(dictationSession.current()).toBe('d1')
		expect(dictationSession.owns('d1')).toBe(true)
		expect(dictationSession.owns('s1')).toBe(false)
	})

	it('still owns a session after it ended, so a late event is not taken for a recording', () => {
		dictationSession.begin()
		dictationSession.claim('d1')
		dictationSession.end()
		expect(dictationSession.isActive()).toBe(false)
		expect(dictationSession.current()).toBeNull()
		expect(dictationSession.owns('d1')).toBe(true)
		dictationSession.begin()
		expect(dictationSession.isPending()).toBe(true)
	})

	it('does not remember sessions for ever', () => {
		for (let at = 0; at < 100; at += 1) dictationSession.claim(`d${at}`)
		expect(dictationSession.owns('d99')).toBe(true)
		expect(dictationSession.owns('d0')).toBe(false)
	})
})
