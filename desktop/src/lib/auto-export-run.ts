import { m } from '~/paraglide/messages.js'
import { exportTranscript, tauriExportIo, type AutoExportResult, type ExportInput } from '~/lib/auto-export'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { readConfig } from '~/lib/config-store'
import type { LinesMode } from '~/lib/transcript-grouping'
import type { Preference } from '~/providers/preference'

type AutoExportPreference = Pick<Preference, 'autoExport' | 'exportOptions' | 'projectsPath' | 'textAreaDirection'>

/**
 * Auto-export one finished transcript with the user's settings, wherever it was transcribed: the
 * queue or a paired phone. Null when auto-export is off or there is nothing to write; never throws.
 */
export async function autoExportTranscript(input: ExportInput, preference: AutoExportPreference): Promise<AutoExportResult | null> {
	if (!preference.autoExport.enabled || input.segments.length === 0) return null
	return exportTranscript(
		input,
		preference.autoExport,
		{
			direction: preference.textAreaDirection,
			theme: preference.exportOptions.theme,
			showTimestamps: preference.exportOptions.showTimestamps,
			showSpeakers: preference.exportOptions.showSpeakers,
			speakerLabel: m.speakerPrefix(),
			labels: { transcript: m.exportTranscript(), summary: m.exportSummary() },
			lines: readConfig<LinesMode>(CONFIG_KEYS.transcriptLines, 'original'),
		},
		tauriExportIo(preference.projectsPath),
		{ skipped: (names) => m.autoExportSkipped({ names }), fallback: m.autoExportFallback() },
	)
}
