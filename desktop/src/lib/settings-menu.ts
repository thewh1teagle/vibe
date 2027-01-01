import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { platform } from '@tauri-apps/plugin-os'
import { useEffect } from 'react'
import { openSettingsSection } from '~/lib/app'
import { m } from '~/paraglide/messages.js'

/** True while the page is behind a dialog or a menu (Radix marks the body), so the sidebar could not be clicked either. */
function isPageBlocked() {
	return document.body.style.pointerEvents === 'none'
}

/** Settings in the macOS application menu. `available` is whether the current page can show them. */
export function useSettingsMenu(available: boolean, locale: string) {
	useEffect(() => {
		if (platform() !== 'macos') return
		// The label travels from here because Rust has no translations.
		void invoke('set_settings_menu', { label: m.settings(), enabled: available }).catch((error) =>
			console.error('failed to update the settings menu:', error),
		)
	}, [available, locale])

	useEffect(() => {
		if (!available || platform() !== 'macos') return
		const unlisten = listen('open-settings', () => {
			if (!isPageBlocked()) openSettingsSection('')
		})
		return () => {
			void unlisten.then((stop) => stop())
		}
	}, [available])
}
