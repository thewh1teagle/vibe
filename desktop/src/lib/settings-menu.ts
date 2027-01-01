import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { platform } from '@tauri-apps/plugin-os'
import { useEffect } from 'react'
import { openSettingsSection } from '~/lib/app'
import { m } from '~/paraglide/messages.js'

/** `down`: Alt is held and nothing else has happened since. `tapped`: it was released like that. */
export type AltTap = 'idle' | 'down' | 'tapped'

type AltEvent = Pick<KeyboardEvent, 'type'> & Partial<Pick<KeyboardEvent, 'key' | 'code' | 'repeat' | 'ctrlKey' | 'shiftKey' | 'metaKey'>>

/**
 * Follows the keyboard and mouse to tell a tap on Alt from every other use of the key. Any other key
 * (pressed or released), click, scroll or loss of focus in between ends it: Alt+Tab, Alt+F4,
 * Alt+Shift, Alt codes, Alt+click. Left Alt only, since the right one is AltGr on many layouts.
 */
export function nextAltTap(state: AltTap, event: AltEvent): AltTap {
	const altAlone = event.key === 'Alt' && event.code === 'AltLeft' && !event.ctrlKey && !event.shiftKey && !event.metaKey
	if (!altAlone) return 'idle'
	// A repeat without a start is an Alt that was pressed in another window.
	if (event.type === 'keydown') return event.repeat ? state : 'down'
	return event.type === 'keyup' && state === 'down' ? 'tapped' : 'idle'
}

/** True while the page is behind a dialog or a menu (Radix marks the body), so the sidebar could not be clicked either. */
function isPageBlocked() {
	return document.body.style.pointerEvents === 'none'
}

const ALT_EVENTS = ['keydown', 'keyup', 'pointerdown', 'wheel', 'blur'] as const

/**
 * Settings in the native menu: the application menu on macOS, a tap on Alt on Windows. Ctrl/Cmd+comma
 * in the page is `useAppShortcut('settings')`. `available` is whether the current page can show them.
 */
export function useSettingsMenu(available: boolean, locale: string) {
	useEffect(() => {
		// The label travels from here because Rust has no translations.
		void invoke('set_settings_menu', { label: m.settings(), enabled: available }).catch((error) =>
			console.error('failed to update the settings menu:', error),
		)
	}, [available, locale])

	useEffect(() => {
		if (!available) return
		const unlisten = listen('open-settings', () => {
			if (!isPageBlocked()) openSettingsSection('')
		})
		return () => {
			void unlisten.then((stop) => stop())
		}
	}, [available])

	useEffect(() => {
		if (!available || platform() !== 'windows') return
		let state: AltTap = 'idle'
		function onEvent(event: Event) {
			state = nextAltTap(state, event)
			if (state !== 'tapped' || isPageBlocked()) return
			event.preventDefault()
			void invoke('show_alt_menu').catch((error) => console.error('failed to show the menu:', error))
		}
		// Capturing, so a handler that stops a key cannot make Alt look alone.
		for (const type of ALT_EVENTS) window.addEventListener(type, onEvent, { capture: true, passive: type === 'wheel' })
		return () => {
			for (const type of ALT_EVENTS) window.removeEventListener(type, onEvent, true)
		}
	}, [available])
}
