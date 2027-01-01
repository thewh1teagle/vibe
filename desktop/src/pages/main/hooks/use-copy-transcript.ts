import * as clipboard from '@tauri-apps/plugin-clipboard-manager'
import { useCallback, useEffect, useRef, useState } from 'react'
import { flushSync } from 'react-dom'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import { segmentsForFormat, serializeTranscriptExport } from '~/lib/transcript-export'
import { usePreferenceProvider } from '~/providers/preference'
import { useSession } from '../session'
import type { Job } from './use-transcribe-queue'
import type { TranscriptTab, TranscriptViewOptions } from './use-transcript-view'

const COPIED_MS = 2000

/** Cmd/Ctrl+Shift+C. On a non-Latin layout the key is not a "c", so its position decides. */
function isCopyShortcut(event: KeyboardEvent) {
	if (!(event.metaKey || event.ctrlKey) || !event.shiftKey || event.altKey) return false
	return event.key.toLowerCase() === 'c' || (event.code === 'KeyC' && !/^[a-z]$/i.test(event.key))
}

/** A line still open in the editor is saved first, so the copy holds what is on screen. */
function commitOpenEdit() {
	const focused = document.activeElement
	if (focused instanceof HTMLTextAreaElement && focused.closest('.transcript-editor')) flushSync(() => focused.blur())
}

/** One-step copy of the tab being read, as plain text laid out by the view options. */
export function useCopyTranscript({ job, tab, options }: { job: Job | null; tab: TranscriptTab; options: TranscriptViewOptions }) {
	const preference = usePreferenceProvider()
	const { summaries } = useSession()
	const [copiedKey, setCopiedKey] = useState<string | null>(null)
	const timer = useRef(0)

	// While a summary is being written the screen shows a draft, not the saved text.
	const drafting = job ? Boolean(summaries.pending[job.id] && summaries.drafts[job.id]) : false
	const canCopy = tab === 'summary' ? Boolean(job?.summary?.trim()) && !drafting : Boolean(job?.segments.some((segment) => segment.text.trim()))
	const key = `${job?.id}:${tab}`

	// Formatted only when asked for: a long transcript streaming in would otherwise be rewritten on every line.
	function text() {
		if (!job || !canCopy) return ''
		return serializeTranscriptExport('normal', segmentsForFormat('normal', job.segments, options.lines), job.summary, {
			content: tab,
			showTimestamps: options.showTimestamps,
			showSpeakers: options.showSpeakers,
			speakerLabel: m.speakerPrefix(),
			speakerNames: job.speakerNames,
			title: job.name,
			direction: preference.textAreaDirection,
		})
	}
	const latest = useRef({ text, key })
	latest.current = { text, key }

	const copy = useCallback(async () => {
		commitOpenEdit()
		const { text, key } = latest.current
		const value = text()
		if (!value) return
		try {
			await clipboard.writeText(value)
		} catch (error) {
			console.error('Failed to copy the transcript', error)
			setCopiedKey(null)
			toast.error(m.copyFailed(), { description: String(error), position: 'bottom-center' })
			return
		}
		setCopiedKey(key)
		window.clearTimeout(timer.current)
		timer.current = window.setTimeout(() => setCopiedKey(null), COPIED_MS)
		toast.success(m.exportCopied(), { position: 'bottom-center', duration: COPIED_MS })
	}, [])

	useEffect(() => () => window.clearTimeout(timer.current), [])

	useEffect(() => {
		function onKeyDown(event: KeyboardEvent) {
			if (event.defaultPrevented || event.repeat || !isCopyShortcut(event)) return
			if (document.querySelector('[role="dialog"], [role="alertdialog"]')) return
			event.preventDefault()
			void copy()
		}
		window.addEventListener('keydown', onKeyDown)
		return () => window.removeEventListener('keydown', onKeyDown)
	}, [copy])

	return { copy, canCopy, copied: copiedKey === key }
}
