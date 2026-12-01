import { describe, expect, it } from 'vitest'
import { isWarning, sourceNote } from '~/components/recording-meter'
import { durationLabel, finishSummary, formatElapsed, interruptedTitle, startedNotification, warningNotification } from './recording-messages'
import { saveRecordingProject } from './recording-save'

describe('warning notifications', () => {
	it('stays silent for no_signal on anything but the microphone', () => {
		expect(warningNotification({ role: 'system', kind: 'no_signal', message: '' }, ['mic'])).toBeNull()
		expect(warningNotification({ role: null, kind: 'no_signal', message: '' }, [])).toBeNull()
	})

	it('tells the microphone case from a lost device', () => {
		expect(warningNotification({ role: 'mic', kind: 'no_signal', message: '' }, ['system'])).toEqual({
			title: 'The microphone is not being recorded',
			body: "No signal is coming from it. Check that it isn't muted.",
		})
		expect(warningNotification({ role: 'system', kind: 'device_lost', message: '' }, ['mic'])).toEqual({
			title: 'System audio is not being recorded',
			body: 'The device was disconnected. The microphone is still recording.',
		})
		expect(warningNotification({ role: 'mic', kind: 'stream_error', message: '' }, ['system'])?.body).toBe(
			'The device stopped sending audio. System audio is still recording.',
		)
	})

	it('does not promise another source when there is none', () => {
		expect(warningNotification({ role: 'mic', kind: 'device_lost', message: '' }, [])?.body).toBe('The device was disconnected.')
	})
})

describe('source notes', () => {
	it('shows silent system audio as waiting, not as a warning', () => {
		expect(sourceNote('system', { state: 'quiet' })).toBe('waiting')
		expect(sourceNote('system', { state: 'no_data' })).toBe('waiting')
		expect(isWarning(sourceNote('system', { state: 'no_data' }))).toBe(false)
	})

	it('gives a quiet microphone no label at all: its meter says it', () => {
		expect(sourceNote('mic', { state: 'quiet' })).toBeNull()
		expect(sourceNote('mic', { state: 'no_data' })).toBeNull()
		expect(sourceNote('mic', { state: 'live' })).toBeNull()
	})

	it('warns only on a certain failure', () => {
		expect(sourceNote('mic', { state: 'quiet', problem: 'no_signal' })).toBe('no_signal')
		expect(sourceNote('system', { state: 'failed' })).toBe('failed')
		expect(sourceNote('system', { state: 'live', problem: 'failed' })).toBe('failed')
		expect(isWarning('failed')).toBe(true)
		expect(sourceNote('system', undefined)).toBe('not_selected')
		expect(isWarning('not_selected')).toBe(false)
	})
})

describe('summaries', () => {
	it('names the real sources at the start', () => {
		expect(startedNotification([{ role: 'system', name: 'AirPods Pro' }]).body).toBe('System audio')
	})

	it('summarises the end per source', () => {
		const both = finishSummary(47 * 60_000, [
			{ role: 'mic', name: 'a', durationMs: 1, peak: 1, hadSignal: true },
			{ role: 'system', name: 'b', durationMs: 1, peak: 1, hadSignal: true },
		])
		expect(both.saved).toEqual({ title: 'Recording saved', body: '47 min · Microphone + System audio' })
		expect(both.silent).toEqual([])

		const micEmpty = finishSummary(30_000, [
			{ role: 'mic', name: 'a', durationMs: 1, peak: 0, hadSignal: false },
			{ role: 'system', name: 'b', durationMs: 1, peak: 1, hadSignal: true },
		])
		expect(micEmpty.saved.body).toBe('30 sec · Microphone + System audio')
		expect(micEmpty.silent).toEqual([{ title: 'The microphone captured no sound', body: 'The recording was saved with system audio only.' }])

		const nothing = finishSummary(30_000, [{ role: 'mic', name: 'a', durationMs: 1, peak: 0, hadSignal: false }])
		expect(nothing.silent).toHaveLength(1)
		expect(nothing.silent[0].body).toContain('the recording is silent')
	})

	it('survives a finish without the 3.4 fields', () => {
		expect(finishSummary(undefined, undefined)).toEqual({ saved: { title: 'Recording saved', body: '' }, silent: [] })
	})

	it('formats durations and the clock', () => {
		expect(durationLabel(59_400)).toBe('59 sec')
		expect(durationLabel(90_000)).toBe('2 min')
		expect(formatElapsed(767)).toBe('12:47')
		expect(formatElapsed(3600 + 62)).toBe('1:01:02')
	})

	it('words the interrupted banner by how much was saved', () => {
		const startedAt = new Date(2026, 11, 1, 14, 32).toISOString()
		expect(interruptedTitle(startedAt, 47 * 60_000 + 12_000, 'en-GB')).toBe('The recording from 14:32 was interrupted. 47 minutes were saved.')
		expect(interruptedTitle(startedAt, 61_000, 'en-GB')).toBe('The recording from 14:32 was interrupted. One minute was saved.')
		expect(interruptedTitle(startedAt, 9_000, 'en-GB')).toBe('The recording from 14:32 was interrupted. Less than a minute was saved.')
	})
})

describe('saveRecordingProject', () => {
	const finish = { path: '/data/recordings/s1/Standup.wav', name: 'Standup.wav', startedAt: '2026-12-01T12:32:10.000Z', sessionId: 's1' }
	const preferences = { projectsPath: '/Volumes/Work/Vibe', language: 'en', modelPath: '/models/m.bin' }

	it('dates the project from when the recording started and moves the media in', async () => {
		const calls: Record<string, unknown>[] = []
		const saved = await saveRecordingProject(finish, preferences, async (input) => {
			calls.push(input as unknown as Record<string, unknown>)
			return { recordPath: '/Volumes/Work/Vibe/p/transcript.vibe.json', mediaPath: '/Volumes/Work/Vibe/p/audio.wav' }
		})
		expect(calls).toHaveLength(1)
		expect(calls[0]).toMatchObject({ name: 'Record-Standup', sourcePath: finish.path, moveSourceMedia: true, projectsPath: '/Volumes/Work/Vibe' })
		expect((calls[0].createdAt as Date).toISOString()).toBe('2026-12-01T12:32:10.000Z')
		expect(saved).toMatchObject({ usedDefaultFolder: false, mediaPath: '/Volumes/Work/Vibe/p/audio.wav' })
		expect(saved?.record).toMatchObject({
			name: 'Record-Standup',
			createdAt: '2026-12-01T12:32:10.000Z',
			sourcePath: '/Volumes/Work/Vibe/p/audio.wav',
			segments: [],
		})
	})

	it('falls back to the default folder when the projects folder is unavailable', async () => {
		const folders: (string | null | undefined)[] = []
		const saved = await saveRecordingProject(finish, preferences, async (input) => {
			folders.push(input.projectsPath)
			return input.projectsPath ? null : { recordPath: '/Documents/Vibe/p/transcript.vibe.json', mediaPath: '/Documents/Vibe/p/audio.wav' }
		})
		expect(folders).toEqual(['/Volumes/Work/Vibe', null])
		expect(saved?.usedDefaultFolder).toBe(true)
	})

	it('reports failure when neither folder works, and does not retry the default twice', async () => {
		let attempts = 0
		const save = async () => {
			attempts += 1
			return null
		}
		expect(await saveRecordingProject(finish, preferences, save)).toBeNull()
		expect(attempts).toBe(2)
		attempts = 0
		expect(await saveRecordingProject(finish, { ...preferences, projectsPath: null }, save)).toBeNull()
		expect(attempts).toBe(1)
	})
})
