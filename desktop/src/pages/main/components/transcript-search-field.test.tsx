// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useEffect, useRef } from 'react'
import { afterEach, expect, it } from 'vitest'
import type { Segment } from '~/lib/transcript'
import { m } from '~/paraglide/messages.js'
import { useTranscriptSearch } from '../hooks/use-transcript-search'
import { Highlight } from './highlight'
import { TranscriptSearchField } from './transcript-search-field'

const lines: Segment[] = [
	{ start: 0, stop: 100, text: 'The cat (the one) sat.' },
	{ start: 100, stop: 200, text: 'Nothing here.' },
	{ start: 200, stop: 300, text: 'Then it left.' },
]

function Harness({ segments = lines }: { segments?: Segment[] }) {
	const search = useTranscriptSearch(segments, 'original')
	// Stands in for the transcript, which scrolls to the first match while the query is typed.
	useEffect(search.markShown, [search.query, search.markShown])
	return (
		<>
			<TranscriptSearchField search={search} inputRef={useRef(null)} onClose={() => search.setQuery('')} />
			{segments.map((segment, id) => (
				<p key={id}>
					<Highlight text={segment.text} query={search.query} current={search.match?.id === id ? search.match.occurrence : -1} />
				</p>
			))}
		</>
	)
}

const field = () => screen.getByRole('textbox')
const type = (value: string) => fireEvent.change(field(), { target: { value } })
const status = () => screen.getByRole('status').textContent
/** The marked words, with the current one in brackets. */
const marks = () => [...document.querySelectorAll('mark')].map((mark) => (mark.dataset.current ? `[${mark.textContent}]` : mark.textContent))

afterEach(() => cleanup())

it('counts every occurrence and walks through them both ways, around the ends', () => {
	render(<Harness />)
	expect(screen.queryByRole('status')).toBeNull()
	type('the')
	expect(status()).toBe('1 / 3')
	expect(marks()).toEqual(['[The]', 'the', 'The'])
	fireEvent.keyDown(field(), { key: 'Enter' })
	expect(marks()).toEqual(['The', '[the]', 'The'])
	fireEvent.click(screen.getByRole('button', { name: m.nextMatch() }))
	expect(status()).toBe('3 / 3')
	fireEvent.click(screen.getByRole('button', { name: m.nextMatch() }))
	expect(status()).toBe('1 / 3')
	fireEvent.keyDown(field(), { key: 'Enter', shiftKey: true })
	expect(status()).toBe('3 / 3')
})

it('starts again for a new query, takes it literally, and has nowhere to go without matches', () => {
	render(<Harness />)
	type('the')
	fireEvent.keyDown(field(), { key: 'Enter' })
	type('(the')
	expect(status()).toBe('1 / 1')
	type('zebra')
	expect(status()).toBe('0')
	expect((screen.getByRole('button', { name: m.nextMatch() }) as HTMLButtonElement).disabled).toBe(true)
})

it('stays on a real match when an edit removes the last one', () => {
	const { rerender } = render(<Harness />)
	type('the')
	fireEvent.keyDown(field(), { key: 'Enter', shiftKey: true })
	rerender(<Harness segments={lines.slice(0, 2)} />)
	expect(status()).toBe('2 / 2')
	expect(marks()).toEqual(['The', '[the]'])
})
