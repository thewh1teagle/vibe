import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { groupSegments, type LinesMode } from '~/lib/transcript-grouping'
import type { Segment } from '~/lib/transcript'
import { splitByQuery } from '../components/highlight'

/** One occurrence of the query: which sentence, and which of the occurrences in it. */
export interface SearchMatch {
	id: number
	occurrence: number
}

const NO_SEGMENTS: Segment[] = []

/** The transcript search: its query, every occurrence, and the one the reader is at. */
export function useTranscriptSearch(segments: Segment[] = NO_SEGMENTS, lines: LinesMode) {
	const [query, setQuery] = useState('')
	const [position, setPosition] = useState(0)
	// Counts the reader's own moves: with a single match a move lands on it again, yet still means "show me".
	const [moves, setMoves] = useState(0)
	// Whether the current match was scrolled to. While the view follows a live transcript it is not,
	// and then the first move forward goes to the match the counter already names.
	const shownRef = useRef(false)
	const markShown = useCallback(() => {
		shownRef.current = true
	}, [])
	// A layout effect, so that it runs before the view's own effect reports the new match as shown.
	useLayoutEffect(() => {
		shownRef.current = false
	}, [query, lines])
	const searching = query !== ''

	const sentences = useMemo(() => (searching ? groupSegments(segments, lines).flatMap((row) => row.sentences) : []), [searching, segments, lines])
	const matches = useMemo(
		() =>
			sentences.flatMap((sentence): SearchMatch[] =>
				splitByQuery(sentence.text, query)
					.filter((part) => part.match)
					.map((_, occurrence) => ({ id: sentence.id, occurrence })),
			),
		[sentences, query],
	)

	useEffect(() => setPosition(0), [query, lines])

	// An edit can remove the last matches while the reader is on one of them.
	const at = Math.min(position, Math.max(0, matches.length - 1))
	const step = (by: 1 | -1) => {
		if (matches.length === 0) return
		const from = by === 1 && !shownRef.current ? at - 1 : at
		setPosition((from + by + matches.length) % matches.length)
		markShown()
		setMoves((count) => count + 1)
	}

	return { query, setQuery, count: matches.length, at, match: matches[at] ?? null, moves, markShown, step }
}

export type TranscriptSearch = ReturnType<typeof useTranscriptSearch>
