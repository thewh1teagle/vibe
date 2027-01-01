// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { bundledCatalog } from '~/lib/model-catalog-source'
import type { FasterModel } from '../hooks/use-faster-model'
import FasterModelHint from './faster-model-hint'

const session = vi.hoisted(() => ({ fasterModel: null as FasterModel | null }))
vi.mock('../session', () => ({ useSession: () => session }))

const model = bundledCatalog.models.find(({ id }) => id === 'parakeet-tdt-0.6b-v3') as FasterModel['model']
const hint = (changes: Partial<FasterModel> = {}): FasterModel => ({
	model,
	installed: false,
	progress: null,
	ready: false,
	busy: false,
	markShown: vi.fn(),
	accept: vi.fn(async () => undefined),
	cancelDownload: vi.fn(),
	dismiss: vi.fn(),
	startOver: null,
	...changes,
})
const show = (next: FasterModel | null) => {
	session.fasterModel = next
	return <FasterModelHint />
}
const buttons = () => screen.queryAllByRole('button').map((button) => button.getAttribute('aria-label') ?? button.textContent)

beforeEach(() => void vi.spyOn(document, 'hasFocus').mockReturnValue(true))
afterEach(() => {
	cleanup()
	vi.restoreAllMocks()
})

it('is announced, and offers a download with its size or a switch', () => {
	const { rerender } = render(show(null))
	const region = screen.getByRole('status')
	expect(region.childElementCount).toBe(0)
	rerender(show(hint()))
	expect(screen.getByRole('status')).toBe(region)
	expect(region.textContent).toContain('Parakeet')
	expect(region.textContent).toContain('485 MB')
	expect(buttons()).toEqual(['Install', 'Dismiss'])
	rerender(show(hint({ installed: true })))
	expect(region.textContent).not.toContain('MB')
	expect(buttons()).toEqual(['Use', 'Dismiss'])
})

it('counts as shown only in front of the user', () => {
	vi.spyOn(document, 'hasFocus').mockReturnValue(false)
	const away = hint()
	render(show(away))
	expect(away.markShown).not.toHaveBeenCalled()
	vi.spyOn(document, 'hasFocus').mockReturnValue(true)
	fireEvent.focus(window)
	expect(away.markShown).toHaveBeenCalledOnce()
})

it('keeps the keyboard in the card when its buttons change', () => {
	const { rerender } = render(show(hint()))
	screen.getByText('Install').focus()
	rerender(show(hint({ progress: 40 })))
	expect(buttons()).toEqual(['Cancel'])
	expect(screen.getByRole('status').contains(document.activeElement)).toBe(true)
	rerender(show(hint({ installed: true, ready: true, startOver: vi.fn() })))
	expect(buttons()).toEqual(['Start this file over', 'Dismiss'])
	expect(screen.getByRole('status').contains(document.activeElement)).toBe(true)
})
