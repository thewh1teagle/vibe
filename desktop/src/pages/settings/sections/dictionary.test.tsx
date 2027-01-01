// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useState } from 'react'
import { afterEach, expect, it } from 'vitest'
import { TooltipProvider } from '~/components/ui/tooltip'
import type { DictionaryEntry } from '~/lib/dictionary'
import { m } from '~/paraglide/messages.js'
import { DictionarySection } from './dictionary'
import type { SettingsViewModel } from './shared'

let saved: DictionaryEntry[] = []

function Harness() {
	const [dictionary, setDictionary] = useState(saved)
	saved = dictionary
	return (
		<TooltipProvider>
			<DictionarySection vm={{ preference: { dictionary, setDictionary } } as unknown as SettingsViewModel} />
		</TooltipProvider>
	)
}

afterEach(cleanup)

/** The field of a row; row 0 is the one that adds. */
const from = (row: number) => screen.getAllByLabelText(m.dictionaryFrom())[row]

it('keeps one entry for the same words, whether added or edited', () => {
	saved = [
		{ from: 'jon', to: 'John' },
		{ from: 'ana', to: 'Anna' },
		{ from: 'cooper', to: 'Cooper' },
	]
	render(<Harness />)
	fireEvent.change(from(3), { target: { value: 'JON' } })
	fireEvent.blur(from(3))
	expect(saved).toEqual([
		{ from: 'ana', to: 'Anna' },
		{ from: 'JON', to: 'Cooper' },
	])

	fireEvent.change(from(0), { target: { value: 'Ana' } })
	fireEvent.change(screen.getAllByLabelText(m.dictionaryTo())[0], { target: { value: 'Hannah' } })
	fireEvent.submit(from(0).closest('form') as HTMLFormElement)
	expect(saved).toEqual([
		{ from: 'Ana', to: 'Hannah' },
		{ from: 'JON', to: 'Cooper' },
	])
})
