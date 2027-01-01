// @vitest-environment jsdom

import { invoke } from '@tauri-apps/api/core'
import { act, cleanup, fireEvent, renderHook, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { type AltTap, nextAltTap, useSettingsMenu } from './settings-menu'

const mocks = vi.hoisted(() => ({ listeners: new Map<string, () => void>(), platform: 'windows' }))

vi.mock('@tauri-apps/plugin-os', () => ({ platform: () => mocks.platform }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
	listen: vi.fn(async (event: string, handler: () => void) => {
		mocks.listeners.set(event, handler)
		return () => mocks.listeners.delete(event)
	}),
}))

const alt = { key: 'Alt', code: 'AltLeft' }
const down = (init: object) => ({ type: 'keydown', ...init })
const up = (init: object) => ({ type: 'keyup', ...init })

describe('nextAltTap', () => {
	const shift = { key: 'Shift', code: 'ShiftLeft' }
	const altGr = { key: 'AltGraph', code: 'AltRight', ctrlKey: true }
	const cases: [string, { type: string }[], boolean][] = [
		['Alt alone', [down(alt), up(alt)], true],
		['Alt held, then released', [down(alt), down({ ...alt, repeat: true }), up(alt)], true],
		['two taps', [down(alt), up(alt), down(alt), up(alt)], true],
		['Alt+Tab, released elsewhere', [down(alt), { type: 'blur' }], false],
		['Alt+Tab back while Alt is held', [down(alt), { type: 'blur' }, down({ ...alt, repeat: true }), up(alt)], false],
		['Alt+F4', [down(alt), down({ key: 'F4', code: 'F4' }), up(alt)], false],
		['Alt then Shift, Shift released first', [down(alt), down(shift), up(shift), up(alt)], false],
		['Alt then Shift, Alt released first', [down(alt), down(shift), up({ ...alt, shiftKey: true })], false],
		['Shift then Alt', [down(shift), down({ ...alt, shiftKey: true }), up(shift), up(alt)], false],
		['a swallowed Shift that is still held', [down(alt), up({ ...alt, shiftKey: true })], false],
		['AltGr', [down({ key: 'Control', code: 'ControlLeft' }), down(altGr), up(altGr)], false],
		['right Alt', [down({ key: 'Alt', code: 'AltRight' }), up({ key: 'Alt', code: 'AltRight' })], false],
		['Ctrl+Alt', [down({ ...alt, ctrlKey: true }), up({ ...alt, ctrlKey: true })], false],
		['an Alt code', [down(alt), down({ key: '1', code: 'Numpad1' }), up({ key: '1', code: 'Numpad1' }), up(alt)], false],
		['Alt+Space taken by a global shortcut', [down(alt), up({ key: ' ', code: 'Space' }), up(alt)], false],
		['fast typing across Alt', [down({ key: 'a', code: 'KeyA' }), down(alt), up({ key: 'a', code: 'KeyA' }), up(alt)], false],
		['Alt+click', [down(alt), { type: 'pointerdown' }, up(alt)], false],
		['Alt+scroll', [down(alt), { type: 'wheel' }, up(alt)], false],
	]
	it.each(cases)('%s', (_name, events, tapped) => {
		expect(events.reduce<AltTap>(nextAltTap, 'idle') === 'tapped').toBe(tapped)
	})
})

describe('useSettingsMenu', () => {
	const opened = vi.fn()
	const menuShown = () => vi.mocked(invoke).mock.calls.filter(([command]) => command === 'show_alt_menu').length
	const tapAlt = () => {
		fireEvent.keyDown(document.body, alt)
		fireEvent.keyUp(document.body, alt)
	}

	beforeEach(() => {
		vi.clearAllMocks()
		mocks.platform = 'windows'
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

	it('shows the Alt menu on Windows only, and not behind a dialog', () => {
		const { unmount } = renderHook(() => useSettingsMenu(true, 'en-US'))
		tapAlt()
		expect(menuShown()).toBe(1)
		document.body.style.pointerEvents = 'none'
		tapAlt()
		expect(menuShown()).toBe(1)
		document.body.style.pointerEvents = ''
		unmount()

		mocks.platform = 'linux'
		renderHook(() => useSettingsMenu(true, 'en-US'))
		tapAlt()
		expect(menuShown()).toBe(1)
	})
})
