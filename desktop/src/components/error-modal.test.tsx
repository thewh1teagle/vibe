// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { m } from '~/paraglide/messages.js'
import ErrorModal from './error-modal'

const mocks = vi.hoisted(() => ({ ask: vi.fn(), load: vi.fn(), openUrl: vi.fn(), writeText: vi.fn() }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ ask: mocks.ask }))
// Erasing the settings store is the first thing a reset does.
vi.mock('@tauri-apps/plugin-store', () => ({ load: mocks.load }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: async (command: string) => (command === 'get_config_path' ? '/config/app_config.json' : null) }))
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: mocks.openUrl }))
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText: mocks.writeText }))
vi.mock('~/lib/logs', () => ({ collectLogs: async () => 'diagnostics' }))

// A key press on a focused button reaches the page as a click with no mouse events before it.
const activate = (name: string) => act(async () => void fireEvent.click(screen.getByRole('button', { name })))

beforeEach(() => {
	vi.clearAllMocks()
	mocks.load.mockRejectedValue(new Error('no store in tests'))
	localStorage.setItem('kept', 'yes')
	render(<ErrorModal state={{ open: true, log: 'boom' }} setState={vi.fn()} />)
})
afterEach(cleanup)

it('never resets on one click: declining the confirmation erases nothing', async () => {
	mocks.ask.mockResolvedValue(false)
	await activate(m.resetApp())
	expect(mocks.ask).toHaveBeenCalledWith(m.resetAskDialog(), { kind: 'info' })
	expect(mocks.load).not.toHaveBeenCalled()
	expect(localStorage.getItem('kept')).toBe('yes')
})

it('resets once confirmed', async () => {
	vi.spyOn(console, 'error').mockImplementation(() => {})
	mocks.ask.mockResolvedValue(true)
	await activate(m.resetApp())
	expect(mocks.load).toHaveBeenCalledOnce()
	expect(localStorage.getItem('kept')).toBeNull()
})

it('reports and copies from the keyboard', async () => {
	await activate(m.reportIssue())
	expect(mocks.openUrl).toHaveBeenCalledOnce()
	await activate(m.exportCopy())
	expect(mocks.writeText).toHaveBeenCalledWith('boom')
	expect(screen.getByText(m.copied())).toBeTruthy()
})

it('does not say copied when the clipboard refused', async () => {
	vi.spyOn(console, 'error').mockImplementation(() => {})
	mocks.writeText.mockRejectedValueOnce(new Error('denied'))
	await activate(m.exportCopy())
	expect(screen.queryByText(m.copied())).toBeNull()
})
