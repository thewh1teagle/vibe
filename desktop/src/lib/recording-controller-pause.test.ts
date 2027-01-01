import { describe, expect, it } from 'vitest'
import { m } from '~/paraglide/messages.js'
import { harness, live, mic } from './recording-controller-harness'

const sources = [live('mic', mic.name)]
const status = (paused: boolean, elapsedMs = 5000) => ({ sessionId: 's1', elapsedMs, paused, sources })

async function recording() {
	const h = harness()
	h.setRecorderState({ state: 'recording', sessionId: 's1', elapsedMs: 5000 })
	await h.flush()
	h.emit().onStatus?.(status(false))
	expect(h.controller.getSnapshot()).toMatchObject({ phase: 'recording', paused: false })
	return h
}

describe('pausing', () => {
	it('shows what the recorder answers, and stays a live recording', async () => {
		const h = await recording()
		await h.controller.setPaused(true)
		expect(h.controller.getSnapshot()).toMatchObject({ phase: 'recording', paused: true })
		expect(h.holds()).toBe(1)
		await h.controller.setPaused(false)
		expect(h.controller.getSnapshot().paused).toBe(false)
	})

	it('is not paused before the recorder says so', async () => {
		const h = await recording()
		const pending = h.controller.setPaused(true)
		expect(h.controller.getSnapshot().paused).toBe(false)
		await pending
		h.pauseImpl.mockResolvedValueOnce({ state: 'recording', sessionId: 's1', paused: false })
		await h.controller.setPaused(false)
		await h.controller.setPaused(true)
		expect(h.controller.getSnapshot().paused).toBe(false)
	})

	it('a failure is said, and the button still tells the truth', async () => {
		const h = await recording()
		h.pauseImpl.mockRejectedValueOnce(new Error('nope'))
		await h.controller.setPaused(true)
		expect(h.controller.getSnapshot().paused).toBe(false)
		expect(h.toast.error).toHaveBeenCalledWith(m.recordingPauseFailed(), { description: 'nope' })
	})

	it('every status corrects the window, whoever pressed', async () => {
		const h = await recording()
		h.emit().onStatus?.(status(true))
		expect(h.controller.getSnapshot().paused).toBe(true)
		h.emit().onStatus?.(status(false))
		expect(h.controller.getSnapshot().paused).toBe(false)
	})

	it('a reloaded window takes over the pause and the recorded time', async () => {
		const h = harness({ state: { state: 'recording', sessionId: 's1', startedAt: new Date(0).toISOString(), paused: true, elapsedMs: 42_000, sources } })
		await h.flush()
		expect(h.controller.getSnapshot()).toMatchObject({ phase: 'recording', origin: 'external', paused: true })
		expect(h.controller.getLevels().elapsedMs).toBe(42_000)
	})

	it('stops while paused, and the next recording starts unpaused', async () => {
		const h = await recording()
		await h.controller.setPaused(true)
		await h.controller.stop()
		expect(h.stopImpl).toHaveBeenCalledTimes(1)
		expect(h.controller.getSnapshot().phase).toBe('saving')
		await h.controller.setPaused(false)
		expect(h.resumeImpl).not.toHaveBeenCalled()
		h.emit().onError?.({ sessionId: 's1', message: 'x' })
		expect(h.controller.getSnapshot()).toMatchObject({ phase: 'idle', paused: false })
	})

	it('an answer that comes after Stop changes nothing', async () => {
		const h = await recording()
		const pending = h.controller.setPaused(true)
		await h.controller.stop()
		await pending
		expect(h.controller.getSnapshot()).toMatchObject({ phase: 'saving', paused: false })
	})

	it('does not claim the other source is still recording when one is lost during a pause', async () => {
		const h = await recording()
		h.emit().onStatus?.({ ...status(true), sources: [...sources, live('system', 'AirPods')] })
		h.emit().onWarning?.({ sessionId: 's1', role: 'system', kind: 'device_lost', message: 'gone' })
		expect(h.notify).toHaveBeenCalledTimes(1)
		expect(h.notify.mock.calls[0][1]).not.toContain(m.recordingWarnMicStillRecording())
	})
})
