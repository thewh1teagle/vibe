import { describe, expect, it } from 'vitest'
import { batchMinutes, createTimeLeft } from './time-left'

const SECOND = 1000
const MINUTE = 60 * SECOND

/** A run that can be driven step by step, looking at the estimate every second like the app does (or more often). */
function start() {
	const estimate = createTimeLeft()
	let now = 5 * MINUTE
	let progress = 0
	const seen: (number | null)[] = []
	estimate.report(0, now)
	return {
		seen,
		wait(ms: number) {
			for (let passed = 0; passed < ms; passed += SECOND) {
				now += SECOND
				seen.push(estimate.minutes(now))
			}
		},
		/** The clock moves with nobody looking, like a computer that sleeps. */
		sleep(ms: number) {
			now += ms
		},
		step(percent = 1) {
			progress += percent
			estimate.report(progress, now)
			seen.push(estimate.minutes(now))
		},
		restart() {
			progress = 0
			estimate.report(0, now)
		},
		run(steps: number, seconds: number, percent = 1) {
			for (let i = 0; i < steps; i += 1) {
				this.wait(seconds * SECOND)
				this.step(percent)
			}
		},
		now: () => estimate.minutes(now),
		whole: () => estimate.whole(now),
	}
}

describe('time left', () => {
	it('says nothing in the first minute of work, then how long is left', () => {
		const run = start()
		run.run(10, 6)
		expect(run.seen.every((minutes) => minutes === null)).toBe(true)
		run.run(10, 6)
		expect(run.now()).toBe(8)
	})

	it('knows how long the whole file takes, as soon as it knows how long is left', () => {
		const run = start()
		run.run(10, 6)
		expect(run.whole()).toBeNull()
		run.run(20, 6)
		expect(run.whole()).toBe(10 * MINUTE)
		run.wait(2 * MINUTE)
		expect([run.now(), run.whole()]).toEqual([null, null])
	})

	it('does not count the time before the first step', () => {
		const run = start()
		run.wait(20 * MINUTE)
		run.run(20, 6)
		expect(run.now()).toBe(8)
	})

	it('counts down one minute at a time and never back up at an even pace', () => {
		const run = start()
		run.run(99, 6)
		const shown = run.seen.filter((minutes) => minutes !== null)
		expect(shown[0]).toBeGreaterThanOrEqual(8)
		expect(shown[shown.length - 1]).toBe(0)
		for (let i = 1; i < shown.length; i += 1) expect([0, 1]).toContain(shown[i - 1] - shown[i])
	})

	it('stays calm when the steps come unevenly', () => {
		const run = start()
		for (let i = 0; i < 30; i += 1) run.run(1, [2, 11, 4, 7][i % 4], 1)
		const before = run.seen.length
		for (let i = 0; i < 50; i += 1) run.run(1, [2, 11, 4, 7][i % 4], 1)
		const shown = run.seen.slice(before)
		const changes = shown.filter((minutes, i) => i > 0 && minutes !== shown[i - 1])
		expect(shown).not.toContain(null)
		expect(changes.length).toBeLessThanOrEqual(6)
	})

	it('counts down between the rare steps of a slow file', () => {
		const run = start()
		run.run(6, 240, 2)
		expect(run.now()).toBe(176)
		run.wait(3 * MINUTE)
		expect(run.now()).toBe(173)
	})

	it('waits for a pace that settles', () => {
		const run = start()
		run.run(3, 50)
		run.run(1, 20)
		run.run(2, 10)
		expect(run.now()).toBeNull()
	})

	it('ignores a night of sleep, before and after the estimate shows', () => {
		const early = start()
		early.run(2, 12)
		early.sleep(8 * 60 * MINUTE)
		early.run(10, 12)
		expect(early.now()).toBe(18)

		const late = start()
		late.run(20, 12)
		expect(late.now()).toBe(16)
		late.sleep(8 * 60 * MINUTE)
		expect(late.now()).toBeNull()
		late.step()
		expect(late.now()).toBe(16)
	})

	it('goes away while the engine hangs', () => {
		const run = start()
		run.run(20, 6)
		run.wait(MINUTE)
		expect(run.now()).not.toBeNull()
		run.wait(5 * SECOND)
		expect(run.now()).toBeNull()
	})

	it('follows a pace that changes for good', () => {
		const run = start()
		run.run(20, 12)
		run.run(20, 70)
		expect(run.now()).toBe(70)
	})

	it('starts over with the file', () => {
		const run = start()
		run.run(40, 6)
		run.restart()
		expect(run.now()).toBeNull()
		run.run(8, 30)
		expect(run.now()).toBe(46)
	})

	it('says nothing once the last step is in', () => {
		const run = start()
		run.run(100, 6)
		expect(run.now()).toBeNull()
	})

	it('takes what a suspended window missed as one step', () => {
		const run = start()
		run.run(20, 12)
		expect(run.now()).toBe(16)
		// Ten minutes of steps, delivered together when the window wakes up.
		run.sleep(10 * MINUTE)
		for (let i = 0; i < 50; i += 1) {
			run.sleep(20)
			run.step()
		}
		expect(run.now()).toBe(6)
		run.run(1, 12)
		expect(run.now()).toBe(6)
	})

	it('takes a burst before anything was measured as the start', () => {
		const run = start()
		run.sleep(5 * MINUTE)
		for (let i = 0; i < 30; i += 1) {
			run.sleep(20)
			run.step()
		}
		run.run(10, 12)
		expect(run.now()).toBe(12)
	})
})

describe('time left for a batch', () => {
	const batch = (secondsPerFile: number | null) => ({ total: 5, done: 2, startedAt: 0, secondsPerFile })

	it('adds the waiting files to what is left of the running one', () => {
		expect(batchMinutes(batch(60), 2, { left: 22, ran: 0 })).toBe(24)
		expect(batchMinutes(batch(60), 0, { left: 22, ran: 0 })).toBe(22)
		expect(batchMinutes(batch(null), 0, { left: 22, ran: 0 })).toBe(22)
	})

	it('says nothing with no finished file to compare the waiting ones to', () => {
		expect(batchMinutes(batch(null), 2, { left: 22, ran: 0 })).toBeNull()
		expect(batchMinutes(batch(null), 0, { left: null, ran: 0 })).toBeNull()
	})

	it('takes the running file for an average one only while it can still be', () => {
		expect(batchMinutes(batch(120), 2, { left: null, ran: MINUTE })).toBe(5)
		expect(batchMinutes(batch(120), 2, { left: null, ran: 3 * MINUTE })).toBeNull()
	})
})
