import { useCallback, useRef, useState, type MutableRefObject } from 'react'
import { runFocus } from './queue-run'
import type { Job, QueuePause } from './queue-types'

interface QueueViewDeps {
	jobsRef: MutableRefObject<Job[]>
	activeIdRef: MutableRefObject<string | null>
	pauseRef: MutableRefObject<QueuePause | null>
}

/**
 * What the user is looking at, apart from what the queue is doing: one of its files, a saved
 * transcript, or home (nothing selected). Only the user moves between them; the queue may step to
 * its next file while it is being followed, and never away from text.
 */
export function useQueueView({ jobsRef, activeIdRef, pauseRef }: QueueViewDeps) {
	const [selectedId, setSelectedId] = useState<string | null>(null)
	const selectedIdRef = useRef<string | null>(null)
	const pinnedRef = useRef(false)
	// Results that arrived while the user was elsewhere. Until they look, nothing may clear them.
	const [unseen, setUnseen] = useState(false)
	const unseenRef = useRef(false)

	/** On home, or reading a saved transcript. */
	const isAway = useCallback(() => {
		const selected = jobsRef.current.find((job) => job.id === selectedIdRef.current)
		return !selected || selected.opened === true
	}, [jobsRef])

	const markUnseen = useCallback((next: boolean) => {
		unseenRef.current = next
		setUnseen(next)
	}, [])

	const select = useCallback(
		(id: string | null) => {
			selectedIdRef.current = id
			setSelectedId(id)
			if (!isAway()) markUnseen(false)
		},
		[isAway, markUnseen],
	)

	/** A choice of the user's: the queue leaves it alone. Null is home. */
	const pin = useCallback(
		(id: string | null) => {
			pinnedRef.current = true
			select(id)
		},
		[select],
	)

	const showRun = useCallback(() => {
		pinnedRef.current = false
		select(runFocus(jobsRef.current, activeIdRef.current, pauseRef.current?.jobId)?.id ?? null)
	}, [activeIdRef, jobsRef, pauseRef, select])

	/** The queue starts its next file. */
	const follow = useCallback(
		(id: string) => {
			const reading = jobsRef.current.some((job) => job.id === selectedIdRef.current && job.segments.length > 0)
			if (!pinnedRef.current && !reading) select(id)
		},
		[jobsRef, select],
	)

	/** A run ended; `hasResults` when there is something of it to look at. */
	const runEnded = useCallback(
		(hasResults: boolean) => {
			if (hasResults && isAway()) markUnseen(true)
		},
		[isAway, markUnseen],
	)

	return { selectedId, selectedIdRef, unseen, unseenRef, pin, showRun, follow, runEnded }
}
