// Mock of the 3.4 recorder: sessions, per-source status, warnings, the finishing stages and
// interrupted recordings, so every recording state of the UI can be driven in the browser.
//
// Knobs (localStorage, read when a recording starts):
//   mock-recording = system-quiet   system audio stays silent ("Waiting for sound", empty at the end)
//                    mic-silent     the microphone delivers zeros; `no_signal` after 6 s
//                    system-lost    the system device disconnects after 5 s
//                    disk-full      the disk fills up after 5 s
//                    start-fails    `start_record` rejects
//   mock-recording-interrupted = 1     one interrupted recording waits to be recovered at launch
//                                fail  ...and recovering it fails
//   mock-platform = linux           PulseAudio-shaped device ids
//   mock-linux-sound-server = off   ...and no system-audio entries at all
import { emitMockEvent, onMockEvent } from '../event-bus'
import { APP_LOCAL_DATA, mockPlatform, virtualFs } from '../state'
import type { CommandHandlerMap } from '../types'

export interface MockAudioDevice {
	isDefault: boolean
	isInput: boolean
	id: string
	name: string
}

type Role = 'mic' | 'system'
type SourceState = 'live' | 'quiet' | 'no_data' | 'failed'

interface MockSession {
	sessionId: string
	startedAt: Date
	stem: string
	sources: { role: Role; name: string }[]
	scenario: string
	tick: number
	timer: number
	lost: Set<Role>
	hadSignal: Set<Role>
	paused: boolean
	/** When the pause that is going on began. */
	pausedAt: number
}

const STATUS_TICK_MS = 100
const STAGE_MS = 300

let live: MockSession | null = null
let finishing: MockSession | null = null
let interruptedSeeded = false
const interrupted: { sessionId: string; startedAt: string; name: string | null; durationMs: number; sources: { role: Role; name: string }[] }[] = []

function knob(name: string) {
	try {
		return localStorage.getItem(name) ?? ''
	} catch {
		return ''
	}
}

/** Shaped like the real stable ids (cpal's `<host>:<uid>`), never a list position. */
export function mockAudioDevices(): MockAudioDevice[] {
	if (mockPlatform === 'linux') {
		const microphone = { isDefault: true, isInput: true, id: 'pulseaudio:alsa_input.pci-0000_00_1f.3.analog-stereo', name: 'Built-in Audio Analog Stereo' }
		// Without PipeWire or PulseAudio there is nothing to take a monitor of: no system-audio entry.
		if (knob('mock-linux-sound-server') === 'off') return [microphone]
		return [
			microphone,
			{ isDefault: false, isInput: true, id: 'pulseaudio:alsa_input.usb-Blue_Yeti-00.analog-stereo', name: 'Yeti Stereo Microphone' },
			// System-audio entries are sinks; the recorder captures each through its `.monitor`.
			{ isDefault: true, isInput: false, id: 'pulseaudio:alsa_output.pci-0000_00_1f.3.analog-stereo', name: 'Built-in Audio Analog Stereo' },
			{ isDefault: false, isInput: false, id: 'pulseaudio:bluez_output.AC_12_2F_50_11_9B.1', name: 'WH-1000XM4' },
		]
	}
	return [
		{ isDefault: true, isInput: true, id: 'mock:mic', name: 'Mock Microphone' },
		{ isDefault: true, isInput: false, id: 'mock:out', name: 'Mock Speakers' },
	]
}

function pad(value: number) {
	return String(value).padStart(2, '0')
}

function stamp(date: Date, separator: string) {
	return `${date.getFullYear()}${separator}${pad(date.getMonth() + 1)}${separator}${pad(date.getDate())}`
}

function newSessionId(date: Date) {
	const random = Math.random().toString(36).slice(2, 6).padEnd(4, '0')
	return `${stamp(date, '')}-${pad(date.getHours())}${pad(date.getMinutes())}${pad(date.getSeconds())}-${random}`
}

/**
 * Fake speech envelope: two slow sines (syllables + phrase breathing) plus jitter, so the mock
 * meter moves like a voice instead of a metronome. Returns 0.05..0.9.
 */
function speechLevel(tick: number, phase: number) {
	const syllables = 0.5 + 0.5 * Math.sin(tick * 0.55 + phase)
	const phrase = 0.55 + 0.45 * Math.sin(tick * 0.09 + 1.3 + phase)
	return Math.min(0.9, Math.max(0.05, syllables * phrase * 0.8 + Math.random() * 0.18))
}

function sourceStatus(session: MockSession, role: Role): { role: Role; name: string; state: SourceState; level: number } {
	const name = session.sources.find((source) => source.role === role)?.name ?? ''
	if (session.lost.has(role)) return { role, name, state: 'failed', level: 0 }
	if (role === 'mic' && session.scenario === 'mic-silent') return { role, name, state: 'quiet', level: 0 }
	if (role === 'system' && session.scenario === 'system-quiet') return { role, name, state: 'no_data', level: 0 }
	session.hadSignal.add(role)
	return { role, name, state: 'live', level: speechLevel(session.tick, role === 'mic' ? 0 : 2.1) }
}

function warn(session: MockSession, role: Role | null, kind: string, message: string) {
	emitMockEvent('record_warning', { sessionId: session.sessionId, role, kind, message })
}

function onTick(session: MockSession) {
	// The recorder's clock stands still during a pause; its statuses go on.
	if (session.paused) return emitStatus(session)
	session.tick += 1
	const hasMic = session.sources.some((source) => source.role === 'mic')
	const hasSystem = session.sources.some((source) => source.role === 'system')
	if (session.tick === 60 && session.scenario === 'mic-silent' && hasMic) warn(session, 'mic', 'no_signal', 'The microphone delivered only silence for 6 s')
	if (session.tick === 50 && session.scenario === 'system-lost' && hasSystem) {
		session.lost.add('system')
		warn(session, 'system', 'device_lost', 'The output device was disconnected')
	}
	if (session.tick === 50 && session.scenario === 'disk-full') warn(session, null, 'disk_full', 'No space left on device')
	emitStatus(session)
}

function emitStatus(session: MockSession) {
	emitMockEvent('record_status', {
		sessionId: session.sessionId,
		elapsedMs: session.tick * STATUS_TICK_MS,
		paused: session.paused,
		pausedMs: pausedMs(session),
		sources: sources(session),
	})
}

function pausedMs(session: MockSession) {
	return session.paused ? Date.now() - session.pausedAt : undefined
}

function sources(session: MockSession) {
	return session.sources.map((source) => {
		const status = sourceStatus(session, source.role)
		return session.paused ? { ...status, level: 0 } : status
	})
}

function currentState() {
	const session = live ?? finishing
	if (!session) return { state: 'idle', paused: false }
	return {
		state: live ? 'recording' : 'finishing',
		sessionId: session.sessionId,
		startedAt: session.startedAt.toISOString(),
		sources: sources(session),
		paused: live !== null && session.paused,
		pausedMs: live ? pausedMs(live) : undefined,
		elapsedMs: session.tick * STATUS_TICK_MS,
	}
}

/** Idempotent, and answered with the state that results, like the real one. */
function setPaused(paused: boolean) {
	if (live && live.paused !== paused) {
		live.paused = paused
		live.pausedAt = Date.now()
		console.info('[mock]', paused ? 'pause_recording' : 'resume_recording')
		emitStatus(live)
	}
	return currentState()
}

function emitFinish(session: MockSession, durationMs: number, recovered: boolean) {
	const name = `${session.stem}.wav`
	const path = `${APP_LOCAL_DATA}/recordings/${session.sessionId}/${name}`
	virtualFs.set(path, null)
	emitMockEvent('record_finish', {
		path,
		name,
		warning: null,
		sessionId: session.sessionId,
		startedAt: session.startedAt.toISOString(),
		durationMs,
		recovered,
		sources: session.sources.map((source) => ({
			role: source.role,
			name: source.name,
			durationMs,
			peak: session.hadSignal.has(source.role) ? 0.8 : 0,
			hadSignal: session.hadSignal.has(source.role),
		})),
	})
}

/** Like the real stop: returns at once, and the finishing stages run in the background. Idempotent. */
function stop() {
	const session = live
	if (!session) return
	live = null
	finishing = session
	window.clearInterval(session.timer)
	const stages = ['finalizing', 'mixing', 'normalizing']
	stages.forEach((stage, at) => setTimeout(() => emitMockEvent('record_processing', { sessionId: session.sessionId, stage }), at * STAGE_MS))
	setTimeout(() => {
		finishing = null
		emitFinish(session, session.tick * STATUS_TICK_MS, false)
	}, stages.length * STAGE_MS)
}

// The pre-3.4 way to stop keeps working.
onMockEvent('stop_record', stop)

function seedInterrupted() {
	if (interruptedSeeded) return
	interruptedSeeded = true
	if (!knob('mock-recording-interrupted')) return
	const startedAt = new Date(Date.now() - 3 * 60 * 60 * 1000)
	interrupted.push({
		sessionId: newSessionId(startedAt),
		startedAt: startedAt.toISOString(),
		name: null,
		durationMs: 47 * 60 * 1000 + 12_000,
		sources: [
			{ role: 'mic', name: 'Mock Microphone' },
			{ role: 'system', name: 'Mock Speakers' },
		],
	})
}

export const recorderHandlers: CommandHandlerMap = {
	get_audio_devices: () => mockAudioDevices(),

	// Atomic like the real one: it starts with every requested source, or not at all.
	start_record: (args) => {
		console.info('[mock] start_record', args)
		if (live || finishing) throw 'A recording is already in progress'
		const scenario = knob('mock-recording')
		if (scenario === 'start-fails') throw 'Could not open the audio device'
		const known = mockAudioDevices()
		const requested = Array.isArray(args?.devices) ? (args.devices as MockAudioDevice[]) : []
		if (requested.length === 0) throw 'At least one audio device is required'
		const startedAt = new Date()
		const recordingName = typeof args?.recordingName === 'string' ? args.recordingName.trim() : ''
		const session: MockSession = {
			sessionId: newSessionId(startedAt),
			startedAt,
			stem: recordingName || `${stamp(startedAt, '-')} ${pad(startedAt.getHours())}-${pad(startedAt.getMinutes())}-${pad(startedAt.getSeconds())}`,
			sources: requested.map((device) => ({ role: device.isInput ? ('mic' as const) : ('system' as const), name: device.name })),
			scenario,
			tick: 0,
			timer: 0,
			lost: new Set(),
			hadSignal: new Set(),
			paused: false,
			pausedAt: 0,
		}
		session.timer = window.setInterval(() => onTick(session), STATUS_TICK_MS)
		live = session
		// The real command resolves devices by id and reports any it had to replace with the default.
		const deviceFallbacks = requested
			.filter((device) => !known.some((candidate) => candidate.id === device.id && candidate.isInput === device.isInput))
			.map((device) => ({
				requested: device.name,
				used: known.find((candidate) => candidate.isDefault && candidate.isInput === device.isInput)?.name ?? '',
				isInput: device.isInput,
			}))
		return { deviceFallbacks }
	},

	stop_recording: () => stop(),

	pause_recording: () => setPaused(true),

	resume_recording: () => setPaused(false),

	recording_state: () => currentState(),

	complete_recording: (args) => {
		console.info('[mock] complete_recording: raw captures deleted for', args?.sessionId)
	},

	list_interrupted_recordings: () => {
		seedInterrupted()
		return [...interrupted]
	},

	recover_recording: (args) => {
		const index = interrupted.findIndex((recording) => recording.sessionId === args?.sessionId)
		if (index < 0) throw `No interrupted recording ${String(args?.sessionId)}`
		if (knob('mock-recording-interrupted') === 'fail') throw 'The capture files are unreadable'
		const [recording] = interrupted.splice(index, 1)
		const startedAt = new Date(recording.startedAt)
		const session: MockSession = {
			sessionId: recording.sessionId,
			startedAt,
			stem: recording.name ?? `${stamp(startedAt, '-')} ${pad(startedAt.getHours())}-${pad(startedAt.getMinutes())}-${pad(startedAt.getSeconds())}`,
			sources: recording.sources,
			scenario: '',
			tick: 0,
			timer: 0,
			lost: new Set(),
			hadSignal: new Set(recording.sources.map((source) => source.role)),
			paused: false,
			pausedAt: 0,
		}
		emitMockEvent('record_processing', { sessionId: session.sessionId, stage: 'finalizing' })
		setTimeout(() => emitFinish(session, recording.durationMs, true), 2 * STAGE_MS)
	},

	discard_recording: (args) => {
		const index = interrupted.findIndex((recording) => recording.sessionId === args?.sessionId)
		if (index >= 0) interrupted.splice(index, 1)
		console.info('[mock] discard_recording', args?.sessionId)
	},

	hide_recording_indicator: () => {
		console.info('[mock] hide_recording_indicator')
	},
}
