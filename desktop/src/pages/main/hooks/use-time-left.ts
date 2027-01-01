import { useEffect, useState } from 'react'
import { m } from '~/paraglide/messages.js'
import { createTimeLeft } from './time-left'
import type { Job } from './use-transcribe-queue'

/** How often the estimate is looked at between two progress steps. */
const TICK_MS = 5000

/** Minutes left for the file being transcribed, 0 for less than one, null while it cannot be told. */
export function useTimeLeft(jobs: Job[]): number | null {
	const running = jobs.find((job) => job.status === 'running')
	const id = running?.id ?? null
	const progress = running?.progress ?? 0
	const [estimate, setEstimate] = useState(createTimeLeft)
	const [minutes, setMinutes] = useState<number | null>(null)

	// Another file, or the same one tried again: nothing measured so far counts.
	useEffect(() => {
		setEstimate(createTimeLeft())
		setMinutes(null)
	}, [id])

	useEffect(() => {
		estimate.report(progress, performance.now())
		setMinutes(estimate.minutes(performance.now()))
	}, [estimate, progress])

	useEffect(() => {
		if (!id) return
		const timer = setInterval(() => setMinutes(estimate.minutes(performance.now())), TICK_MS)
		return () => clearInterval(timer)
	}, [estimate, id])

	return minutes
}

export function timeLeftLabel(minutes: number) {
	return minutes === 0 ? m.timeLeftUnderMinute() : m.batchTimeLeft({ minutes: String(minutes) })
}
