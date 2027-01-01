// @vitest-environment jsdom

import { cleanup, render, screen } from '@testing-library/react'
import type { ComponentProps } from 'react'
import { afterEach, expect, it } from 'vitest'
import { m } from '~/paraglide/messages.js'
import { groupSegments } from '~/lib/transcript-grouping'
import type { TranscriptViewOptions } from '../hooks/use-transcript-view'
import TranscriptRow from './transcript-row'

const noop = () => undefined

function show(text: string, { speaker = 0, ...props }: Partial<ComponentProps<typeof TranscriptRow>> & { speaker?: number | null } = {}) {
	const [row] = groupSegments([{ start: 0, stop: 100, text, speaker: speaker ?? undefined }], 'original')
	render(
		<TranscriptRow
			row={row}
			query=""
			match={null}
			animate={false}
			editable
			editing={null}
			activeId={-1}
			options={{ textSize: 'md', showTimestamps: true, showSpeakers: true } as TranscriptViewOptions}
			direction="ltr"
			speakerNames={{ 0: 'Dana' }}
			speakers={[0]}
			onStartEdit={noop}
			onCancel={noop}
			onCommit={noop}
			onMove={noop}
			onRenameSpeaker={noop}
			onMergeSpeakers={noop}
			onAssignSpeaker={noop}
			{...props}
		/>,
	)
}

afterEach(cleanup)

it('gives each line its own direction on the side the transcript reads from', () => {
	show('Hello there.', { direction: 'rtl' })
	const line = screen.getByText('Hello there.').closest('[dir]')
	expect(line?.getAttribute('dir')).toBe('auto')
	expect(line?.className).toContain('text-right')
})

it('names the speaker once, and keeps the tag within reach on the lines that follow', () => {
	show('Second line.', { speakerAbove: 0 })
	expect(screen.getByRole('button', { name: 'Dana' }).className).toContain('opacity-0')
	cleanup()
	show('Second line.', { speakerAbove: 0, editable: false })
	expect(screen.queryByText('Dana')).toBeNull()
	cleanup()
	show('First line.', { editable: false })
	expect(screen.getByText('Dana')).toBeTruthy()
})

it('marks a line without a speaker that follows a named one', () => {
	for (const editable of [true, false]) {
		show('Who said this?', { speaker: null, speakerAbove: 0, editable })
		expect(screen.getByText(`${m.speakerPrefix()} ?`).className).not.toContain('opacity-0')
		cleanup()
	}
	show('Who said this?', { speaker: null, editable: false })
	expect(screen.queryByText(`${m.speakerPrefix()} ?`)).toBeNull()
})
