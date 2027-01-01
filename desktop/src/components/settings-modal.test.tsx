// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useState } from 'react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import NumberField from '~/components/number-field'
import { TooltipProvider } from '~/components/ui/tooltip'
import { m } from '~/paraglide/messages.js'
import SettingsModal from './settings-modal'

const mocks = vi.hoisted(() => ({ openUrl: vi.fn(), setNumber: vi.fn() }))
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: mocks.openUrl }))
vi.mock('~/pages/settings/view-model', () => ({ viewModel: () => ({ appVersion: 'Vibe', preference: { analyticsEnabled: true } }) }))
vi.mock('~/pages/settings/sections/tuning', () => ({
	TuningSection: () => <NumberField value={5} onChange={mocks.setNumber} min={0} max={99} aria-label="number" />,
}))

function Harness() {
	const [section, setSection] = useState<string | null>(null)
	return (
		<TooltipProvider>
			<button onClick={() => setSection('privacy')}>open</button>
			<button onClick={() => setSection('tuning')}>open tuning</button>
			{section && <SettingsModal visible setVisible={() => setSection(null)} scrollTo={section} />}
		</TooltipProvider>
	)
}

function open(name = 'open') {
	render(<Harness />)
	const button = screen.getByRole('button', { name })
	button.focus()
	fireEvent.click(button)
	return button
}

beforeEach(() => {
	vi.clearAllMocks()
	// jsdom has no layout, which the page's height animation asks about.
	vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }))
})
afterEach(() => {
	cleanup()
	vi.unstubAllGlobals()
})

it('is a named dialog that holds the focus and gives it back when Esc closes it', async () => {
	const button = open()
	const dialog = screen.getByRole('dialog', { name: m.settings() })
	expect(dialog.contains(document.activeElement)).toBe(true)
	fireEvent.keyDown(document.activeElement!, { key: 'Escape' })
	expect(screen.queryByRole('dialog')).toBeNull()
	await vi.waitFor(() => expect(document.activeElement).toBe(button))
})

it('closes from its named close button without a mouse press', () => {
	open()
	fireEvent.click(screen.getByRole('button', { name: m.close() }))
	expect(screen.queryByRole('dialog')).toBeNull()
})

it('runs a row from a click alone, which is all the keyboard sends', () => {
	open()
	fireEvent.click(screen.getByRole('button', { name: m.privacyPolicy() }))
	expect(mocks.openUrl).toHaveBeenCalledTimes(1)
})

it('lets Esc drop a number being typed before it closes Settings', () => {
	open('open tuning')
	const field = screen.getByRole('spinbutton') as HTMLInputElement
	field.focus()
	fireEvent.change(field, { target: { value: '77' } })
	fireEvent.keyDown(field, { key: 'Escape' })
	expect(screen.queryByRole('dialog')).not.toBeNull()
	expect(field.value).toBe('5')
	expect(mocks.setNumber).not.toHaveBeenCalled()
})
