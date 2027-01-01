// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { SpeakerLabel } from './speaker-label'

const onRename = vi.fn()
const onMerge = vi.fn()
const onAssign = vi.fn()

beforeEach(() => {
	vi.clearAllMocks()
	vi.stubGlobal(
		'ResizeObserver',
		class {
			observe() {}
			unobserve() {}
			disconnect() {}
		},
	)
})
afterEach(() => {
	cleanup()
	vi.unstubAllGlobals()
})

function open(props: Partial<React.ComponentProps<typeof SpeakerLabel>> = {}) {
	render(<SpeakerLabel speaker={1} speakers={[0, 1, 2]} speakerNames={{ 0: 'Dana' }} editable {...{ onRename, onMerge, onAssign }} {...props} />)
	fireEvent.click(screen.getAllByRole('button')[0])
}
const disclosure = () => screen.queryByRole('button', { name: 'Merge with another speaker' })
const choices = () => within(screen.getByRole('group', { name: 'Merge with another speaker' })).getAllByRole('button')
const type = (value: string) => fireEvent.change(screen.getByRole('textbox'), { target: { value } })

it('merges into the chosen speaker with the name as typed, without a rename of its own', () => {
	open()
	type('Dan')
	expect(disclosure()?.getAttribute('aria-expanded')).toBe('false')
	fireEvent.click(disclosure()!)
	expect(disclosure()?.getAttribute('aria-expanded')).toBe('true')
	expect(choices().map((choice) => choice.textContent)).toEqual(['Dana', 'Speaker 3'])
	fireEvent.click(choices()[0])
	expect(onMerge.mock.calls).toEqual([[0, 'Dan']])
	expect(onRename).not.toHaveBeenCalled()
	expect(onAssign).not.toHaveBeenCalled()
	expect(screen.queryByRole('dialog')).toBeNull()
})

it('never merges because of an equal name', () => {
	open()
	type('Dana')
	fireEvent.submit(screen.getByRole('textbox'))
	expect(onRename.mock.calls).toEqual([[1, 'Dana']])
	expect(onMerge).not.toHaveBeenCalled()
})

it('offers no merge to a single speaker or to a line without one', () => {
	open({ speakers: [1] })
	expect(screen.getByRole('textbox')).toBeTruthy()
	expect(disclosure()).toBeNull()
	cleanup()
	open({ speaker: undefined, speakerAbove: 1 })
	expect(screen.getByRole('dialog')).toBeTruthy()
	expect(disclosure()).toBeNull()
})

it('throws the typed name away on Escape wherever the focus is', () => {
	open()
	type('Dan')
	disclosure()!.focus()
	fireEvent.keyDown(disclosure()!, { key: 'Escape' })
	expect(screen.queryByRole('dialog')).toBeNull()
	expect(onRename).not.toHaveBeenCalled()
})
