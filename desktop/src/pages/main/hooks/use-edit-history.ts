import { useCallback, useEffect, useMemo, useRef } from 'react'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import type { Segment } from '~/lib/transcript'
import type { Job, TranscribeQueue } from './queue-types'

const DELETED_TOAST = 'line-deleted'
const DELETED_TOAST_MS = 6000
const MAX_CHANGES = 200

type Change = { kind: 'segments'; before: Segment[]; after: Segment[] } | { kind: 'speaker'; speaker: number; before: string; after: string }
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
	/** After an undo or redo, with the first line it changed, or null when only a name did. */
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
		const current = change.kind === 'segments' ? job.segments : (job.speakerNames?.[change.speaker] ?? '')
		if (current !== change[from]) {
			// The transcript was replaced some other way; these changes no longer belong to it.
			histories.current.delete(historyKey(job))
			return false
		}
		if (change.kind === 'segments') queue.setSegments(job.id, change[to])
		else queue.setSpeakerName(job.id, change.speaker, change[to])
		history[direction === 'undo' ? 'redo' : 'undo'].push(change)
		toast.dismiss(DELETED_TOAST)
		onRestore(change.kind === 'segments' ? firstDifference(change[to], change[from]) : null)
		return true
	}, [])

	const record = useCallback((change: Change) => {
		const key = historyKey(latest.current.job)
		const undo = histories.current.get(key)?.undo ?? []
		histories.current.set(key, { undo: [...undo, change].slice(-MAX_CHANGES), redo: [] })
	}, [])

	const setSegments = useCallback(
		(segments: Segment[], { deleted = false } = {}) => {
			const { job, queue } = latest.current
			if (segments === job.segments) return
			const change: Change = { kind: 'segments', before: job.segments, after: segments }
			record(change)
			queue.setSegments(job.id, segments)
			if (!deleted) {
				toast.dismiss(DELETED_TOAST)
				return
			}
			toast(m.lineDeleted(), {
				id: DELETED_TOAST,
				position: 'bottom-center',
				duration: DELETED_TOAST_MS,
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
		[record, step],
	)

	const renameSpeaker = useCallback(
		(speaker: number, name: string) => {
			const { job, queue } = latest.current
			const before = job.speakerNames?.[speaker] ?? ''
			const after = name.trim()
			if (before === after) return
			record({ kind: 'speaker', speaker, before, after })
			queue.setSpeakerName(job.id, speaker, after)
			toast.dismiss(DELETED_TOAST)
		},
		[record],
	)

	// The toast speaks of the transcript it was shown over.
	const currentKey = historyKey(job)
	useEffect(() => () => void toast.dismiss(DELETED_TOAST), [currentKey])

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

	return useMemo(() => ({ setSegments, renameSpeaker }), [renameSpeaker, setSegments])
}
