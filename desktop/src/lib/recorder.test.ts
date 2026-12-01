import { describe, expect, it } from 'vitest'
import { parseRecordError } from './recorder'

describe('record_error payload', () => {
	it('carries the session the error belongs to', () => {
		expect(parseRecordError({ sessionId: 's1', message: 'The recording could not be processed' })).toEqual({
			sessionId: 's1',
			message: 'The recording could not be processed',
		})
	})

	it('still reads the payloads of older recorders', () => {
		expect(parseRecordError('boom')).toEqual({ sessionId: null, message: 'boom' })
		expect(parseRecordError({ message: 'boom' })).toEqual({ sessionId: null, message: 'boom' })
		expect(parseRecordError(null)).toEqual({ sessionId: null, message: null })
		expect(parseRecordError({ sessionId: '', message: '' })).toEqual({ sessionId: null, message: null })
	})
})
