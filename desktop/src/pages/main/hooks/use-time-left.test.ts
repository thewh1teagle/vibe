// @vitest-environment jsdom

import { act, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { timeLeftLabel, useTimeLeft } from './use-time-left'
import type { BatchProgress, Job } from './queue-types'

const job = (id: string, changes: Partial<Job> = {}): Job => ({
	id,
	name: id,
	path: `/media/${id}.wav`,
	status: 'running',
	progress: 0,
	segments: [],
	...changes,
})

describe('useTimeLeft', () => {
	beforeEach(() => void vi.useFakeTimers())
	afterEach(() => void vi.useRealTimers())

	function start(batch: BatchProgress | null = null) {
		const view = renderHook(({ jobs }) => useTimeLeft(jobs, batch), { initialProps: { jobs: [job('a')] } })
		const show = (...jobs: Job[]) => view.rerender({ jobs })
		const run = (id: string, upTo: number) => {
			for (let progress = 1; progress <= upTo; progress += 1) {
				act(() => void vi.advanceTimersByTime(6000))
				show(job(id, { progress }))
			}
		}
		return { show, run, left: () => view.result.current.timeLeft, batchLeft: () => view.result.current.batchTimeLeft }
	}

	it('tells the time left of the running file, and runs down on its own', () => {
		const { run, left } = start()
		run('a', 20)
		expect(left()).toBe(8)
		act(() => void vi.advanceTimersByTime(90_000))
		expect(left()).toBeNull()
	})

	it('starts over for the next file, a retry and a run that begins again', () => {
		const { show, run, left } = start()
		run('a', 20)
		show(job('a', { status: 'done', progress: 100 }), job('b'))
		expect(left()).toBeNull()
		run('b', 8)
		expect(left()).toBeNull()
		run('b', 20)
		expect(left()).toBe(8)
		// The backend runs the same file again, on the CPU.
		show(job('b', { stage: 'preparing' }))
		expect(left()).toBeNull()
		run('b', 20)
		expect(left()).toBe(8)
		show(job('b', { status: 'cancelled' }))
		expect(left()).toBeNull()
	})

	it('never says less for the batch than for its running file', () => {
		const { run, left, batchLeft } = start({ total: 2, done: 1, startedAt: 0, secondsPerFile: 30 })
		expect(batchLeft()).toBe(1)
		run('a', 10)
		expect(left()).toBeNull()
		expect(batchLeft()).toBeNull()
		run('a', 20)
		expect(batchLeft()).toBe(left())
	})
})

describe('timeLeftLabel', () => {
	it('shows hours from sixty minutes on, to five minutes', () => {
		expect([0, 1, 59, 60, 62, 208].map(timeLeftLabel)).toEqual([
			'less than a minute left',
			'about 1 min left',
			'about 59 min left',
			'about 1 hr left',
			'about 1 hr left',
			'about 3 hr 30 min left',
		])
	})
})
