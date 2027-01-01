// @vitest-environment jsdom

import { act, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useTimeLeft } from './use-time-left'
import type { Job } from './use-transcribe-queue'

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

	function start() {
		const view = renderHook(({ jobs }) => useTimeLeft(jobs), { initialProps: { jobs: [job('a')] } })
		const show = (...jobs: Job[]) => view.rerender({ jobs })
		const run = (id: string, upTo: number) => {
			for (let progress = 1; progress <= upTo; progress += 1) {
				act(() => void vi.advanceTimersByTime(6000))
				show(job(id, { progress }))
			}
		}
		return { show, run, left: () => view.result.current }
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
})
