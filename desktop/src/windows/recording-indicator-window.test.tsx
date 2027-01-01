// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { RecorderListeners, SourceStatus } from '~/lib/recorder'
import { m } from '~/paraglide/messages.js'
import { pauseRecording, resumeRecording } from '~/lib/recorder'
import { localStorageKey } from '~/paraglide/runtime.js'
import RecordingIndicatorWindow from './recording-indicator-window'

const recorder = vi.hoisted(() => ({ listeners: {} as RecorderListeners }))

vi.mock('~/lib/recorder', async (original) => ({
	...(await original<typeof import('~/lib/recorder')>()),
	recordingState: vi.fn(async () => ({ state: 'idle' })),
	stopRecording: vi.fn(async () => undefined),
	pauseRecording: vi.fn(async () => ({ state: 'recording', sessionId: 's1', paused: true, elapsedMs: 1000 })),
	resumeRecording: vi.fn(async () => ({ state: 'recording', sessionId: 's1', paused: false, elapsedMs: 1000 })),
	hideRecordingIndicator: vi.fn(async () => undefined),
	listenRecorder: (listeners: RecorderListeners) => {
		recorder.listeners = listeners
		return () => undefined
	},
}))

const source = (role: 'mic' | 'system', state: SourceStatus['state']): SourceStatus => ({ role, name: role, state, level: 0.5 })

async function show(sources: SourceStatus[]) {
	const view = render(<RecordingIndicatorWindow />)
	await waitFor(() => expect(recorder.listeners.onStatus).toBeDefined())
	act(() => recorder.listeners.onStatus?.({ sessionId: 's1', elapsedMs: 1000, sources }))
	return view
}

const classes = (element: Element | null) => (element?.getAttribute('class') ?? '').split(/\s+/)

describe('recording indicator', () => {
	beforeEach(() => {
		recorder.listeners = {}
		localStorage.clear()
	})
	afterEach(cleanup)

	it('never writes the app locale: it is shared by every window', async () => {
		localStorage.setItem(localStorageKey, 'de-DE')
		await show([source('mic', 'live')])
		expect(localStorage.getItem(localStorageKey)).toBe('de-DE')
	})

	it('keeps the clock, Pause, Stop and X at full size and last, and lets the sources give way', async () => {
		await show([source('mic', 'live'), source('system', 'failed')])
		const pill = screen.getByRole('status')
		expect(classes(pill)).toEqual(expect.arrayContaining(['w-full', 'min-w-0', 'overflow-hidden']))
		// No forced direction: Stop and X sit at the end side of the language.
		expect(pill.getAttribute('dir')).toBeNull()

		const buttons = screen.getAllByRole('button')
		expect(buttons).toHaveLength(3)
		for (const button of buttons) expect(classes(button)).toContain('shrink-0')
		expect(classes(screen.getByRole('timer'))).toContain('shrink-0')
		// Pause, Stop and X are the last things in the pill, after the clock.
		const parts = Array.from(pill.children)
		expect(parts.indexOf(screen.getByRole('timer'))).toBeLessThan(parts.indexOf(buttons[0]))
		expect(parts.slice(parts.indexOf(buttons[0]), parts.indexOf(buttons[0]) + 3)).toEqual(buttons)

		const sources = pill.querySelector('[data-part="sources"]')
		expect(classes(sources)).toEqual(expect.arrayContaining(['min-w-0', 'flex-1', 'overflow-hidden']))
		for (const block of Array.from(pill.querySelectorAll('[data-source]'))) expect(classes(block)).toContain('min-w-0')
	})

	it('puts a word only next to a source that failed, and that word truncates', async () => {
		await show([source('mic', 'live'), source('system', 'failed')])
		const failed = document.querySelector('[data-source="system"] small')
		expect(failed?.textContent).toBe(m.recordingIndicatorFailed())
		expect(classes(failed)).toEqual(expect.arrayContaining(['truncate', 'min-w-0']))
		expect(document.querySelector('[data-source="mic"] small')).toBeNull()
		// The amber ring stays for a certain failure.
		expect(classes(screen.getByRole('status'))).toContain('ring-amber-400/45')
	})

	it('says Paused instead of showing meters, with the clock standing still', async () => {
		await show([source('mic', 'live'), source('system', 'live')])
		fireEvent.click(screen.getByRole('button', { name: m.recordingPause() }))
		await waitFor(() => expect(screen.getByRole('status').getAttribute('aria-label')).toBe(m.recordingPaused()))
		expect(pauseRecording).toHaveBeenCalledTimes(1)
		expect(document.querySelector('[data-source]')).toBeNull()
		// The microphone is still open, and the tooltip says so.
		expect(screen.getByText(m.recordingPaused()).getAttribute('title')).toBe(m.recordingPausedMicrophoneInfo())
		await waitFor(() => expect(screen.getByRole('timer').textContent).toBe('00:01'))
		await new Promise((resolve) => setTimeout(resolve, 1300))
		expect(screen.getByRole('timer').textContent).toBe('00:01')
		fireEvent.click(screen.getByRole('button', { name: m.recordingResume() }))
		await waitFor(() => expect(resumeRecording).toHaveBeenCalledTimes(1))
	})

	it('follows the recorder when it was paused from the other window', async () => {
		await show([source('mic', 'live')])
		act(() => recorder.listeners.onStatus?.({ sessionId: 's1', elapsedMs: 1000, paused: true, sources: [source('mic', 'live')] }))
		expect(screen.getByRole('button', { name: m.recordingResume() })).toBeDefined()
		act(() => recorder.listeners.onStatus?.({ sessionId: 's1', elapsedMs: 1100, paused: false, sources: [source('mic', 'live')] }))
		expect(screen.getByRole('button', { name: m.recordingPause() })).toBeDefined()
	})

	it('says how long it has been paused, to remind of a forgotten pause', async () => {
		await show([source('mic', 'live')])
		const pausedFor = () => document.querySelector('[data-part="paused-for"]')?.textContent
		expect(pausedFor()).toBeUndefined()
		act(() => recorder.listeners.onStatus?.({ sessionId: 's1', elapsedMs: 1000, paused: true, pausedMs: 754_000, sources: [source('mic', 'live')] }))
		expect(pausedFor()).toBe('12:34')
		await waitFor(() => expect(screen.getByRole('timer').textContent).toBe('00:01'))
		act(() => recorder.listeners.onStatus?.({ sessionId: 's1', elapsedMs: 1100, paused: false, sources: [source('mic', 'live')] }))
		expect(pausedFor()).toBeUndefined()
	})

	it('shows system audio with nothing playing as a dimmed meter, without a sentence', async () => {
		await show([source('mic', 'live'), source('system', 'no_data')])
		const system = document.querySelector('[data-source="system"]')
		expect(system?.querySelector('small')).toBeNull()
		expect(classes(system?.querySelector('[dir="ltr"]') ?? null)).toContain('opacity-45')
		// Still said, for a tooltip and a screen reader.
		expect(system?.getAttribute('title')).toBe(`${m.systemAudio()}: ${m.recordingIndicatorWaiting()}`)
		expect(classes(screen.getByRole('status'))).not.toContain('ring-amber-400/45')
	})
})
