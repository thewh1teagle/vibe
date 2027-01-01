// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useState } from 'react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { m } from '~/paraglide/messages.js'
import type { Segment } from '~/lib/transcript'
import type { Job } from './use-transcribe-queue'
import type { TranscriptTab, TranscriptViewOptions } from './use-transcript-view'
import { useCopyTranscript } from './use-copy-transcript'

const mocks = vi.hoisted(() => ({
	writeText: vi.fn(),
	success: vi.fn(),
	error: vi.fn(),
	summaries: { pending: {} as Record<string, boolean>, drafts: {} as Record<string, string> },
}))
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText: mocks.writeText }))
vi.mock('sonner', () => ({ toast: { success: mocks.success, error: mocks.error } }))
vi.mock('~/providers/preference', () => ({ usePreferenceProvider: () => ({ textAreaDirection: 'ltr' }) }))
vi.mock('../session', () => ({ useSession: () => ({ summaries: mocks.summaries }) }))

const segments: Segment[] = [
	{ start: 0, stop: 100, text: ' Hello', speaker: 0 },
	{ start: 100, stop: 200, text: ' there.', speaker: 0 },
	{ start: 200, stop: 300, text: ' Hi!', speaker: 1 },
]
const job = { id: 'a', name: 'Call', segments, speakerNames: { 0: 'Dana' }, summary: 'Two people greet.' } as unknown as Job
const plain = { lines: 'original', showTimestamps: false, showSpeakers: false } as TranscriptViewOptions

function Harness({ initial = job, tab = 'transcript', options = {} }: { initial?: Job; tab?: TranscriptTab; options?: Partial<TranscriptViewOptions> }) {
	const [current, setCurrent] = useState(initial)
	const { copy, canCopy, copied } = useCopyTranscript({ job: current, tab, options: { ...plain, ...options } })
	return (
		<>
			<button disabled={!canCopy} onClick={() => void copy()}>
				{copied ? 'done' : 'copy'}
			</button>
			<div className="transcript-editor">
				<textarea
					defaultValue="Hello"
					onBlur={(event) =>
						setCurrent({ ...current, segments: [{ ...current.segments[0], text: event.target.value }, ...current.segments.slice(1)] })
					}
				/>
			</div>
		</>
	)
}

const button = () => screen.getByRole('button') as HTMLButtonElement
const click = () => act(async () => void fireEvent.click(button()))
const shortcut = (target: Element | Window = window, init: KeyboardEventInit = {}) =>
	act(async () => void fireEvent.keyDown(target, { key: 'C', code: 'KeyC', metaKey: true, shiftKey: true, ...init }))

beforeEach(() => {
	vi.useFakeTimers()
	vi.clearAllMocks()
	mocks.writeText.mockResolvedValue(undefined)
	mocks.summaries.pending = {}
	mocks.summaries.drafts = {}
})
afterEach(() => {
	cleanup()
	document.body.innerHTML = ''
	vi.useRealTimers()
})

it('copies the transcript laid out by the view options', async () => {
	render(<Harness options={{ lines: 'sentences', showSpeakers: true }} />)
	await click()
	expect(mocks.writeText).toHaveBeenCalledWith(`Dana\nHello there.\n\n${m.speakerPrefix()} 2\nHi!`)
})

it('leaves out hidden timestamps and speakers, and includes shown timestamps', async () => {
	const { rerender } = render(<Harness />)
	await click()
	expect(mocks.writeText).toHaveBeenLastCalledWith('Hello\n\nthere.\n\nHi!')
	rerender(<Harness options={{ showTimestamps: true }} />)
	await click()
	expect(mocks.writeText.mock.lastCall?.[0]).toContain('00:00.000 --> 00:01.000\nHello')
})

it('copies only the summary on its tab, and not while a new one is being written', async () => {
	const { rerender } = render(<Harness tab="summary" />)
	await click()
	expect(mocks.writeText).toHaveBeenCalledWith('Two people greet.')
	mocks.summaries.pending = { a: true }
	mocks.summaries.drafts = { a: 'Two' }
	rerender(<Harness tab="summary" />)
	expect(button().disabled).toBe(true)
})

it('shows the check for two seconds', async () => {
	render(<Harness />)
	await click()
	expect(button().textContent).toBe('done')
	expect(mocks.success).toHaveBeenCalledWith(m.exportCopied(), expect.anything())
	act(() => void vi.advanceTimersByTime(2000))
	expect(button().textContent).toBe('copy')
})

it('reports a failure instead of a false success', async () => {
	vi.spyOn(console, 'error').mockImplementation(() => undefined)
	mocks.writeText.mockRejectedValue(new Error('denied'))
	render(<Harness />)
	await click()
	expect(button().textContent).toBe('copy')
	expect(mocks.success).not.toHaveBeenCalled()
	expect(mocks.error).toHaveBeenCalledWith(m.copyFailed(), expect.anything())
})

it('has nothing to copy from an empty transcript', async () => {
	render(<Harness initial={{ ...job, segments: [] }} />)
	expect(button().disabled).toBe(true)
	await shortcut()
	expect(mocks.writeText).not.toHaveBeenCalled()
})

it('saves the line being edited before the shortcut copies', async () => {
	render(<Harness />)
	const editor = screen.getByRole('textbox') as HTMLTextAreaElement
	editor.focus()
	editor.value = 'Howdy'
	await shortcut(editor)
	expect(mocks.writeText).toHaveBeenCalledWith('Howdy\n\nthere.\n\nHi!')
})

it('answers the shortcut on a non-Latin layout, but not other keys or inside a dialog', async () => {
	render(<Harness />)
	await shortcut(window, { key: 'ב', metaKey: false, ctrlKey: true })
	expect(mocks.writeText).toHaveBeenCalledTimes(1)
	await shortcut(window, { key: 'J' })
	await shortcut(window, { shiftKey: false })
	const dialog = document.createElement('div')
	dialog.setAttribute('role', 'dialog')
	document.body.append(dialog)
	await shortcut()
	expect(mocks.writeText).toHaveBeenCalledTimes(1)
})
