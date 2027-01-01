// @vitest-environment jsdom

import { act, renderHook } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import { DEFAULT_AI } from '~/lib/ai'
import type { Job, TranscribeQueue } from './use-transcribe-queue'
import { shouldAutoSummarize, useSummaries } from './use-summaries'

const ai = vi.hoisted(() => ({ finish: [] as ((text: string) => void)[] }))
vi.mock('~/lib/ai', async (original) => ({
	...(await original<typeof import('~/lib/ai')>()),
	createClient: () => ({
		stream: (_prompt: string, onToken: (token: string) => void) => new Promise<void>((resolve) => ai.finish.push((text) => (onToken(text), resolve()))),
	}),
}))
vi.mock('~/providers/preference', async () => {
	const { DEFAULT_AI: defaults } = await import('~/lib/ai')
	const preference = { ai: { ...defaults, tasks: { ...defaults.tasks, summary: { ...defaults.tasks.summary, enabled: true, autoOnFinish: true } } } }
	return { usePreferenceProvider: () => preference }
})

const segments = [{ start: 0, stop: 1, text: 'New transcript' }]

function completed(overrides: Partial<Pick<Job, 'status' | 'hydrated' | 'summary' | 'segments'>> = {}) {
	return { status: 'done', hydrated: false, summary: undefined, segments, ...overrides } as Pick<Job, 'status' | 'hydrated' | 'summary' | 'segments'>
}

describe('automatic summaries', () => {
	it('is opt-in by default', () => {
		expect(DEFAULT_AI.tasks.summary.autoOnFinish).toBe(false)
	})

	it('runs only when a session job transitions to done', () => {
		expect(shouldAutoSummarize(completed(), 'running')).toBe(true)
		expect(shouldAutoSummarize(completed(), undefined)).toBe(false)
		expect(shouldAutoSummarize(completed(), 'done')).toBe(false)
	})

	it('never auto-runs for hydrated, empty, or already summarized jobs', () => {
		expect(shouldAutoSummarize(completed({ hydrated: true }), 'running')).toBe(false)
		expect(shouldAutoSummarize(completed({ segments: [] }), 'running')).toBe(false)
		expect(shouldAutoSummarize(completed({ summary: 'Existing' }), 'running')).toBe(false)
	})
})

describe('a summary whose text was replaced while it was written', () => {
	it('is dropped, and the new text gets its own', async () => {
		const setJobSummary = vi.fn()
		const queueWith = (changes: Partial<Job>) => ({ jobs: [{ id: 'a', segments, ...changes } as Job], setJobSummary }) as unknown as TranscribeQueue
		const partial = queueWith({ status: 'cancelled' })
		const { result, rerender } = renderHook(({ queue }) => useSummaries(queue), { initialProps: { queue: partial } })
		await act(async () => void result.current.summarize(partial.jobs[0]))
		rerender({ queue: queueWith({ status: 'running' }) })
		await act(async () => rerender({ queue: queueWith({ status: 'done', textRun: 1 }) }))
		expect(ai.finish).toHaveLength(2)

		await act(async () => ai.finish[0]('Old.'))
		expect(setJobSummary).not.toHaveBeenCalled()
		expect(result.current.pending.a).toBe(true)

		await act(async () => ai.finish[1]('New.'))
		expect(setJobSummary).toHaveBeenCalledExactlyOnceWith('a', 'New.')
		expect(result.current.pending.a).toBeUndefined()
	})
})
