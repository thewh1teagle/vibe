import { describe, expect, it } from 'vitest'
import { engineDied, isOutOfMemory, serverErrorCodes } from './server-errors'

describe('isOutOfMemory', () => {
	const report =
		'vibe-server process died during transcription (exited with code -1073740791)\n\nvibe-server stderr: memory allocation of 1610612736 bytes failed'

	it('trusts the code server reports', () => {
		expect(isOutOfMemory(serverErrorCodes.OUT_OF_MEMORY, 'not enough memory for 90 minutes of audio')).toBe(true)
	})

	it('reads the abort message when the allocation killed the process', () => {
		expect(isOutOfMemory(serverErrorCodes.INTERNAL_ERROR, report)).toBe(true)
		expect(engineDied(report)).toBe(true)
	})

	it('leaves GPU memory to its own code', () => {
		expect(isOutOfMemory(serverErrorCodes.GPU_OUT_OF_MEMORY, 'vk::Device::allocateMemory: ErrorOutOfDeviceMemory')).toBe(false)
	})

	it('does not read memory into an unrelated death or stream failure', () => {
		expect(isOutOfMemory(serverErrorCodes.INTERNAL_ERROR, 'vibe-server process died during transcription (killed by signal 9)')).toBe(false)
		expect(isOutOfMemory(serverErrorCodes.INTERNAL_ERROR, 'failed to read server event line: invalid json')).toBe(false)
		expect(engineDied('failed to read server event line: invalid json')).toBe(false)
	})
})
