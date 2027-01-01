// @vitest-environment jsdom

import { act, cleanup, render, waitFor } from '@testing-library/react'
import type { ComponentProps } from 'react'
import { MemoryRouter } from 'react-router-dom'
import { afterEach, expect, it, vi } from 'vitest'
import Layout, { SIDEBAR_STORAGE_KEY } from '~/components/layout'
import { TooltipProvider } from '~/components/ui/tooltip'
import { UpdaterContext } from '~/providers/updater'
import DictationIndicatorWindow from './dictation-indicator-window'
import RecordingIndicatorWindow from './recording-indicator-window'

// An endless animation makes macOS redraw the window on every frame, so a screen where nothing
// happens may not have one (#1867). `chore e2e animations` checks the same in the real app.

const dictation = vi.hoisted(() => ({ emit: undefined as ((event: { payload: unknown }) => void) | undefined }))

vi.mock('@tauri-apps/api/core', async (original) => ({
	...(await original<typeof import('@tauri-apps/api/core')>()),
	invoke: vi.fn(async () => null),
}))
vi.mock('@tauri-apps/api/event', () => ({
	listen: vi.fn(async (name: string, listener: (event: { payload: unknown }) => void) => {
		if (name === 'dictation-indicator-state') dictation.emit = listener
		return () => undefined
	}),
}))
vi.mock('~/lib/recorder', async (original) => ({
	...(await original<typeof import('~/lib/recorder')>()),
	recordingState: vi.fn(async () => ({ state: 'idle' })),
	listenRecorder: () => () => undefined,
}))
vi.mock('~/components/model-download-prompt', () => ({ default: () => null }))
vi.mock('~/components/update-banner', () => ({ default: () => null }))

/** Tailwind's endless animations, and the ones in globals.css. */
const ENDLESS = /(^|[\s:])(animate-(pulse|spin|ping|bounce)|shimmer-text|aurora-(sheen|orb|slide)|download-sweep)(\s|$)|infinite/
const endless = (root: Element) =>
	Array.from(root.querySelectorAll('[class]'), (element) => element.getAttribute('class') ?? '').filter((name) => ENDLESS.test(name))

afterEach(() => {
	cleanup()
	localStorage.clear()
})

it('the dictation pill animates only during a dictation', async () => {
	const { container } = render(<DictationIndicatorWindow />)
	await waitFor(() => expect(dictation.emit).toBeDefined())
	expect(endless(container)).toEqual([])
	act(() => dictation.emit?.({ payload: { sessionId: 1, status: 'recording' } }))
	expect(endless(container)).toHaveLength(1)
	act(() => dictation.emit?.({ payload: null }))
	expect(endless(container)).toEqual([])
})

it('the recording pill does not animate between recordings', async () => {
	const { container } = render(<RecordingIndicatorWindow />)
	await act(async () => undefined)
	expect(endless(container)).toEqual([])
})

it('a waiting update does not animate for ever', () => {
	localStorage.setItem(SIDEBAR_STORAGE_KEY, 'collapsed')
	const updater = { availableUpdate: true } as ComponentProps<typeof UpdaterContext.Provider>['value']
	const { container } = render(
		<MemoryRouter>
			<UpdaterContext.Provider value={updater}>
				<TooltipProvider>
					<Layout>{null}</Layout>
				</TooltipProvider>
			</UpdaterContext.Provider>
		</MemoryRouter>,
	)
	expect(container.innerHTML).toContain('animate-[pulse')
	expect(endless(container)).toEqual([])
})
