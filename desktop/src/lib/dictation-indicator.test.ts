import { beforeEach, describe, expect, it, vi } from 'vitest'

const backend = vi.hoisted(() => ({
	calls: [] as { request: string; finish: () => void; fail: () => void }[],
}))

vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(
		(command: string, args: { state?: { status: string }; enabled?: boolean }) =>
			new Promise<void>((resolve, reject) => {
				const request = [command.replace('_dictation_indicator', ''), args.state?.status ?? args.enabled].filter((part) => part !== undefined).join(' ')
				backend.calls.push({ request, finish: resolve, fail: () => reject(new Error('no window')) })
			}),
	),
}))

import { hideDictationIndicator, setDictationIndicatorEnabled, showDictationIndicator } from './dictation-indicator'

const sent = () => backend.calls.map((call) => call.request)

describe('dictation indicator requests', () => {
	beforeEach(() => {
		backend.calls.length = 0
	})

	it('sends a request only once the one before it is done', async () => {
		const shown = showDictationIndicator({ sessionId: 1, status: 'recording' })
		const updated = showDictationIndicator({ sessionId: 1, status: 'transcribing' })
		const hidden = hideDictationIndicator(1)
		await vi.waitFor(() => expect(sent()).toEqual(['show recording']))
		backend.calls[0].finish()
		await shown
		await vi.waitFor(() => expect(sent()).toEqual(['show recording', 'show transcribing']))
		backend.calls[1].finish()
		await updated
		await vi.waitFor(() => expect(sent()).toEqual(['show recording', 'show transcribing', 'hide']))
		backend.calls[2].finish()
		await hidden
	})

	it('goes on after a request that failed, and still reports the failure', async () => {
		const off = setDictationIndicatorEnabled(false)
		const on = setDictationIndicatorEnabled(true)
		await vi.waitFor(() => expect(sent()).toEqual(['set_enabled false']))
		backend.calls[0].fail()
		await expect(off).rejects.toThrow('no window')
		await vi.waitFor(() => expect(sent()).toEqual(['set_enabled false', 'set_enabled true']))
		backend.calls[1].finish()
		await on
	})
})
