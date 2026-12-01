import { autoProjectName } from './project-name'
import type { RecordFinishEvent } from './recorder'
import { saveTranscript, TRANSCRIPT_VERSION, type TranscriptRecord } from './transcripts-store'

export interface RecordingSavePreferences {
	projectsPath: string | null
	language?: string
	modelPath: string | null
}

export interface SavedRecordingFiles {
	record: TranscriptRecord
	recordPath: string
	mediaPath: string
	/** The chosen projects folder could not be written, so the project went to Documents/Vibe. */
	usedDefaultFolder: boolean
}

function startedAtDate(startedAt: string | undefined): Date {
	const parsed = startedAt ? new Date(startedAt) : null
	return parsed && !Number.isNaN(parsed.getTime()) ? parsed : new Date()
}

/**
 * Turn a finished recording into a durable project: the audio first, a transcript later if the user
 * wants one. The project is dated from when the recording started, not from when it was saved. When
 * the user's projects folder cannot be written (an unplugged drive), the default folder stands in,
 * so the recording is never left behind in the app's data. `null` means neither worked; the
 * recording then stays where the recorder put it.
 */
export async function saveRecordingProject(
	finish: RecordFinishEvent,
	preferences: RecordingSavePreferences,
	save: typeof saveTranscript = saveTranscript,
): Promise<SavedRecordingFiles | null> {
	const name = autoProjectName(finish.name, 'record')
	const createdAt = startedAtDate(finish.startedAt)
	const input = {
		name,
		sourcePath: finish.path,
		moveSourceMedia: true,
		segments: [],
		language: preferences.language,
		modelPath: preferences.modelPath,
		createdAt,
	}
	let saved = await save({ ...input, projectsPath: preferences.projectsPath })
	let usedDefaultFolder = false
	if (!saved && preferences.projectsPath) {
		saved = await save({ ...input, projectsPath: null })
		usedDefaultFolder = saved !== null
	}
	if (!saved) return null
	const record: TranscriptRecord = {
		version: TRANSCRIPT_VERSION,
		name,
		sourcePath: saved.mediaPath,
		createdAt: createdAt.toISOString(),
		language: preferences.language,
		modelPath: preferences.modelPath,
		segments: [],
	}
	return { record, recordPath: saved.recordPath, mediaPath: saved.mediaPath, usedDefaultFolder }
}
