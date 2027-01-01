import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

import { fatalRunError, isDownloadInterrupted, serverErrorCodes } from '~/lib/server-errors'
import { classifyRunFailure } from './queue-engine'

describe('fatalRunError', () => {
	it('stops the run for a full disk and for an engine still busy after its own wait', () => {
		expect(fatalRunError(serverErrorCodes.DISK_FULL, 'No space left on device (os error 28)')).toBe('disk_full')
		expect(fatalRunError(serverErrorCodes.BUSY, 'another transcription is running')).toBe('busy')
	})

	it('keeps stopping for an unloaded model and a dead engine', () => {
		expect(fatalRunError(serverErrorCodes.NO_MODEL, '')).toBe('no_model')
		expect(fatalRunError(serverErrorCodes.INTERNAL_ERROR, 'no model loaded')).toBe('no_model')
		expect(fatalRunError(serverErrorCodes.INTERNAL_ERROR, 'vibe-server process died during transcription (killed by signal 9)')).toBe('engine_died')
	})

	it('lets an error that only concerns one file pass', () => {
		expect(fatalRunError(serverErrorCodes.INVALID_AUDIO, 'not audio')).toBeNull()
		expect(fatalRunError(serverErrorCodes.OUT_OF_MEMORY, 'failed to allocate')).toBeNull()
		expect(fatalRunError(serverErrorCodes.GPU_ERROR, 'ggml_metal: failed')).toBeNull()
		expect(fatalRunError(undefined, 'something else')).toBeNull()
	})
})

describe('classifyRunFailure', () => {
	it('pauses, rather than fails, on a full disk or a busy engine', () => {
		expect(classifyRunFailure('disk_full', '')).toEqual({ kind: 'pause', reason: 'disk_full' })
		expect(classifyRunFailure('busy', '')).toEqual({ kind: 'pause', reason: 'busy' })
	})

	it('answers out of memory with a plain sentence, never a bug report', () => {
		expect(classifyRunFailure('out_of_memory', 'failed to allocate 3 GiB')).toEqual({
			kind: 'plain',
			message: 'Not enough memory to load this model. Close other apps or pick a smaller model.',
		})
		expect(classifyRunFailure('out_of_memory', 'not enough memory for 90 minutes of audio', 'file')).toEqual({
			kind: 'plain',
			message: 'Not enough memory for this file. Close other apps, or split the file into shorter parts.',
		})
	})

	it('sends a missing engine to its own dialog', () => {
		expect(classifyRunFailure('server_binary_missing', 'vibe-server not found')).toEqual({ kind: 'engine_missing' })
	})

	it('reports everything unexpected, stopping the run only when it must', () => {
		expect(classifyRunFailure('internal_error', 'boom')).toEqual({ kind: 'report', fatal: null })
		expect(classifyRunFailure('no_model', '')).toEqual({ kind: 'report', fatal: 'no_model' })
		expect(classifyRunFailure('invalid_audio', 'not audio')).toEqual({ kind: 'user' })
	})
})

describe('isDownloadInterrupted', () => {
	it('reads the code however the command rejected', () => {
		expect(isDownloadInterrupted({ code: 'download_interrupted', message: 'connection reset' })).toBe(true)
		expect(isDownloadInterrupted('download_interrupted: connection reset')).toBe(true)
		expect(isDownloadInterrupted(new Error('download_interrupted'))).toBe(true)
		expect(isDownloadInterrupted('Corrupt download: expected sha256 00, got ff')).toBe(false)
		expect(isDownloadInterrupted({ code: 'internal_error', message: 'x' })).toBe(false)
		expect(isDownloadInterrupted(null)).toBe(false)
	})
})
