import type { BatchProgress } from './queue-types'

/**
 * About how long the running file still takes, from the pace of its progress. Pure: every time is
 * passed in, in milliseconds.
 *
 * Progress arrives in lumps (one step per decoded window), so the pace is taken over the last few
 * stretches of at least `STRETCH_MS`. A stretch far slower than its neighbours is a computer that
 * slept or an engine that hung, not the pace of the work, and is left out.
 */
export interface TimeLeft {
	/** Progress in percent. Zero, or less than before, means the file started over. */
	report: (progress: number, now: number) => void
	/** Whole minutes left, 0 for less than one, or null while there is nothing reliable to say. */
	minutes: (now: number) => number | null
	/** How long the whole file takes at this pace, in milliseconds. Null whenever `minutes` is. */
	whole: (now: number) => number | null
}

interface Stretch {
	ms: number
	percent: number
}

const MINUTE = 60_000
const STRETCH_MS = 10_000
/** How many stretches the pace covers. */
const KEPT = 12
/** Steps closer together than this are one step: a suspended window gets everything it missed at once. */
const BURST_MS = 1000
/** Nothing is shown until the last three paces lie this close to each other. */
const STEADY_RATIO = 1.2
/** This many times the normal wait, and at least a minute, is a stall. */
const STALL_FACTOR = 4

const paceOf = ({ ms, percent }: Stretch) => ms / percent

/** The stretches that describe the work itself: no sleep and no hang among them. */
function working(stretches: Stretch[]) {
	const paces = stretches.map(paceOf).sort((a, b) => a - b)
	const normal = paces[Math.floor((paces.length - 1) / 2)]
	return stretches.filter((stretch) => stretch.ms <= MINUTE || paceOf(stretch) <= STALL_FACTOR * normal)
}

function total(stretches: Stretch[]): Stretch {
	return stretches.reduce((sum, { ms, percent }) => ({ ms: sum.ms + ms, percent: sum.percent + percent }), { ms: 0, percent: 0 })
}

/** A minute of work is measured, and the last two stretches hardly changed the pace. */
function isSteady(stretches: Stretch[]) {
	if (stretches.length < 3 || total(working(stretches)).ms < MINUTE) return false
	const paces = [0, 1, 2].map((newest) => paceOf(total(working(stretches.slice(0, stretches.length - newest)))))
	return Math.max(...paces) <= STEADY_RATIO * Math.min(...paces)
}

export function createTimeLeft(): TimeLeft {
	let stretches: Stretch[] = []
	let last = { progress: 0, at: 0 }
	/** Where the stretch being measured began. */
	let from: typeof last | null = null
	let steady = false
	let shown: number | null = null

	function report(progress: number, now: number) {
		if (progress <= 0 || progress < last.progress) {
			stretches = []
			last = { progress: 0, at: now }
			from = null
			steady = false
			shown = null
		}
		if (progress <= last.progress) return
		const previous = last
		last = { progress, at: now }
		// The first step also holds what comes before the work, like finding speech, so it only starts the clock.
		if (!from) {
			from = last
			return
		}
		if (from === previous && now - previous.at < BURST_MS) {
			// The rest of the step that ended the stretch before, so it belongs there.
			from = last
			const before = stretches.pop()
			if (before) stretches.push({ ms: before.ms + now - previous.at, percent: before.percent + progress - previous.progress })
		} else if (now - from.at >= STRETCH_MS) {
			stretches = [...stretches, { ms: now - from.at, percent: progress - from.progress }].slice(-KEPT)
			from = last
		}
		steady ||= isSteady(stretches)
	}

	/** The pace to go by, or null while there is none. */
	function measured(now: number) {
		if (!steady || last.progress >= 100) return null
		const kept = working(stretches)
		const normalWait = Math.max(...kept.map(({ ms }) => ms))
		const waited = now - last.at
		if (waited > Math.max(MINUTE, STALL_FACTOR * normalWait)) return null
		return { pace: paceOf(total(kept)), waited: Math.min(waited, normalWait) }
	}

	function whole(now: number) {
		const current = measured(now)
		return current && current.pace * 100
	}

	function minutes(now: number) {
		const current = measured(now)
		if (!current) return null
		// Between steps the clock runs down, but never past the next step.
		const left = (current.pace * (100 - last.progress) - current.waited) / MINUTE
		const rounded = left < 1 ? 0 : Math.round(left)
		// Down as it comes, up only when it is clearly more, so that it does not flicker.
		if (shown === null || rounded < shown || left > shown * 1.15 + 1.5) shown = rounded
		return shown
	}

	return { report, minutes, whole }
}

/**
 * Minutes left for the whole batch: the running file, and the waiting ones at the average of those
 * that finished. Null while there is nothing to go by. `ran` is how long the running file has taken, in milliseconds.
 */
export function batchMinutes(batch: BatchProgress, waiting: number, running: { left: number | null; ran: number }): number | null {
	const average = batch.secondsPerFile === null ? null : batch.secondsPerFile / 60
	if (waiting > 0 && average === null) return null
	const rest = waiting * (average ?? 0)
	// The row of the running file shows its own estimate, so this one is built on the same number.
	if (running.left !== null) return running.left + Math.round(rest)
	// Until it has one it counts as an average file, unless it already took longer than that.
	const left = average === null ? -1 : average - running.ran / MINUTE
	return left < 0 ? null : Math.round(left + rest)
}
