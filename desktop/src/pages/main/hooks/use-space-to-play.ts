import { useEffect } from 'react'
import { isOverlayOpen, isTextField } from '~/lib/app-shortcut'
import { PLAYER_TOGGLE_EVENT } from '../components/player-bar'

const CONTROLS = 'button, a[href], summary, [role="button"], [role="switch"]'

/**
 * Spacebar plays and pauses while reading. It stays with text fields, with open dialogs and menus,
 * and with a control reached by keyboard. Focus left behind by the mouse does not count, so clicking
 * "play from here" and then pressing Space still pauses.
 */
export function useSpaceToPlay() {
	useEffect(() => {
		// Whether the mouse, rather than the keyboard, moved the focus last.
		// The click that opened this transcript came before the listeners below, so its leftover focus is read here.
		const focused = document.activeElement?.closest(CONTROLS)
		let pointerLed = Boolean(focused && !focused.matches(':focus-visible'))

		function onPointerDown() {
			pointerLed = true
		}
		function onKeyDown(event: KeyboardEvent) {
			if (event.key === 'Tab') pointerLed = false
			if (event.key !== ' ' && event.code !== 'Space') return
			if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return
			if (isTextField(event.target) || isOverlayOpen()) return
			if (!pointerLed && event.target instanceof Element && event.target.closest(CONTROLS)) return
			event.preventDefault()
			window.dispatchEvent(new CustomEvent(PLAYER_TOGGLE_EVENT))
		}
		window.addEventListener('pointerdown', onPointerDown, true)
		window.addEventListener('keydown', onKeyDown)
		return () => {
			window.removeEventListener('pointerdown', onPointerDown, true)
			window.removeEventListener('keydown', onKeyDown)
		}
	}, [])
}
