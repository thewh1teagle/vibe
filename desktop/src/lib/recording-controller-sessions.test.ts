import { afterEach, describe, expect, it, vi } from 'vitest'
import { finishEvent, harness, live, mic, speakers } from './recording-controller-harness'
import { SAVING_WATCHDOG_MS, type SavedRecording } from './recording-controller'

const MERGE_FAILED = 'Audio merge failed, so only one source is in this file; every captured source is kept in /data/recordings/s1: ffmpeg exited with 1'
const SILENCE = 'The recording is silent: no sound was captured from Mic + Speakers. Check that the right device is selected and not muted.'

const interrupted = (sessionId: string, startedAt = '2026-12-01T14:32:00Z') => ({
	sessionId,
	startedAt,
	name: null,
	durationMs: 47 * 60_000,
	sources: [{ role: 'mic' as const, name: mic.name }],
})

describe('a failed merge keeps every captured source', () => {
	it('saves the project and leaves the session folder alone when the recorder says the sources were kept', async () => {
		const h = harness()
		await h.controller.start('button')
		h.emit().onFinish?.(finishEvent({ warning: MERGE_FAILED, sourcesKept: true }))
		await h.flush()
		expect(h.saveProject).toHaveBeenCalledTimes(1)
		// `complete_recording` removes the whole folder, and with it the only copy of the other source.
		expect(h.complete).not.toHaveBeenCalled()
		expect(h.kept()).toEqual(['s1'])
		// The toast names the folder, and stays long enough to be read.
		expect(h.toast.warning).toHaveBeenCalledWith('Recording saved with reduced processing', { description: MERGE_FAILED, duration: 60_000 })
		expect(h.toast.success).toHaveBeenCalledWith('Recording saved', expect.anything())
	})

	it('reads the same from a payload without the field: a warning, two sources, one with signal', async () => {
		const h = harness()
		await h.controller.start('button')
		h.emit().onFinish?.(finishEvent({ warning: MERGE_FAILED }))
		await h.flush()
		expect(h.complete).not.toHaveBeenCalled()
		expect(h.kept()).toEqual(['s1'])
	})

	it('still completes when the recorder says nothing was kept, and after a plain finish', async () => {
		const h = harness()
		await h.controller.start('button')
		h.emit().onFinish?.(finishEvent({ warning: 'Audio conversion failed; the unprocessed capture is used: x', sourcesKept: false }))
		await h.flush()
		expect(h.complete).toHaveBeenCalledWith('s1')
		expect(h.kept()).toEqual([])
	})

	it('never recovers a kept session again, and forgets the ones whose folder is gone', async () => {
		const h = harness({ kept: ['kept', 'deleted-by-the-user'] })
		h.listInterrupted.mockResolvedValueOnce([interrupted('kept'), interrupted('crashed')])
		h.recover.mockImplementation(async (sessionId: string) => {
			setTimeout(() => h.emit().onFinish?.(finishEvent({ sessionId, recovered: true })), 0)
		})
		expect(await h.controller.recoverInterrupted()).toBe(1)
		expect(h.recover.mock.calls.map(([sessionId]) => sessionId)).toEqual(['crashed'])
		expect(h.saveProject).toHaveBeenCalledTimes(1)
		expect(h.kept()).toEqual(['kept'])
	})
})

describe('dictation and recordings share the recorder by session id', () => {
	it('saves a recovered recording that finishes while a dictation is active', async () => {
		const h = harness()
		h.setDictation('d1')
		h.listInterrupted.mockResolvedValueOnce([interrupted('crashed')])
		h.recover.mockImplementation(async (sessionId: string) => {
			setTimeout(() => h.emit().onFinish?.(finishEvent({ sessionId, recovered: true })), 0)
		})
		// Resolves: the recovery loop is not left waiting for a finish dictation swallowed.
		expect(await h.controller.recoverInterrupted()).toBe(1)
		expect(h.saveProject).toHaveBeenCalledTimes(1)
		expect(h.complete).toHaveBeenCalledWith('crashed')
	})

	it("keeps handling a live recording's events when a dictation key goes down", async () => {
		const h = harness()
		await h.controller.start('button')
		h.emit().onStatus?.({ sessionId: 's1', elapsedMs: 1000, sources: [live('mic', mic.name)] })
		// Key-down flipped the flags; the dictation has no session (its start will be refused).
		h.setDictation(null)
		h.emit().onStatus?.({ sessionId: 's1', elapsedMs: 2000, sources: [live('mic', mic.name, 0.9)] })
		expect(h.controller.getLevels()).toMatchObject({ elapsedMs: 2000, levels: { mic: 0.9 } })
		h.emit().onProcessing?.({ sessionId: 's1', stage: 'finalizing' })
		expect(h.controller.getSnapshot().phase).toBe('saving')
		h.emit().onFinish?.(finishEvent())
		await h.flush()
		expect(h.saveProject).toHaveBeenCalledTimes(1)
		expect(h.complete).toHaveBeenCalledWith('s1')
		expect(h.controller.getSnapshot().phase).toBe('idle')
	})

	it('takes the first events of a dictation that does not know its session yet for the dictation', async () => {
		const h = harness()
		h.setDictation(null)
		h.emit().onStatus?.({ sessionId: 'd7', elapsedMs: 100, sources: [live('mic', mic.name)] })
		expect(h.controller.getSnapshot().phase).toBe('idle')
		h.setDictation('d7')
		h.emit().onError?.({ sessionId: 'd7', message: 'the microphone went away' })
		expect(h.reportError).not.toHaveBeenCalled()
		// Once it ended, a late event of that session is still dictation's.
		h.setDictation(false)
		h.emit().onStatus?.({ sessionId: 'd7', elapsedMs: 200, sources: [live('mic', mic.name)] })
		h.emit().onFinish?.(finishEvent({ sessionId: 'd7' }))
		await h.flush()
		expect(h.controller.getSnapshot().phase).toBe('idle')
		expect(h.saveProject).not.toHaveBeenCalled()
	})

	it('saves a finished recording once, even if its finish arrives twice', async () => {
		const h = harness()
		await h.controller.start('button')
		h.emit().onFinish?.(finishEvent())
		h.emit().onFinish?.(finishEvent({ recovered: true }))
		await h.flush()
		expect(h.saveProject).toHaveBeenCalledTimes(1)
	})
})

describe('errors name their session', () => {
	it("ends a failed recovery without touching the recording that is live", async () => {
		const h = harness()
		h.listInterrupted.mockResolvedValueOnce([interrupted('broken', '2026-12-01T10:00:00Z'), interrupted('fine', '2026-11-30T10:00:00Z')])
		let started = false
		h.recover.mockImplementation(async (sessionId: string) => {
			if (sessionId === 'broken') {
				// The user starts a recording while the first recovery is still working.
				await h.controller.start('button')
				h.emit().onStatus?.({ sessionId: 's1', elapsedMs: 500, sources: [live('mic', mic.name)] })
				started = true
				setTimeout(() => h.emit().onError?.({ sessionId: 'broken', message: 'The recording could not be processed' }), 0)
			} else {
				setTimeout(() => h.emit().onFinish?.(finishEvent({ sessionId, recovered: true })), 0)
			}
		})
		expect(await h.controller.recoverInterrupted()).toBe(2)
		expect(started).toBe(true)
		expect(h.toast.error).toHaveBeenCalledWith(
			'An interrupted recording could not be recovered',
			expect.objectContaining({ description: 'Its files are still here: /data/recordings/broken' }),
		)
		// The next one was still recovered, and the live recording never noticed.
		expect(h.recover.mock.calls.map(([sessionId]) => sessionId)).toEqual(['broken', 'fine'])
		expect(h.complete).toHaveBeenCalledWith('fine')
		expect(h.controller.getSnapshot()).toMatchObject({ phase: 'recording', sessionId: 's1' })
		expect(h.holds()).toBe(1)
		expect(h.reportError).not.toHaveBeenCalled()
	})

	it("does not reset the live recording for some other session's error", async () => {
		const h = harness()
		await h.controller.start('button')
		h.emit().onStatus?.({ sessionId: 's1', elapsedMs: 500, sources: [live('mic', mic.name)] })
		h.emit().onError?.({ sessionId: 'someone-else', message: 'boom' })
		expect(h.controller.getSnapshot().phase).toBe('recording')
		h.emit().onError?.({ sessionId: 's1', message: 'the device went away' })
		expect(h.controller.getSnapshot().phase).toBe('idle')
		expect(h.reportError).toHaveBeenCalledWith('the device went away')
	})

	it('says the audio is safe, not that a bug happened, when a failed finish kept the captures', async () => {
		const h = harness()
		await h.controller.start('button')
		h.emit().onStatus?.({ sessionId: 's1', elapsedMs: 500, sources: [live('mic', mic.name)] })
		h.emit().onError?.({
			sessionId: 's1',
			message: 'The recording could not be processed (ffmpeg failed: No space left on device (os error 28)). The captured audio is kept in /data/recordings/s1',
		})
		await Promise.resolve()
		await Promise.resolve()
		expect(h.controller.getSnapshot().phase).toBe('idle')
		expect(h.reportError).not.toHaveBeenCalled()
	})
})

describe('"Saving…" always ends', () => {
	afterEach(() => vi.useRealTimers())

	it('gives up when the recorder is idle and no finish came, and recovers the session', async () => {
		vi.useFakeTimers()
		const h = harness()
		await h.controller.start('button')
		h.emit().onStatus?.({ sessionId: 's1', elapsedMs: 500, sources: [live('mic', mic.name)] })
		h.setRecorderState({ state: 'finishing', sessionId: 's1' })
		await h.controller.stop()
		await vi.advanceTimersByTimeAsync(SAVING_WATCHDOG_MS * 3)
		// Still working: nothing to do.
		expect(h.controller.getSnapshot().phase).toBe('saving')

		h.setRecorderState({ state: 'idle' })
		await vi.advanceTimersByTimeAsync(SAVING_WATCHDOG_MS)
		// One idle look is not proof: the finish goes out just after the recorder turns idle.
		expect(h.controller.getSnapshot().phase).toBe('saving')
		await vi.advanceTimersByTimeAsync(SAVING_WATCHDOG_MS)
		expect(h.controller.getSnapshot().phase).toBe('idle')
		expect(h.holds()).toBe(0)
		expect(h.toast.error).toHaveBeenCalledWith(
			'The recording could not be saved as a project',
			expect.objectContaining({ description: 'The audio is still here: /data/recordings/s1' }),
		)
		expect(h.recover).toHaveBeenCalledWith('s1')

		// The recovery's finish saves it, and the watchdog is gone.
		h.emit().onFinish?.(finishEvent({ recovered: true }))
		await vi.advanceTimersByTimeAsync(SAVING_WATCHDOG_MS * 3)
		expect(h.saveProject).toHaveBeenCalledTimes(1)
		expect(h.complete).toHaveBeenCalledWith('s1')
		expect(h.recover).toHaveBeenCalledTimes(1)
	})

	it('leaves a save that finishes in time alone', async () => {
		vi.useFakeTimers()
		const h = harness()
		await h.controller.start('button')
		h.setRecorderState({ state: 'finishing', sessionId: 's1' })
		await h.controller.stop()
		await vi.advanceTimersByTimeAsync(SAVING_WATCHDOG_MS)
		h.setRecorderState({ state: 'idle' })
		h.emit().onFinish?.(finishEvent())
		await vi.advanceTimersByTimeAsync(SAVING_WATCHDOG_MS * 3)
		expect(h.toast.error).not.toHaveBeenCalled()
		expect(h.recover).not.toHaveBeenCalled()
		expect(h.saveProject).toHaveBeenCalledTimes(1)
	})

	it('reads the recorder state only after its listeners are registered', async () => {
		const order: string[] = []
		let registered: () => void = () => undefined
		const h = harness({
			state: { state: 'finishing', sessionId: 's4' },
			listen: () => new Promise<void>((resolve) => (registered = () => (order.push('listening'), resolve()))),
			onStateRead: () => order.push('state'),
		})
		await h.flush()
		expect(order).toEqual([])
		expect(h.controller.getSnapshot().phase).toBe('idle')
		registered()
		await h.flush()
		expect(order).toEqual(['listening', 'state'])
		expect(h.controller.getSnapshot()).toMatchObject({ phase: 'saving', origin: 'external', sessionId: 's4' })
		h.controller.dispose()
	})
})

describe('quitting waits for the real result', () => {
	it('answers false at once when nothing is being recorded', async () => {
		const h = harness()
		expect(await h.controller.stopAndSave()).toBe(false)
		expect(h.stopImpl).not.toHaveBeenCalled()
	})

	it('answers false when the project could not be saved: the app stays, with the toast', async () => {
		const h = harness()
		await h.controller.start('button')
		h.saveProject.mockResolvedValueOnce(null)
		const quitting = h.controller.stopAndSave()
		await h.flush()
		h.emit().onFinish?.(finishEvent())
		expect(await quitting).toBe(false)
		expect(h.toast.error).toHaveBeenCalledWith(
			'The recording could not be saved as a project',
			expect.objectContaining({ description: expect.stringContaining('The audio is still here') }),
		)
	})

	it('answers false when the recording ends in an error, true when it is already being saved and lands', async () => {
		const failing = harness()
		await failing.controller.start('button')
		const failed = failing.controller.stopAndSave()
		await failing.flush()
		failing.emit().onError?.({ sessionId: null, message: 'Recording stopped without any captured audio' })
		expect(await failed).toBe(false)

		const saving = harness()
		await saving.controller.start('button')
		await saving.controller.stop()
		const saved = saving.controller.stopAndSave()
		saving.emit().onFinish?.(finishEvent())
		expect(await saved).toBe(true)
		expect(saving.stopImpl).toHaveBeenCalledTimes(1)
	})
})

describe('a silent recording says one thing', () => {
	const silent = (role: 'mic' | 'system') => ({ role, name: role === 'mic' ? mic.name : speakers.name, durationMs: 60_000, peak: 0, hadSignal: false })

	it('shows one localized toast and never the English sentence from the recorder', async () => {
		const h = harness()
		await h.controller.start('button')
		h.emit().onFinish?.(finishEvent({ warning: SILENCE, sources: [silent('mic'), silent('system')] }))
		await h.flush()
		expect(h.toast.warning).toHaveBeenCalledTimes(1)
		expect(h.toast.warning).toHaveBeenCalledWith('Recording saved', {
			description: 'Nothing was captured, so the recording is silent. Check that the right device is selected and not muted.',
			duration: 15_000,
		})
		expect(h.toast.success).not.toHaveBeenCalled()
		expect(h.toast.info).not.toHaveBeenCalled()
		// Silence is not a reason to keep the raw captures.
		expect(h.complete).toHaveBeenCalledWith('s1')
	})

	it('says nothing about silent system audio after a short recording', async () => {
		const h = harness()
		await h.controller.start('button')
		h.emit().onFinish?.(
			finishEvent({ durationMs: 12_000, sources: [{ role: 'mic', name: mic.name, durationMs: 12_000, peak: 0.5, hadSignal: true }, silent('system')] }),
		)
		await h.flush()
		expect(h.toast.success).toHaveBeenCalledTimes(1)
		expect(h.toast.info).not.toHaveBeenCalled()
		expect(h.toast.warning).not.toHaveBeenCalled()
	})

	it('tells a recovered silent recording apart too, in the user’s language', async () => {
		const h = harness()
		const saved: SavedRecording[] = []
		h.controller.setSavedHandler((recording) => saved.push(recording))
		h.emit().onFinish?.(finishEvent({ recovered: true, warning: SILENCE, sources: [silent('mic')] }))
		await h.flush()
		expect(saved).toHaveLength(1)
		expect(h.toast.warning).toHaveBeenCalledTimes(1)
		expect(h.toast.warning).toHaveBeenCalledWith('Recording saved', expect.objectContaining({ description: expect.stringContaining('Nothing was captured') }))
	})
})

describe('source warnings', () => {
	it('does not call a silent microphone "still recording" when system audio fails', async () => {
		const h = harness()
		await h.controller.start('button')
		h.emit().onStatus?.({ sessionId: 's1', elapsedMs: 7000, sources: [live('mic', mic.name, 0), live('system', speakers.name)] })
		h.emit().onWarning?.({ sessionId: 's1', role: 'mic', kind: 'no_signal', message: '' })
		h.emit().onWarning?.({ sessionId: 's1', role: 'system', kind: 'device_lost', message: '' })
		expect(h.notify).toHaveBeenLastCalledWith('System audio is not being recorded', 'The device was disconnected.')
	})
})
