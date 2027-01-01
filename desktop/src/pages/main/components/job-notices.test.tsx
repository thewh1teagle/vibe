// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { m } from '~/paraglide/messages.js'
import type { Job } from '../hooks/use-transcribe-queue'
import { OPEN_EXPORT_EVENT, StoppedNotice, UnsavedBanner } from './job-notices'

const mocks = vi.hoisted(() => ({
	queue: { isAborting: false, retryJob: vi.fn(), saveJob: vi.fn() },
	openSettings: vi.fn(),
	pending: {} as Record<string, boolean>,
}))
vi.mock('../session', () => ({ useSession: () => ({ queue: mocks.queue, summaries: { pending: mocks.pending } }) }))
vi.mock('~/lib/app', () => ({ openSettingsSection: mocks.openSettings }))

const job = (changes: Partial<Job>) => ({ id: 'a', name: 'Call', path: '/a.wav', status: 'done', progress: 0, segments: [], ...changes }) as Job
const press = (name: string) => act(async () => void fireEvent.click(screen.getByRole('button', { name })))

beforeEach(() => {
	vi.clearAllMocks()
	mocks.queue.saveJob.mockResolvedValue(undefined)
})
afterEach(cleanup)

it('offers Retry on a cancelled file', async () => {
	render(<StoppedNotice job={job({ status: 'cancelled' })} dir="ltr" canRetry />)
	expect(screen.getByText(m.cancelled())).toBeTruthy()
	expect(screen.queryByRole('button', { name: m.selectModel() })).toBeNull()
	await press(m.downloadRetry())
	expect(mocks.queue.retryJob).toHaveBeenCalledWith('a')
})

it('waits for a summary of the partial text before it can be replaced', async () => {
	mocks.pending.a = true
	render(<StoppedNotice job={job({ status: 'cancelled' })} dir="ltr" canRetry />)
	await press(m.downloadRetry())
	expect(mocks.queue.retryJob).not.toHaveBeenCalled()
	delete mocks.pending.a
})

it('leads to the models when memory ran out', async () => {
	render(<StoppedNotice job={job({ status: 'error', error: 'No memory', outOfMemory: true })} dir="ltr" canRetry />)
	expect(screen.getByText('No memory')).toBeTruthy()
	await press(m.selectModel())
	expect(mocks.openSettings).toHaveBeenCalledWith('models')
})

it('says nothing about a finished file', () => {
	const { container } = render(<StoppedNotice job={job({})} dir="ltr" canRetry />)
	expect(container.innerHTML).toBe('')
})

it('offers to save again or export a transcript that was not saved', async () => {
	const onExport = vi.fn()
	window.addEventListener(OPEN_EXPORT_EVENT, onExport, { once: true })
	render(<UnsavedBanner job={job({ saveFailed: true })} />)
	await press(m.exportDialogTitle())
	expect(onExport).toHaveBeenCalledOnce()
	await press(m.downloadRetry())
	expect(mocks.queue.saveJob).toHaveBeenCalledWith('a')
})
