// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { m } from '~/paraglide/messages.js'
import type { Job } from '../hooks/use-transcribe-queue'
import { resumeSettings } from '../hooks/use-job-resume'
import type { Preference } from '~/providers/preference'
import { OPEN_EXPORT_EVENT, StoppedNotice, UnsavedBanner } from './job-notices'

const mocks = vi.hoisted(() => ({
	queue: { isAborting: false, retryJob: vi.fn(), saveJob: vi.fn() },
	openSettings: vi.fn(),
	ask: vi.fn(),
	preference: { modelPath: '/m.bin', modelOptions: { lang: 'en' } },
	pending: {} as Record<string, boolean>,
}))
vi.mock('../session', () => ({ useSession: () => ({ queue: mocks.queue, preference: mocks.preference }) }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ ask: mocks.ask }))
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
	expect(mocks.queue.retryJob).toHaveBeenCalledWith('a', { startOver: true })
})

const line = { start: 0, stop: 90, text: 'One' }
const unfinished = (changes: Partial<Job> = {}) =>
	job({
		status: 'cancelled',
		segments: [line],
		resume: { state: 's', time: 754.9, progress: 40, lines: 1, settings: resumeSettings(mocks.preference as unknown as Preference) },
		...changes,
	})

it('offers Continue first on a file that stopped in the middle, and says where', async () => {
	render(<StoppedNotice job={unfinished()} dir="ltr" canRetry />)
	expect(screen.getByText(m.transcriptStoppedAt({ time: '12:34' }))).toBeTruthy()
	expect(screen.getAllByRole('button').map((button) => button.textContent)).toEqual([m.queueContinue(), m.startOver()])
	await press(m.queueContinue())
	expect(mocks.queue.retryJob).toHaveBeenCalledWith('a')
})

it('still offers Continue after a start over that was cancelled while it waited', () => {
	render(<StoppedNotice job={unfinished({ startOver: true })} dir="ltr" canRetry />)
	expect(screen.getByRole('button', { name: m.queueContinue() })).toBeTruthy()
})

it('offers only to start over once the settings changed', () => {
	const resume = { ...unfinished().resume!, settings: 'other' }
	render(<StoppedNotice job={unfinished({ resume })} dir="ltr" canRetry />)
	expect(screen.queryByRole('button', { name: m.queueContinue() })).toBeNull()
	expect(screen.getByText(m.settingsChangedStartOver(), { exact: false })).toBeTruthy()
})

it('asks before starting over an edited text', async () => {
	render(<StoppedNotice job={unfinished({ edited: true })} dir="ltr" canRetry />)
	mocks.ask.mockResolvedValueOnce(false)
	await press(m.startOver())
	expect(mocks.queue.retryJob).not.toHaveBeenCalled()
	mocks.ask.mockResolvedValueOnce(true)
	await press(m.startOver())
	expect(mocks.queue.retryJob).toHaveBeenCalledWith('a', { startOver: true })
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
