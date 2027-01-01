// @vitest-environment jsdom

import { act, render, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import { saveTranscript } from '~/lib/transcripts-store'
import HandoffTranscriptSaver from './handoff-transcript-saver'

const state = vi.hoisted(() => ({
	deliver: null as ((event: { payload: unknown }) => void) | null,
	written: new Map<string, string>(),
	failWrite: false,
	preference: {
		saveTranscripts: true,
		projectsPath: '/projects',
		dictionary: [{ from: 'cooper netties', to: 'Kubernetes' }],
		textAreaDirection: 'ltr',
		exportOptions: { theme: 'light', showTimestamps: true, showSpeakers: true },
		autoExport: { enabled: true, formats: ['srt'], destination: 'folder', folder: '/out', replace: false } as Record<string, unknown>,
	},
}))

vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (command: string, args: { src: string; suffix: string }) =>
		command === 'get_path_dst' ? args.src.replace(/\.[^.]+$/, args.suffix) : null,
	),
}))
vi.mock('@tauri-apps/api/event', () => ({
	listen: vi.fn(async (_event: string, handler: (event: { payload: unknown }) => void) => {
		state.deliver = handler
		return () => undefined
	}),
}))
vi.mock('@tauri-apps/api/path', () => ({
	join: async (...parts: string[]) => parts.join('/'),
	dirname: async (path: string) => path.slice(0, path.lastIndexOf('/')),
}))
vi.mock('@tauri-apps/plugin-fs', () => ({
	exists: async (path: string) => state.written.has(path),
	mkdir: async () => undefined,
	writeTextFile: async (path: string, text: string) => {
		if (state.failWrite) throw new Error('disk full')
		state.written.set(path, text)
	},
}))
vi.mock('sonner', () => ({ toast: { error: vi.fn(), success: vi.fn() } }))
vi.mock('~/lib/transcripts-store', () => ({
	notifyTranscriptsChanged: vi.fn(),
	saveTranscript: vi.fn(async () => ({ recordPath: '/projects/p/transcript.vibe.json', mediaPath: '/projects/p/audio.m4a' })),
	transcriptsFolder: async (path: string) => path,
}))
vi.mock('~/providers/preference', () => ({ usePreferenceProvider: () => state.preference }))

const done = { state: 'done', savedPath: '/tmp/phone.m4a', name: 'standup', segments: [{ start: 0, stop: 100, text: 'hello' }] }

async function receive(payload: unknown = done) {
	render(<HandoffTranscriptSaver />)
	await waitFor(() => expect(state.deliver).not.toBeNull())
	act(() => state.deliver?.({ payload }))
}

describe('a phone transcription and auto-export (#1814)', () => {
	beforeEach(() => {
		state.deliver = null
		state.written.clear()
		state.failWrite = false
		state.preference.saveTranscripts = true
		state.preference.autoExport = { enabled: true, formats: ['srt'], destination: 'folder', folder: '/out', replace: false }
		vi.clearAllMocks()
	})

	it('is written to the chosen folder', async () => {
		await receive()
		await waitFor(() => expect(state.written.size).toBe(1))
		const [[path, text]] = [...state.written]
		expect(path).toMatch(/^\/out\/.*standup.*\.srt$/)
		expect(text).toContain('hello')
	})

	it.each([false, true])('keeps two recordings with the same name apart (replace: %s)', async (replace) => {
		state.preference.autoExport.replace = replace
		const phone = { ...done, name: 'Phone recording' }
		await receive({ ...phone, savedPath: '/tmp/phone-2026-01-31-10-20-30.m4a' })
		act(() =>
			state.deliver?.({
				payload: {
					...phone,
					savedPath: 'C:\\Temp\\phone-2026-01-31-11-00-00.m4a',
					segments: [{ start: 0, stop: 100, text: 'second' }],
				},
			}),
		)
		await waitFor(() => expect(state.written.size).toBe(2))
		const files = [...state.written]
		expect(files.map(([path]) => path)).toEqual([
			'/out/Record-Phone recording 2026-01-31-10-20-30.srt',
			'/out/Record-Phone recording 2026-01-31-11-00-00.srt',
		])
		expect(files[0][1]).toContain('hello')
		expect(files[1][1]).toContain('second')
	})

	it('goes next to the audio in its project, not to where the phone upload was staged', async () => {
		state.preference.autoExport.destination = 'beside'
		await receive()
		await waitFor(() => expect([...state.written.keys()]).toEqual(['/projects/p/audio.srt']))
	})

	it('is saved and exported with the dictionary applied', async () => {
		await receive({ ...done, segments: [{ start: 0, stop: 100, text: 'cooper netties' }] })
		await waitFor(() => expect(state.written.size).toBe(1))
		expect([...state.written.values()][0]).toContain('Kubernetes')
		expect(saveTranscript).toHaveBeenCalledWith(expect.objectContaining({ segments: [{ start: 0, stop: 100, text: 'Kubernetes' }] }))
	})

	it('is exported even when transcripts are not saved', async () => {
		state.preference.saveTranscripts = false
		await receive()
		await waitFor(() => expect(state.written.size).toBe(1))
		expect(saveTranscript).not.toHaveBeenCalled()
	})

	it('never lands in the temp folder the audio is staged in', async () => {
		state.preference.saveTranscripts = false
		state.preference.autoExport.destination = 'beside'
		await receive()
		await waitFor(() => expect(state.written.size).toBe(1))
		expect([...state.written.keys()][0]).toMatch(/^\/projects\//)
	})

	it('is exported once when the same recording is announced twice', async () => {
		state.preference.autoExport.destination = 'beside'
		await receive()
		act(() => state.deliver?.({ payload: done }))
		await waitFor(() => expect(state.written.size).toBe(1))
		expect(saveTranscript).toHaveBeenCalledTimes(1)
	})

	it('says when it could not be saved, saves it on a new try, and exports it only once', async () => {
		vi.mocked(saveTranscript).mockResolvedValueOnce(null)
		await receive()
		await waitFor(() => expect(toast.error).toHaveBeenCalledWith(m.transcriptNotSaved(), expect.anything()))
		await waitFor(() => expect(state.written.size).toBe(1))
		state.written.clear()

		const { action } = vi.mocked(toast.error).mock.calls[0][1] as unknown as { action: { onClick: () => void } }
		await act(async () => action.onClick())
		await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(1))
		expect(saveTranscript).toHaveBeenCalledTimes(2)
		expect(state.written.size).toBe(0)
	})

	it('says so when the file cannot be written', async () => {
		state.failWrite = true
		await receive()
		await waitFor(() => expect(toast.error).toHaveBeenCalledTimes(1))
	})

	it('writes nothing while auto-export is off', async () => {
		state.preference.autoExport.enabled = false
		await receive()
		await waitFor(() => expect(toast.success).toHaveBeenCalled())
		expect(state.written.size).toBe(0)
	})
})
