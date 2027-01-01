// @vitest-environment jsdom

import { cleanup, render, screen } from '@testing-library/react'
import type { ComponentProps } from 'react'
import { afterEach, expect, it } from 'vitest'
import { groupSegments } from '~/lib/transcript-grouping'
import type { TranscriptViewOptions } from '../hooks/use-transcript-view'
import TranscriptRow from './transcript-row'

const noop = () => undefined

function show(text: string, props: Partial<ComponentProps<typeof TranscriptRow>> = {}) {
	const [row] = groupSegments([{ start: 0, stop: 100, text, speaker: 0 }], 'original')
	render(
		<TranscriptRow
			row={row}
			query=""
			animate={false}
			editable
			editing={null}
			activeId={-1}
			options={{ textSize: 'md', showTimestamps: true, showSpeakers: true } as TranscriptViewOptions}
			direction="ltr"
			sameSpeaker={false}
			speakerNames={{ 0: 'Dana' }}
			speakers={[0]}
			onStartEdit={noop}
			onCancel={noop}
			onCommit={noop}
			onMove={noop}
			onRenameSpeaker={noop}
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
	show('Second line.', { sameSpeaker: true })
	expect(screen.getByRole('button', { name: 'Dana' }).className).toContain('opacity-0')
	cleanup()
	show('Second line.', { sameSpeaker: true, editable: false })
	expect(screen.queryByText('Dana')).toBeNull()
	cleanup()
	show('First line.', { editable: false })
	expect(screen.getByText('Dana')).toBeTruthy()
})
