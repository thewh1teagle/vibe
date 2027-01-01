// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import { TooltipProvider } from '~/components/ui/tooltip'
import { m } from '~/paraglide/messages.js'
import type { Job } from '../hooks/use-transcribe-queue'
import type { TranscriptViewOptions } from '../hooks/use-transcript-view'
import { useTranscriptSearch } from '../hooks/use-transcript-search'
import TranscriptToolbar from './transcript-toolbar'

vi.mock('~/providers/preference', () => ({ usePreferenceProvider: () => ({ textAreaDirection: 'ltr', exportOptions: {}, autoExport: {} }) }))
vi.mock('../session', () => ({
	useSession: () => ({ queue: { jobs: [], files: [] }, startNew: vi.fn(), summaries: { pending: {}, drafts: {}, errors: {}, asking: {} } }),
}))
vi.mock('../hooks/use-transcript-export', () => ({ useTranscriptExport: () => ({}) }))
vi.mock('./transcript-export-dialog', () => ({ default: () => null }))

function Toolbar({ job }: { job: Job }) {
	const search = useTranscriptSearch(job.segments, 'original')
	return <TranscriptToolbar job={job} search={search} options={{} as TranscriptViewOptions} tab="transcript" setTab={vi.fn()} />
}

afterEach(() => cleanup())

it('leaves an open line at once on Ctrl+F, so the first letters of the search never land in it', async () => {
	const job = { id: 'a', name: 'Call', status: 'done', segments: [{ start: 0, stop: 1, text: 'Hello' }] } as unknown as Job
	const commit = vi.fn()
	render(
		<TooltipProvider>
			<Toolbar job={job} />
			<textarea aria-label="line" onBlur={commit} />
		</TooltipProvider>,
	)
	const line = screen.getByRole('textbox', { name: 'line' })
	line.focus()
	fireEvent.keyDown(line, { key: 'f', code: 'KeyF', ctrlKey: true })
	expect(commit).toHaveBeenCalledTimes(1)
	expect(document.activeElement).toBe(document.body)

	const search = await waitFor(() => screen.getByRole('textbox', { name: m.searchTranscript() }))
	line.focus()
	fireEvent.keyDown(line, { key: 'f', code: 'KeyF', ctrlKey: true })
	expect(document.activeElement).toBe(search)
})
