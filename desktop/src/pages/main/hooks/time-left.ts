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
}

interface Stretch {
	ms: number
	percent: number
}

const MINUTE = 60_000
const STRETCH_MS = 10_000
/** How many stretches the pace covers. */
const KEPT = 12
/** How many of the last ones say what is normal now; a lasting change of pace wins once it fills half of them. */
const RECENT = 5
/** Nothing is shown before this much measured work. */
const WARM_UP_MS = MINUTE
/** Nor before this many paces in a row lie within `STEADY_RATIO` of each other. */
const STEADY_COUNT = 3
const STEADY_RATIO = 1.2
/** This many times the normal wait, and at least a minute, is a stall. */
const STALL_FACTOR = 4

function median(values: number[]) {
	const sorted = [...values].sort((a, b) => a - b)
	return sorted[Math.floor((sorted.length - 1) / 2)]
}

const paceOf = (stretch: Stretch) => stretch.ms / stretch.percent

/** The stretches that describe the work itself: no sleep and no hang among them. */
function working(stretches: Stretch[]) {
	const normal = median(stretches.slice(-RECENT).map(paceOf))
	return stretches.filter((stretch) => stretch.ms <= MINUTE || paceOf(stretch) <= STALL_FACTOR * normal)
}

export function createTimeLeft(): TimeLeft {
	let stretches: Stretch[] = []
	let paces: number[] = []
	/** Where the stretch being measured began. */
	let from: { progress: number; at: number } | null = null
	let last = { progress: 0, at: 0 }
	let measured = 0
	let steady = false
	let shown: number | null = null

	function report(progress: number, now: number) {
		if (progress <= 0 || progress < last.progress) {
			stretches = []
			paces = []
			from = null
			last = { progress: 0, at: now }
			measured = 0
			steady = false
			shown = null
			if (progress <= 0) return
		}
		if (progress === last.progress) return
		last = { progress, at: now }
		// The first step also holds what comes before the work, like finding speech, so it only starts the clock.
		if (!from) {
			from = last
			return
		}
		const stretch = { ms: now - from.at, percent: progress - from.progress }
		if (stretch.ms < STRETCH_MS) return
		from = last
		stretches = [...stretches, stretch].slice(-KEPT)
		const kept = working(stretches)
		const ms = kept.reduce((sum, { ms }) => sum + ms, 0)
		measured = Math.max(measured, ms)
		paces = [...paces, ms / kept.reduce((sum, { percent }) => sum + percent, 0)].slice(-STEADY_COUNT)
		steady ||= measured >= WARM_UP_MS && paces.length === STEADY_COUNT && Math.max(...paces) <= STEADY_RATIO * Math.min(...paces)
	}

	function minutes(now: number) {
		if (!steady || last.progress >= 100) return null
		const normalWait = Math.max(...working(stretches).map(({ ms }) => ms))
		const waited = now - last.at
		if (waited > Math.max(MINUTE, STALL_FACTOR * normalWait)) return null
		// Between steps the clock runs down, but never past the next step.
		const left = (paces[paces.length - 1] * (100 - last.progress) - Math.min(waited, normalWait)) / MINUTE
		const rounded = left < 1 ? 0 : Math.round(left)
		if (shown === null) shown = rounded
		// A little past the rounding edge before it moves down, and clearly more before it goes back up.
		else if (rounded < shown && left < (shown === 1 ? 0.9 : shown - 0.6)) shown = rounded
		else if (left >= shown + Math.max(1.5, shown * 0.15)) shown = rounded
		return shown
	}

	return { report, minutes }
}
