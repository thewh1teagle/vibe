import { describe, expect, it } from 'vitest'
import { serializeTranscriptExport } from './transcript-export'
import { asText, mergeSpeakers, speakerName, type Segment } from './transcript'

const segments: Segment[] = [
	{ start: 0, stop: 100, text: 'Hi', speaker: 0 },
	{ start: 100, stop: 200, text: 'Hello', speaker: 1 },
]

describe('speakerName', () => {
	it('prefers the chosen name and falls back to a numbered label', () => {
		expect(speakerName(0, 'Speaker', { 0: 'Jim' })).toBe('Jim')
		expect(speakerName(1, 'Speaker', { 0: 'Jim' })).toBe('Speaker 2')
		expect(speakerName(0, 'Speaker', { 0: '   ' })).toBe('Speaker 1')
		expect(speakerName(0, 'Sprecher')).toBe('Sprecher 1')
	})

	it('reaches the plain-text serializer', () => {
		expect(asText(segments, 'Speaker', { 1: 'Susan' })).toBe('[Speaker 1] Hi\n[Susan] Hello\n')
	})
})

describe('mergeSpeakers', () => {
	const words = [{ start: 200, stop: 290, text: ' Edited' }]
	const talk: Segment[] = [...segments, { start: 200, stop: 300, text: 'Edited', speaker: 2, words }, { start: 300, stop: 400, text: 'Nobody' }]

	it('moves every line of one speaker and nothing else', () => {
		const merged = mergeSpeakers(talk, { 0: 'Jim', 1: 'Susan', 2: 'Jimmy' }, 2, 0)
		expect(merged.segments).toEqual([talk[0], talk[1], { ...talk[2], speaker: 0 }, talk[3]])
		expect(merged.segments[0]).toBe(talk[0])
		expect(merged.segments[3]).toBe(talk[3])
		expect(merged.speakerNames).toEqual({ 0: 'Jim', 1: 'Susan' })
		expect(talk[2].speaker).toBe(2)
	})

	it('keeps the only name the two had', () => {
		expect(mergeSpeakers(talk, { 2: ' Jim ' }, 2, 0).speakerNames).toEqual({ 0: 'Jim' })
		expect(mergeSpeakers(talk, { 0: ' ', 2: 'Jim' }, 2, 0).speakerNames).toEqual({ 0: 'Jim' })
		expect(mergeSpeakers(talk, { 2: '' }, 2, 0).speakerNames).toEqual({})
		expect(mergeSpeakers(talk, undefined, 2, 0).speakerNames).toEqual({})
	})

	it('chains: three become one', () => {
		const first = mergeSpeakers(talk, { 2: 'Jim' }, 2, 1)
		const { segments: lines, speakerNames } = mergeSpeakers(first.segments, first.speakerNames, 1, 0)
		expect(lines.map((line) => line.speaker)).toEqual([0, 0, 0, undefined])
		expect(speakerNames).toEqual({ 0: 'Jim' })
	})

	it('leaves no trace of the merged speaker in any export', () => {
		const { segments: lines, speakerNames } = mergeSpeakers(talk, { 1: 'Susan', 2: 'Sue' }, 2, 1)
		const options = {
			content: 'transcript',
			showTimestamps: true,
			showSpeakers: true,
			speakerLabel: 'Speaker',
			speakerNames,
			direction: 'ltr',
			title: 'Talk',
		} as const
		for (const format of ['normal', 'srt', 'vtt', 'html', 'md', 'json', 'csv'] as const) {
			const text = serializeTranscriptExport(format, lines, undefined, options)
			expect(text, format).toContain('Susan')
			expect(text, format).toContain('Edited')
			expect(text, format).not.toMatch(/Sue\b|Speaker 3/)
		}
		expect(asText(lines, 'Speaker', speakerNames)).toBe('[Speaker 1] Hi\n[Susan] Hello\n[Susan] Edited\nNobody\n')
	})
})
