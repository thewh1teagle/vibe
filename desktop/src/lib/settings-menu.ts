import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useEffect } from 'react'
import { openSettingsSection } from '~/lib/app'
import { m } from '~/paraglide/messages.js'

/**
 * Drives the Settings item in the window's menu bar (Windows and Linux; a no-op on macOS).
 *
 * Used by the layout that renders the settings, so the item is enabled exactly while it can open
 * them. The label travels from here because Rust has no translations.
 */
export function useSettingsMenu(locale: string) {
	useEffect(() => {
		const unlisten = listen('open-settings', () => openSettingsSection(''))
		return () => {
			void unlisten.then((stop) => stop())
		}
	}, [])

	useEffect(() => {
		function update(enabled: boolean) {
			void invoke('set_settings_menu', { label: m.settings(), enabled }).catch((error) => console.error('failed to update the settings menu:', error))
		}
		update(true)
		return () => update(false)
	}, [locale])
}
