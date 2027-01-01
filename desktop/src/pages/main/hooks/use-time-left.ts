import { useCallback, useEffect, useState } from 'react'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'
import { isPreparing } from '../components/preparing-state'
import type { BatchProgress, Job } from './queue-types'
import { batchMinutes, createTimeLeft } from './time-left'

/** How often the estimate is looked at between two progress steps. */
const TICK_MS = 5000

const startMeasuring = () => ({ estimate: createTimeLeft(), startedAt: performance.now() })

/**
 * Minutes left for the file being transcribed and for its batch: 0 for less than one, null while it cannot be told.
 * `wholeMs` is how long that file takes from beginning to end at the same pace.
 */
export function useTimeLeft(jobs: Job[], batch: BatchProgress | null) {
	const running = jobs.find((job) => job.status === 'running')
	const id = running?.id ?? null
	// A continued file starts past zero, but the work is not measured before it goes on.
	const progress = running && !isPreparing(running) ? running.progress : 0
	const waiting = jobs.filter((job) => job.status === 'queued').length
	const [measured, setMeasured] = useState(startMeasuring)
	const [timeLeft, setTimeLeft] = useState<number | null>(null)
	const [wholeMs, setWholeMs] = useState<number | null>(null)
	const [batchTimeLeft, setBatchTimeLeft] = useState<number | null>(null)

	// Another file, or the same one tried again: nothing measured so far counts.
	useEffect(() => setMeasured(startMeasuring()), [id])

	const look = useCallback(() => {
		const now = performance.now()
		const left = measured.estimate.minutes(now)
		setTimeLeft(left)
		setWholeMs(measured.estimate.whole(now))
		setBatchTimeLeft(batch && batchMinutes(batch, waiting, { left, ran: now - measured.startedAt }))
	}, [batch, measured, waiting])

	useEffect(() => {
		measured.estimate.report(progress, performance.now())
		look()
	}, [look, measured, progress])

	useEffect(() => {
		if (!id) return
		const timer = setInterval(look, TICK_MS)
		return () => clearInterval(timer)
	}, [id, look])

	return { timeLeft, wholeMs, batchTimeLeft }
}

function unit(value: number, name: 'hour' | 'minute') {
	return new Intl.NumberFormat(getLocale(), { style: 'unit', unit: name, unitDisplay: 'short' }).format(value)
}

/** From an hour on, to the nearest five minutes: an estimate that far out is no more exact than that. */
export function timeLeftLabel(minutes: number) {
	if (minutes === 0) return m.timeLeftUnderMinute()
	if (minutes < 60) return m.batchTimeLeft({ time: unit(minutes, 'minute') })
	const rounded = Math.round(minutes / 5) * 5
	const parts = [unit(Math.floor(rounded / 60), 'hour')]
	if (rounded % 60) parts.push(unit(rounded % 60, 'minute'))
	return m.batchTimeLeft({ time: parts.join(' ') })
}
