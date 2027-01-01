// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useRef } from 'react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import type { Job } from '../hooks/use-transcribe-queue'
import { useTranscriptSearch } from '../hooks/use-transcript-search'
import type { TranscriptViewOptions } from '../hooks/use-transcript-view'
import { PLAYER_TIME_EVENT } from './player-bar'
import { TranscriptSearchField } from './transcript-search-field'
import TranscriptView from './transcript-view'

const mocks = vi.hoisted(() => {
	const scrollToIndex = vi.fn()
	const virtualizer = { scrollToIndex, getTotalSize: () => 0, getVirtualItems: () => [], measureElement: () => undefined, options: { scrollMargin: 0 } }
	return { scrollToIndex, virtualizer }
})
vi.mock('@tanstack/react-virtual', () => ({ useVirtualizer: () => mocks.virtualizer, defaultRangeExtractor: () => [] }))
vi.mock('~/providers/preference', () => ({ usePreferenceProvider: () => ({ textAreaDirection: 'ltr' }) }))
vi.mock('../session', () => ({ useSession: () => ({ queue: {}, timeLeft: null, recoveredRecordings: {} }) }))

const options = { lines: 'original', textSize: 'md', showTimestamps: true, showSpeakers: true } as TranscriptViewOptions
const words = ['alpha', 'beta word', 'gamma', 'delta word', 'omega']
const jobOf = (texts: string[], status = 'running') =>
	({ id: 'a', name: 'Call', status, progress: 50, segments: texts.map((text, i) => ({ start: i * 100, stop: i * 100 + 90, text })) }) as unknown as Job

function Harness({ job }: { job: Job }) {
	const search = useTranscriptSearch(job.segments, 'original')
	return (
		<>
			<TranscriptSearchField search={search} inputRef={useRef(null)} onClose={() => search.setQuery('')} />
			<TranscriptView job={job} query={search.query} match={search.match} moves={search.moves} onMatchShown={search.markShown} options={options} />
		</>
	)
}

const field = () => screen.getByPlaceholderText(/./)
const type = (value: string) => fireEvent.change(field(), { target: { value } })
const key = (name: string) => fireEvent.keyDown(field(), { key: name })
const tail = { align: 'end' }

beforeEach(() => {
	vi.clearAllMocks()
	vi.stubGlobal(
		'ResizeObserver',
		class {
			observe() {}
			disconnect() {}
		},
	)
})
afterEach(() => {
	cleanup()
	vi.unstubAllGlobals()
})

/** Adds a line to the live transcript and returns the scrolls it caused. */
function stream(rerender: (ui: React.ReactNode) => void, texts: string[]) {
	mocks.scrollToIndex.mockClear()
	act(() => rerender(<Harness job={jobOf(texts)} />))
	return mocks.scrollToIndex.mock.calls
}

it('keeps following a live transcript while a query is typed and after it is closed', () => {
	const { rerender } = render(<Harness job={jobOf(words)} />)
	type('word')
	key('Escape')
	expect(stream(rerender, [...words, 'new'])).toEqual([[5, tail]])
})

it('stops following when the reader moves between matches, and resumes when the search closes', () => {
	const { rerender } = render(<Harness job={jobOf(words)} />)
	type('word')
	key('Enter')
	expect(mocks.scrollToIndex).toHaveBeenLastCalledWith(0, { align: 'center' })
	expect(stream(rerender, [...words, 'new word'])).toEqual([])
	key('Escape')
	expect(mocks.scrollToIndex).toHaveBeenLastCalledWith(5, tail)
	expect(stream(rerender, [...words, 'new word', 'newer'])).toEqual([[6, tail]])
})

it('leaves the follow off after closing when the reader scrolled away', () => {
	const { rerender, container } = render(<Harness job={jobOf(words)} />)
	type('word')
	key('Enter')
	fireEvent.wheel(container.querySelector('.transcript-editor')!)
	key('Escape')
	expect(stream(rerender, [...words, 'new'])).toEqual([])
})

it('brings a single match back on every Enter', () => {
	render(<Harness job={jobOf(words, 'done')} />)
	type('gamma')
	mocks.scrollToIndex.mockClear()
	key('Enter')
	key('Enter')
	expect(mocks.scrollToIndex.mock.calls).toEqual([
		[0, { align: 'center' }],
		[0, { align: 'center' }],
	])
})

const count = () => screen.getByText(/^\d+ \/ \d+$/).textContent
const center = { align: 'center' }

it('goes to the first match on the first Enter when typing did not scroll to it', () => {
	render(<Harness job={jobOf(words)} />)
	type('word')
	key('Enter')
	expect(count()).toBe('1 / 2')
	expect(mocks.scrollToIndex).toHaveBeenLastCalledWith(0, center)
	key('Enter')
	expect(count()).toBe('2 / 2')
	expect(mocks.scrollToIndex).toHaveBeenLastCalledWith(1, center)
})

it('does the same during playback, and moves on at once when typing already showed the match', () => {
	render(<Harness job={jobOf(words, 'done')} />)
	type('word')
	expect(mocks.scrollToIndex).toHaveBeenLastCalledWith(0, center)
	key('Enter')
	expect(count()).toBe('2 / 2')
	key('Escape')
	cleanup()

	render(<Harness job={jobOf(words, 'done')} />)
	act(() => void window.dispatchEvent(new CustomEvent(PLAYER_TIME_EVENT, { detail: { seconds: 0.1, playing: true } })))
	type('word')
	key('Enter')
	expect(count()).toBe('1 / 2')
})

it('starts at the first match again when the same word is searched twice', () => {
	render(<Harness job={jobOf(words)} />)
	type('word')
	key('Enter')
	key('Enter')
	expect(count()).toBe('2 / 2')
	key('Escape')
	type('word')
	key('Enter')
	expect(count()).toBe('1 / 2')
	expect(mocks.scrollToIndex).toHaveBeenLastCalledWith(0, center)
})
