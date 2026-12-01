// Shared fake state for the browser-mode Tauri mock.
// All paths are virtual POSIX-style paths under /mock.

export const HOME_FOLDER = '/mock/home'
export const MODELS_FOLDER = '/mock/models'
export const DOCUMENTS_FOLDER = '/mock/documents'
export const DOWNLOADS_FOLDER = '/mock/downloads'
export const APP_LOCAL_DATA = '/mock/app-data'
export const DEFAULT_MODEL_FILE = 'ggml-medium.bin'

// Virtual filesystem: path -> contents (string | Uint8Array | null for opaque binaries like models).
export const virtualFs = new Map<string, string | Uint8Array | null>([
	[`${MODELS_FOLDER}/${DEFAULT_MODEL_FILE}`, null],
	// Downloaded the old way, under its upstream filename: the catalog still knows its name.
	[`${MODELS_FOLDER}/parakeet-tdt-0.6b-v3-Q4_K_M.gguf`, null],
	[`${DOCUMENTS_FOLDER}/sample.mp3`, null],
	[`${DOCUMENTS_FOLDER}/interview.mp4`, null],
	[`${DOCUMENTS_FOLDER}/meeting-notes.wav`, null],
])

// Pre-saved transcripts so the Recents sidebar has entries to open on first load.
// Shape, folder layout and stamp must match src/lib/transcripts-store.ts.
function record(name: string, texts: string[], audioFile?: string) {
	return JSON.stringify({
		version: 1,
		name,
		sourcePath: `${DOCUMENTS_FOLDER}/${name}.mp3`,
		createdAt: new Date().toISOString(),
		language: 'english',
		modelPath: `${MODELS_FOLDER}/${DEFAULT_MODEL_FILE}`,
		...(audioFile ? { audioFile } : {}),
		segments: texts.map((text, index) => ({ start: index * 300, stop: index * 300 + 280, text })),
	})
}

/** A project folder: the record plus the copy of the media it was transcribed from. */
function seedProject(name: string, stamp: string, texts: string[]) {
	const folder = `${DOCUMENTS_FOLDER}/Vibe/${name}-${stamp}`
	virtualFs.set(`${folder}/transcript.vibe.json`, record(name, texts, 'audio.mp3'))
	virtualFs.set(`${folder}/audio.mp3`, null)
}

seedProject('team-standup', '20260820-093015', [
	'Quick recap of what everyone shipped yesterday.',
	'The new release is scheduled for Friday morning.',
	'Open blockers move to the afternoon sync.',
])
seedProject('podcast-episode', '20260818-174200', [
	'Welcome back to the show, today we talk about local AI.',
	'On-device transcription keeps your audio private.',
	'Thanks for listening, see you next week.',
])

// A long two-speaker recording cut the way engines cut them: blocks first, then a line per sentence.
const interview: [number, number, number, string][] = [
	[
		200,
		1650,
		0,
		'Thanks for making the time today. I wanted to start with how the project began, because that explains most of what came later. Can you walk me through the first few months?',
	],
	[
		1730,
		3550,
		1,
		'Sure. We started in March with three people and no budget to speak of. The first version took about 3.5 weeks, and it was held together with tape. But people used it, which surprised all of us.',
	],
	[3810, 4180, 1, 'The second thing I should mention is the funding.'],
	[4210, 4590, 1, 'Dr. Levi introduced us to the lab in June.'],
	[4610, 4840, 1, 'That changed the pace completely.'],
	[4930, 5200, 0, 'How did the team react to that?'],
	[5270, 5400, 1, 'Mixed, at first.'],
	[5430, 5680, 1, 'Some of us wanted to stay small.'],
	[5700, 6010, 1, 'Others saw it as the only way to finish.'],
	[6040, 6390, 1, 'In the end we voted, and it was close.'],
	[6480, 6790, 0, 'And looking back, was it the right call?'],
	[6850, 7020, 1, 'I think so.'],
	[7050, 7480, 1, 'We would not have reached the second release'],
	[7480, 7800, 1, 'without the extra people.'],
	[7830, 8260, 1, 'It cost us some of the early speed, though.'],
	[8560, 8990, 1, 'One more thing about that period.'],
	[9020, 9530, 1, 'We wrote almost nothing down, and we paid for it later.'],
	[9610, 9900, 0, 'What would you do differently?'],
	[9960, 10350, 1, 'Write the decisions down the day we make them.'],
	[10380, 10700, 1, 'That is really the whole lesson.'],
]
{
	const folder = `${DOCUMENTS_FOLDER}/Vibe/interview-90min-20260822-141000`
	virtualFs.set(
		`${folder}/transcript.vibe.json`,
		JSON.stringify({
			version: 1,
			name: 'interview-90min',
			sourcePath: `${DOCUMENTS_FOLDER}/interview-90min.mp3`,
			createdAt: new Date().toISOString(),
			language: 'english',
			modelPath: `${MODELS_FOLDER}/${DEFAULT_MODEL_FILE}`,
			audioFile: 'audio.mp3',
			segments: interview.map(([start, stop, speaker, text]) => ({ start, stop, speaker, text })),
		}),
	)
	virtualFs.set(`${folder}/audio.mp3`, null)
}

// One save in the pre-project-folder layout, so the mock keeps exercising back-compat.
virtualFs.set(
	`${DOCUMENTS_FOLDER}/Vibe/legacy-interview-20260810-101500.vibe.json`,
	record('legacy-interview', ['This transcript was saved as a flat file by an older build.', 'It still opens, renames and deletes in place.']),
)

export const sampleSegments: { start: number; stop: number; text: string; speaker?: number }[] = [
	{ start: 0, stop: 240, text: 'Welcome to Vibe running in browser mock mode.' },
	{ start: 240, stop: 520, text: 'This transcript is generated by the mock Tauri layer.' },
	{ start: 520, stop: 800, text: 'Every command and event is simulated in the browser.' },
	{ start: 800, stop: 1100, text: 'Use it to iterate on the UI without the desktop runtime.' },
	{ start: 1100, stop: 1400, text: 'Streaming, progress and errors behave like the real app.' },
]

// Tunables so flows are observable but fast.
export const TRANSCRIBE_SEGMENT_INTERVAL_MS = 700
/** How long the mock stays on each step before the first word. */
export const TRANSCRIBE_STAGE_MS = 1500
export const DOWNLOAD_TICKS = 20
export const DOWNLOAD_TICK_MS = 150

type MockPlatform = 'macos' | 'linux' | 'windows'

/** `localStorage['mock-platform'] = 'linux' | 'windows'` to see another platform's UI. */
function storedPlatform(): MockPlatform {
	try {
		const stored = localStorage.getItem('mock-platform')
		return stored === 'linux' || stored === 'windows' ? stored : 'macos'
	} catch {
		return 'macos'
	}
}
export const mockPlatform: MockPlatform = storedPlatform()
export const mockArch = 'aarch64'
export const appVersion = '9.9.9-mock'
export const appName = 'vibe'
