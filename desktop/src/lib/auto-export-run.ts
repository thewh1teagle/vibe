import { m } from '~/paraglide/messages.js'
import { exportTranscript, rewriteExport, tauriExportIo, type AutoExportResult, type ExportInput, type ExportRendering } from '~/lib/auto-export'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { readConfig } from '~/lib/config-store'
import type { LinesMode } from '~/lib/transcript-grouping'
import type { Preference } from '~/providers/preference'

type AutoExportPreference = Pick<Preference, 'autoExport' | 'exportOptions' | 'projectsPath' | 'textAreaDirection'>

function renderingFrom(preference: AutoExportPreference): ExportRendering {
	return {
		direction: preference.textAreaDirection,
		theme: preference.exportOptions.theme,
		showTimestamps: preference.exportOptions.showTimestamps,
		showSpeakers: preference.exportOptions.showSpeakers,
		speakerLabel: m.speakerPrefix(),
		labels: { transcript: m.exportTranscript(), summary: m.exportSummary() },
		lines: readConfig<LinesMode>(CONFIG_KEYS.transcriptLines, 'original'),
	}
}

/**
 * Auto-export one finished transcript with the user's settings, wherever it was transcribed: the
 * queue or a paired phone. A summary is written only when the user asked for it. Null when
 * auto-export is off or there is nothing to write; never throws.
 */
export async function autoExportTranscript(input: ExportInput, preference: AutoExportPreference): Promise<AutoExportResult | null> {
	if (!preference.autoExport.enabled || input.segments.length === 0) return null
	const content = preference.autoExport.summary ? input : { ...input, summary: undefined }
	return exportTranscript(content, preference.autoExport, renderingFrom(preference), tauriExportIo(preference.projectsPath), {
		skipped: (names) => m.autoExportSkipped({ names }),
		fallback: m.autoExportFallback(),
	})
}

/** Put a summary that arrived after the export into the files it wrote. Rejects when one cannot be written. */
export async function addSummaryToExport(input: ExportInput, exported: AutoExportResult, preference: AutoExportPreference) {
	await rewriteExport(input, exported, renderingFrom(preference), tauriExportIo(preference.projectsPath))
}
