// @vitest-environment jsdom

import { invoke } from '@tauri-apps/api/core'
import { act, cleanup, renderHook, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { useSettingsMenu } from './settings-menu'

const mocks = vi.hoisted(() => ({ listeners: new Map<string, () => void>(), platform: 'macos' }))

vi.mock('@tauri-apps/plugin-os', () => ({ platform: () => mocks.platform }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
	listen: vi.fn(async (event: string, handler: () => void) => {
		mocks.listeners.set(event, handler)
		return () => mocks.listeners.delete(event)
	}),
}))

const opened = vi.fn()

beforeEach(() => {
	vi.clearAllMocks()
	mocks.platform = 'macos'
	window.addEventListener('vibe:open-settings', opened)
})
afterEach(() => {
	cleanup()
	document.body.style.pointerEvents = ''
	window.removeEventListener('vibe:open-settings', opened)
})

it('opens the settings from the menu, except behind a dialog or on a page without them', async () => {
	const { rerender } = renderHook(({ available }) => useSettingsMenu(available, 'en-US'), { initialProps: { available: true } })
	expect(invoke).toHaveBeenLastCalledWith('set_settings_menu', { label: 'Settings', enabled: true })
	await waitFor(() => expect(mocks.listeners.has('open-settings')).toBe(true))
	act(() => mocks.listeners.get('open-settings')?.())
	expect(opened).toHaveBeenCalledTimes(1)

	document.body.style.pointerEvents = 'none'
	act(() => mocks.listeners.get('open-settings')?.())
	expect(opened).toHaveBeenCalledTimes(1)

	rerender({ available: false })
	expect(invoke).toHaveBeenLastCalledWith('set_settings_menu', { label: 'Settings', enabled: false })
	await waitFor(() => expect(mocks.listeners.has('open-settings')).toBe(false))
})

it('does nothing on other systems, which have no such menu', () => {
	mocks.platform = 'windows'
	renderHook(() => useSettingsMenu(true, 'en-US'))
	expect(invoke).not.toHaveBeenCalled()
	expect(mocks.listeners.size).toBe(0)
})
