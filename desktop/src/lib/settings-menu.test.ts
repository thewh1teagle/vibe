// @vitest-environment jsdom

import { invoke } from '@tauri-apps/api/core'
import { act, cleanup, renderHook, waitFor } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import { useSettingsMenu } from './settings-menu'

const listeners = vi.hoisted(() => new Map<string, () => void>())

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
	listen: vi.fn(async (event: string, handler: () => void) => {
		listeners.set(event, handler)
		return () => listeners.delete(event)
	}),
}))

afterEach(cleanup)

it('opens the settings from the menu item, which is enabled only while they can be shown', async () => {
	const opened = vi.fn()
	window.addEventListener('vibe:open-settings', opened)
	const { unmount } = renderHook(() => useSettingsMenu('en-US'))
	expect(invoke).toHaveBeenLastCalledWith('set_settings_menu', { label: 'Settings', enabled: true })

	await waitFor(() => expect(listeners.has('open-settings')).toBe(true))
	act(() => listeners.get('open-settings')?.())
	expect(opened).toHaveBeenCalledTimes(1)

	unmount()
	expect(invoke).toHaveBeenLastCalledWith('set_settings_menu', { label: 'Settings', enabled: false })
	await waitFor(() => expect(listeners.has('open-settings')).toBe(false))
	window.removeEventListener('vibe:open-settings', opened)
})
