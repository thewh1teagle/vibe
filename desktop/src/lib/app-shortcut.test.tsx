// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { matchesShortcut, useAppShortcut } from './app-shortcut'

afterEach(() => cleanup())

const press = (init: KeyboardEventInit) => new KeyboardEvent('keydown', init)

describe('matchesShortcut', () => {
	it('takes Cmd on macOS and Ctrl elsewhere, never the other one', () => {
		expect(matchesShortcut(press({ key: 'f', metaKey: true }), 'find', true)).toBe(true)
		expect(matchesShortcut(press({ key: 'f', ctrlKey: true }), 'find', true)).toBe(false)
		expect(matchesShortcut(press({ key: 'f', ctrlKey: true }), 'find', false)).toBe(true)
		expect(matchesShortcut(press({ key: 'f', metaKey: true }), 'find', false)).toBe(false)
	})

	it('leaves combinations with Shift or Alt alone', () => {
		expect(matchesShortcut(press({ key: 'N', ctrlKey: true, shiftKey: true }), 'new', false)).toBe(false)
		expect(matchesShortcut(press({ key: 'n', ctrlKey: true, altKey: true }), 'new', false)).toBe(false)
	})

	it('uses the key position only on non-Latin layouts', () => {
		expect(matchesShortcut(press({ key: 'כ', code: 'KeyF', ctrlKey: true }), 'find', false)).toBe(true)
		expect(matchesShortcut(press({ key: 'ת', code: 'Comma', ctrlKey: true }), 'settings', false)).toBe(true)
		// Dvorak: the physical F key types "u".
		expect(matchesShortcut(press({ key: 'u', code: 'KeyF', ctrlKey: true }), 'find', false)).toBe(false)
	})
})

describe('useAppShortcut', () => {
	function Harness({ run, ...options }: { run: () => void; enabled?: boolean; whileTyping?: boolean }) {
		useAppShortcut('new', run, options)
		return <input />
	}
	// jsdom is not a Mac, so the modifier is Ctrl.
	const combo = (target: Element | Window = window) => fireEvent.keyDown(target, { key: 'n', code: 'KeyN', ctrlKey: true })

	it('runs and takes the key', () => {
		const run = vi.fn()
		render(<Harness run={run} />)
		expect(combo()).toBe(false)
		expect(run).toHaveBeenCalledTimes(1)
	})

	it('stays quiet in a text field unless asked, when disabled, and behind an open dialog or menu', () => {
		const run = vi.fn()
		const { rerender } = render(<Harness run={run} />)
		combo(screen.getByRole('textbox'))
		expect(run).not.toHaveBeenCalled()
		rerender(<Harness run={run} whileTyping />)
		combo(screen.getByRole('textbox'))
		expect(run).toHaveBeenCalledTimes(1)
		rerender(<Harness run={run} enabled={false} />)
		combo()
		rerender(
			<>
				<Harness run={run} />
				<div role="menu" />
			</>,
		)
		combo()
		expect(run).toHaveBeenCalledTimes(1)
	})
})
