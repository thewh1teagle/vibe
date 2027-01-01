import { useEffect, useRef } from 'react'
import { IS_MAC } from '~/components/shortcut-recorder'

/** Shortcuts that work while Vibe is in front; each is Cmd on macOS and Ctrl elsewhere. */
export const APP_SHORTCUTS = {
	find: { key: 'f', code: 'KeyF' },
	new: { key: 'n', code: 'KeyN' },
	open: { key: 'o', code: 'KeyO' },
	settings: { key: ',', code: 'Comma' },
} as const

export type AppShortcut = keyof typeof APP_SHORTCUTS

/** The `aria-keyshortcuts` value for a control that has a shortcut. */
export function ariaShortcut(name: AppShortcut) {
	return `${IS_MAC ? 'Meta' : 'Control'}+${APP_SHORTCUTS[name].key.toUpperCase()}`
}

/** On a non-Latin layout the key types another letter, so there its position decides. */
export function matchesShortcut(event: KeyboardEvent, name: AppShortcut, mac = IS_MAC) {
	// Ctrl on macOS moves the caret in text fields, so only the platform's own modifier counts.
	const primary = mac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey
	if (!primary || event.shiftKey || event.altKey) return false
	const { key, code } = APP_SHORTCUTS[name]
	return event.key.toLowerCase() === key || (event.code === code && !/^[\x20-\x7e]$/.test(event.key))
}

export function isTextField(target: EventTarget | null) {
	return target instanceof HTMLElement && (target.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName))
}

/** True while a dialog, popover or menu is open: the keyboard belongs to it. */
export function isOverlayOpen() {
	return document.querySelector('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]') !== null
}

interface AppShortcutOptions {
	enabled?: boolean
	/** Also answer while the caret is in a text field. */
	whileTyping?: boolean
}

export function useAppShortcut(name: AppShortcut, run: () => void, { enabled = true, whileTyping = false }: AppShortcutOptions = {}) {
	const latest = useRef(run)
	useEffect(() => {
		latest.current = run
	}, [run])

	useEffect(() => {
		if (!enabled) return
		function onKeyDown(event: KeyboardEvent) {
			if (event.defaultPrevented || !matchesShortcut(event, name) || isOverlayOpen()) return
			if (!whileTyping && isTextField(event.target)) return
			event.preventDefault()
			if (!event.repeat) latest.current()
		}
		window.addEventListener('keydown', onKeyDown)
		return () => window.removeEventListener('keydown', onKeyDown)
	}, [enabled, name, whileTyping])
}
