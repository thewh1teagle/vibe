// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { PLAYER_TOGGLE_EVENT } from '../components/player-bar'
import { useSpaceToPlay } from './use-space-to-play'

vi.mock('../components/player-bar', () => ({ PLAYER_TOGGLE_EVENT: 'test:toggle' }))

const toggle = vi.fn()

function Harness({ dialog = false }: { dialog?: boolean }) {
	useSpaceToPlay()
	return (
		<>
			<button>play from here</button>
			<button role="switch" />
			<textarea />
			<span role="textbox" tabIndex={0}>
				line
			</span>
			{dialog && <div role="dialog" aria-label="settings" tabIndex={-1} />}
		</>
	)
}

/** Returns false when the key was taken from the element, which stops a button's own click. */
const space = (target: Element) => fireEvent.keyDown(target, { key: ' ', code: 'Space' })

beforeEach(() => {
	toggle.mockClear()
	window.addEventListener(PLAYER_TOGGLE_EVENT, toggle)
})
afterEach(() => {
	cleanup()
	window.removeEventListener(PLAYER_TOGGLE_EVENT, toggle)
})

it('plays from the page and from a transcript line', () => {
	render(<Harness />)
	expect(space(document.body)).toBe(false)
	expect(space(screen.getByText('line'))).toBe(false)
	expect(toggle).toHaveBeenCalledTimes(2)
})

it('leaves Space to buttons, switches and text fields', () => {
	render(<Harness />)
	expect(space(screen.getByRole('button'))).toBe(true)
	expect(space(screen.getByRole('switch'))).toBe(true)
	expect(space(document.querySelector('textarea')!)).toBe(true)
	expect(toggle).not.toHaveBeenCalled()
})

it('still plays after a button was only clicked, until Tab moves the focus', () => {
	render(<Harness />)
	const button = screen.getByRole('button')
	fireEvent.pointerDown(button)
	expect(space(button)).toBe(false)
	expect(toggle).toHaveBeenCalledTimes(1)
	fireEvent.keyDown(button, { key: 'Tab' })
	expect(space(button)).toBe(true)
	expect(toggle).toHaveBeenCalledTimes(1)
})

it('plays when the transcript was opened by a click that left focus on its button', () => {
	const opener = document.body.appendChild(document.createElement('button'))
	const keyboardLed = vi.spyOn(opener, 'matches').mockReturnValue(false)
	opener.focus()
	const { unmount } = render(<Harness />)
	expect(space(opener)).toBe(false)
	expect(toggle).toHaveBeenCalledTimes(1)
	unmount()
	keyboardLed.mockReturnValue(true)
	render(<Harness />)
	expect(space(opener)).toBe(true)
	expect(toggle).toHaveBeenCalledTimes(1)
	opener.remove()
})

it('does nothing while a dialog is open, even for a clicked button in it', () => {
	render(<Harness dialog />)
	fireEvent.pointerDown(screen.getByRole('switch'))
	expect(space(screen.getByRole('switch'))).toBe(true)
	expect(space(document.body)).toBe(true)
	expect(toggle).not.toHaveBeenCalled()
})
