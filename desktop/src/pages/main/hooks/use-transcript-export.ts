import { invoke } from '@tauri-apps/api/core'
import { dirname, downloadDir, join } from '@tauri-apps/api/path'
import * as clipboard from '@tauri-apps/plugin-clipboard-manager'
import * as dialog from '@tauri-apps/plugin-dialog'
import * as fs from '@tauri-apps/plugin-fs'
import { useCallback, useMemo } from 'react'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import { formatExtensions, type TextFormat } from '~/components/format-select'
import { openPath } from '~/lib/app'
import { toDocx } from '~/lib/docx'
import { projectExportFilename } from '~/lib/project-name'
import { transcriptToPdf } from '~/lib/pdf/transcript-pdf'
import { segmentsForFormat, serializeTranscriptExport, type TranscriptExportContent, type TranscriptExportOptions } from '~/lib/transcript-export'
import type { Segment, SpeakerNames } from '~/lib/transcript'
import type { LinesMode } from '~/lib/transcript-grouping'
import type { NamedPath } from '~/lib/types'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { usePersisted } from '~/lib/config-store'
import { usePreferenceProvider } from '~/providers/preference'

interface UseTranscriptExportOptions {
	enabled?: boolean
	/** Overrides the app's text direction for this export only. */
	direction?: 'rtl' | 'ltr'
	segments: Segment[]
	summary?: string
	file: NamedPath | null
	format: TextFormat
	content: TranscriptExportContent
	showTimestamps: boolean
	showSpeakers: boolean
	speakerNames?: SpeakerNames
}

/** The folder of the last export while it is still there, then Downloads, then the transcript's own. */
async function suggestedFolder(last: string | null, mediaPath: string) {
	try {
		// Not `fs.exists`: that runs on the main thread, where a dead network share freezes the window.
		if (last && (await invoke<boolean>('is_folder_available', { path: last }))) return last
	} catch (error) {
		console.warn('failed to check the last export folder:', error)
	}
	try {
		return await downloadDir()
	} catch {
		// Some platforms may not expose a Downloads directory.
		return dirname(mediaPath)
	}
}

export function useTranscriptExport({
	enabled = true,
	direction,
	segments: stored,
	summary,
	file,
	format,
	content,
	showTimestamps,
	showSpeakers,
	speakerNames,
}: UseTranscriptExportOptions) {
	const preference = usePreferenceProvider()
	const speakerLabel = m.speakerPrefix()
	// A readable format is written the way the transcript reads on screen; subtitles and data keep the engine's lines.
	const [lines] = usePersisted<LinesMode>(CONFIG_KEYS.transcriptLines, 'original')
	const [lastFolder, setLastFolder] = usePersisted<string | null>(CONFIG_KEYS.exportFolder, null)
	const segments = useMemo(() => segmentsForFormat(format, stored, lines), [format, stored, lines])
	const serializerOptions = useMemo<TranscriptExportOptions>(
		() => ({
			content,
			showTimestamps,
			showSpeakers,
			speakerLabel,
			speakerNames,
			title: file?.name ?? '',
			direction: direction ?? preference.textAreaDirection,
			theme: preference.exportOptions.theme,
		}),
		[
			content,
			direction,
			file?.name,
			preference.exportOptions.theme,
			preference.textAreaDirection,
			showSpeakers,
			showTimestamps,
			speakerLabel,
			speakerNames,
		],
	)
	const preview = useMemo(
		() => (enabled ? serializeTranscriptExport(format, segments, summary, serializerOptions) : ''),
		[enabled, format, segments, serializerOptions, summary],
	)
	const renderedPreview = useMemo(
		() =>
			enabled && (format === 'html' || format === 'docx' || format === 'pdf')
				? serializeTranscriptExport('html', segments, summary, serializerOptions)
				: undefined,
		[enabled, format, segments, serializerOptions, summary],
	)

	const copy = useCallback(async () => {
		await clipboard.writeText(preview)
		toast.success(m.exportCopied(), { position: 'bottom-center' })
	}, [preview])

	const save = useCallback(async () => {
		if (!file || (segments.length === 0 && !summary)) return false
		const extension = formatExtensions[format].slice(1)
		const suggestedName = projectExportFilename(file.name, extension)
		const defaultPath = await join(await suggestedFolder(lastFolder, file.path), suggestedName)
		const target = await dialog.save({
			filters: [{ name: '', extensions: [extension] }],
			canCreateDirectories: true,
			defaultPath,
		})
		if (!target) return false

		try {
			if (format === 'pdf') {
				const bytes = await transcriptToPdf(segments, summary ?? '', serializerOptions, {
					transcript: m.exportTranscript(),
					summary: m.exportSummary(),
				})
				await fs.writeFile(target, bytes)
			} else if (format === 'docx') {
				const document = await toDocx(file.name, segments, serializerOptions.direction, speakerLabel, {
					content,
					showTimestamps,
					showSpeakers,
					speakerNames,
					summary,
					transcriptLabel: m.exportTranscript(),
					summaryLabel: m.exportSummary(),
				})
				await fs.writeFile(target, new Uint8Array(await document.arrayBuffer()))
			} else {
				// This is the exact string shown in the live preview.
				await fs.writeTextFile(target, preview)
			}
		} catch (error) {
			// A folder that refuses the write must not look like a save that worked.
			console.error('failed to save the export:', error)
			toast.error(`${m.error()}: ${error instanceof Error ? error.message : String(error)}`, { position: 'bottom-center' })
			return false
		}

		setLastFolder(await dirname(target))
		toast.success(m.saveSuccess(), {
			description: suggestedName,
			position: 'bottom-center',
			action: { label: m.showInFolder(), onClick: () => openPath({ name: '', path: target }) },
		})
		return true
	}, [
		content,
		file,
		format,
		lastFolder,
		preference.textAreaDirection,
		preference.theme,
		preview,
		segments,
		serializerOptions,
		showSpeakers,
		showTimestamps,
		speakerLabel,
		speakerNames,
		summary,
	])

	return { preview, renderedPreview, copy, save }
}
