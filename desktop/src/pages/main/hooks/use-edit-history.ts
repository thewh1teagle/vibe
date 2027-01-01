import { useCallback, useEffect, useMemo, useRef } from 'react'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import { addMerge, mergeSpeakers as merged, type Segment, type SpeakerMerges, type SpeakerNames } from '~/lib/transcript'
import type { Job, TranscribeQueue } from './queue-types'

const UNDO_TOAST = 'transcript-undo'
const UNDO_TOAST_MS = 6000
const MAX_CHANGES = 200

/** What a merge of two speakers changes, kept together so one undo takes back all of it. */
interface Speakers {
	segments: Segment[]
	speakerNames: SpeakerNames
	/** Only while the file is not finished. */
	merged?: SpeakerMerges
}
type Change =
	| { kind: 'segments'; before: Segment[]; after: Segment[] }
	| { kind: 'speaker'; speaker: number; before: string; after: string }
	| { kind: 'merge'; line: number; before: Speakers; after: Speakers }
type Direction = 'undo' | 'redo'
type History = Record<Direction, Change[]>

/** Cmd/Ctrl+Z, with Shift to redo. On a non-Latin layout the key is not a "z", so its position decides. */
function historyShortcut(event: KeyboardEvent): Direction | null {
	if (!(event.metaKey || event.ctrlKey) || event.altKey) return null
	const z = event.key.toLowerCase() === 'z' || (event.code === 'KeyZ' && !/^[a-z]$/i.test(event.key))
	return z ? (event.shiftKey ? 'redo' : 'undo') : null
}

/** A field being typed in undoes its own typing. A line's editor nothing was typed in yet has none. */
function ownsUndo(target: EventTarget | null) {
	if (!(target instanceof HTMLElement)) return false
	if (target.isContentEditable || ['INPUT', 'SELECT'].includes(target.tagName)) return true
	return target.tagName === 'TEXTAREA' && target.dataset.untouched === undefined
}

/** A run that replaced the text starts a new history: older changes do not belong to its lines. */
const historyKey = (job: Job) => `${job.id}:${job.textRun ?? 0}`

/** The first line two versions of a transcript differ in. */
function firstDifference(a: Segment[], b: Segment[]) {
	const at = a.findIndex((segment, index) => segment !== b[index])
	return at < 0 ? a.length : at
}

/**
 * Undo and redo for what the user changes in the open transcript: edited and deleted lines, and
 * speakers. Each change keeps the lines before and after it, so an undone delete returns the very
 * same line; both directions go through the queue's setters, which save the result.
 */
export function useEditHistory({
	job,
	queue,
	enabled,
	onRestore,
}: {
	job: Job
	queue: Pick<TranscribeQueue, 'setSegments' | 'setSpeakerName'>
	/** Whether the shortcuts apply: the transcript is on screen and can be edited. */
	enabled: boolean
	/** After an undo or redo, with the line to show: the first it changed, where a merge was made, or null when only a name did. */
	onRestore: (segment: number | null) => void
}) {
	const histories = useRef(new Map<string, History>())
	const latest = useRef({ job, queue, onRestore })
	latest.current = { job, queue, onRestore }

	const step = useCallback((direction: Direction) => {
		const { job, queue, onRestore } = latest.current
		const history = histories.current.get(historyKey(job))
		const change = history?.[direction].pop()
		if (!history || !change) return false
		const [from, to] = direction === 'undo' ? (['after', 'before'] as const) : (['before', 'after'] as const)
		const intact =
			change.kind === 'speaker'
				? (job.speakerNames?.[change.speaker] ?? '') === change[from]
				: job.segments === (change.kind === 'merge' ? change[from].segments : change[from])
		if (!intact) {
			// The transcript was replaced some other way; these changes no longer belong to it.
			histories.current.delete(historyKey(job))
			return false
		}
		if (change.kind === 'segments') queue.setSegments(job.id, change[to])
		else if (change.kind === 'merge') queue.setSegments(job.id, change[to].segments, change[to].speakerNames, change[to].merged)
		else queue.setSpeakerName(job.id, change.speaker, change[to])
		history[direction === 'undo' ? 'redo' : 'undo'].push(change)
		toast.dismiss(UNDO_TOAST)
		if (change.kind === 'segments') onRestore(firstDifference(change[to], change[from]))
		else onRestore(change.kind === 'merge' ? change.line : null)
		return true
	}, [])

	const record = useCallback((change: Change) => {
		const key = historyKey(latest.current.job)
		const undo = histories.current.get(key)?.undo ?? []
		histories.current.set(key, { undo: [...undo, change].slice(-MAX_CHANGES), redo: [] })
	}, [])

	/** Say what happened, with a way back. */
	const offerUndo = useCallback(
		(message: string, change: Change) => {
			toast(message, {
				id: UNDO_TOAST,
				position: 'bottom-center',
				duration: UNDO_TOAST_MS,
				action: {
					label: m.undo(),
					onClick: () => {
						// Clicking here can first save a line that was still open; that is not the one to undo.
						const undo = histories.current.get(historyKey(latest.current.job))?.undo
						if (undo?.[undo.length - 1] === change) step('undo')
					},
				},
			})
		},
		[step],
	)

	const setSegments = useCallback(
		(segments: Segment[], { deleted = false } = {}) => {
			const { job, queue } = latest.current
			if (segments === job.segments) return
			const change: Change = { kind: 'segments', before: job.segments, after: segments }
			record(change)
			queue.setSegments(job.id, segments)
			if (deleted) offerUndo(m.lineDeleted(), change)
			else toast.dismiss(UNDO_TOAST)
		},
		[offerUndo, record],
	)

	/** @returns whether the name is a new one. */
	const saveName = useCallback(
		(speaker: number, name: string) => {
			const { job, queue } = latest.current
			const before = job.speakerNames?.[speaker] ?? ''
			const after = name.trim()
			if (before === after) return false
			record({ kind: 'speaker', speaker, before, after })
			queue.setSpeakerName(job.id, speaker, after)
			return true
		},
		[record],
	)

	const renameSpeaker = useCallback(
		(speaker: number, name: string) => {
			if (saveName(speaker, name)) toast.dismiss(UNDO_TOAST)
		},
		[saveName],
	)

	/**
	 * `line` is where the user did it. `name` is what the editor there calls the merged speaker: a newly
	 * typed one is a rename of its own, made first, so undoing the merge brings it back.
	 */
	const mergeSpeakers = useCallback(
		(line: number, from: number, into: number, name: string) => {
			const { job, queue } = latest.current
			if (from === into) return
			saveName(from, name)
			const { [from]: _, ...others } = job.speakerNames ?? {}
			const before: Speakers = {
				segments: job.segments,
				speakerNames: name.trim() ? { ...others, [from]: name.trim() } : others,
				merged: job.resume?.merged,
			}
			const after: Speakers = {
				...merged(before.segments, before.speakerNames, from, into),
				merged: job.resume && addMerge(job.resume.merged, from, into),
			}
			const change: Change = { kind: 'merge', line, before, after }
			record(change)
			queue.setSegments(job.id, change.after.segments, change.after.speakerNames, change.after.merged)
			offerUndo(m.speakersMerged(), change)
		},
		[offerUndo, record, saveName],
	)

	// The toast speaks of the transcript it was shown over.
	const currentKey = historyKey(job)
	useEffect(() => () => void toast.dismiss(UNDO_TOAST), [currentKey])

	useEffect(() => {
		if (!enabled) return
		function onKeyDown(event: KeyboardEvent) {
			const direction = historyShortcut(event)
			if (!direction || event.defaultPrevented || ownsUndo(event.target)) return
			if (document.querySelector('[role="dialog"], [role="alertdialog"]')) return
			if (step(direction)) event.preventDefault()
		}
		window.addEventListener('keydown', onKeyDown)
		return () => window.removeEventListener('keydown', onKeyDown)
	}, [enabled, step])

	return useMemo(() => ({ setSegments, renameSpeaker, mergeSpeakers }), [mergeSpeakers, renameSpeaker, setSegments])
}
