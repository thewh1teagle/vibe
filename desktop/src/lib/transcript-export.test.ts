import { describe, expect, it } from 'vitest'
import { serializeTranscriptExport, type TranscriptExportOptions } from './transcript-export'
import type { Segment } from './transcript'

const segments: Segment[] = [
	{ start: 125, stop: 350, speaker: 0, text: ' Hello <world> & "friends" ' },
	{ start: 360, stop: 725, speaker: 1, text: 'Second --> line' },
]

const options: TranscriptExportOptions = {
	content: 'transcript',
	showTimestamps: true,
	showSpeakers: true,
	speakerLabel: 'Speaker',
	title: 'Interview & notes',
	direction: 'ltr',
}

function serialize(format: Parameters<typeof serializeTranscriptExport>[0], overrides: Partial<TranscriptExportOptions> = {}, summary = 'A short summary.') {
	return serializeTranscriptExport(format, segments, summary, { ...options, ...overrides })
}

describe('serializeTranscriptExport', () => {
	it('serializes plain text with independently controlled metadata', () => {
		expect(serialize('normal')).toBe(
			'00:01.250 --> 00:03.500 · Speaker 1\nHello <world> & "friends"\n\n00:03.600 --> 00:07.250 · Speaker 2\nSecond --> line',
		)
		expect(serialize('normal', { showTimestamps: false })).not.toContain('00:01.250')
		expect(serialize('normal', { showSpeakers: false })).not.toContain('Speaker')
	})

	it('uses the names given to speakers everywhere a speaker is shown', () => {
		const named = { speakerNames: { 0: 'Jim', 1: '  ' } }
		expect(serialize('normal', named)).toBe(
			'00:01.250 --> 00:03.500 · Jim\nHello <world> & "friends"\n\n00:03.600 --> 00:07.250 · Speaker 2\nSecond --> line',
		)
		expect(serialize('vtt', named)).toContain('[Jim] Hello')
		expect(serialize('md', named)).toContain('· Jim**')
		expect(serialize('html', named)).toContain('· Jim</div>')
		expect(JSON.parse(serialize('json', named))).toHaveProperty('transcript.0', {
			start: 1.25,
			stop: 3.5,
			speaker: 1,
			speakerName: 'Jim',
			text: 'Hello <world> & "friends"',
		})
		expect(JSON.parse(serialize('json', named))).not.toHaveProperty('transcript.1.speakerName')
		expect(serialize('csv', named)).toContain('"transcript","00:00:01.250","00:00:03.500","Jim","Hello')
		expect(serialize('csv', named)).toContain('"00:00:07.250","2","Second')
		expect(serialize('normal', { ...named, showSpeakers: false })).not.toContain('Jim')
	})

	it('names a speaker in plain text only when the speaker changes', () => {
		const talk = [0, 0, 1, 1, 0].map((speaker, index): Segment => ({ start: index * 100, stop: index * 100 + 50, speaker, text: `Line ${index}` }))
		const text = { ...options, showTimestamps: false }
		expect(serializeTranscriptExport('normal', talk, undefined, text)).toBe(
			'Speaker 1\nLine 0\n\nLine 1\n\nSpeaker 2\nLine 2\n\nLine 3\n\nSpeaker 1\nLine 4',
		)
		expect(serializeTranscriptExport('normal', talk, undefined, options)).toContain('00:01.000 --> 00:01.500\nLine 1')
		for (const format of ['srt', 'vtt'] as const) expect(serializeTranscriptExport(format, talk, undefined, text).match(/\[Speaker \d\]/g)).toHaveLength(5)
	})

	it('marks plain-text lines without a speaker that follow a named one', () => {
		const talk = [undefined, 0, undefined, undefined, 0].map((speaker, index): Segment => ({ start: index, stop: index, speaker, text: `Line ${index}` }))
		const text = { ...options, showTimestamps: false }
		expect(serializeTranscriptExport('normal', talk, undefined, text)).toBe(
			'Line 0\n\nSpeaker 1\nLine 1\n\nSpeaker ?\nLine 2\n\nLine 3\n\nSpeaker 1\nLine 4',
		)
		expect(serializeTranscriptExport('normal', talk, undefined, { ...text, showSpeakers: false })).not.toContain('Speaker')
		expect(serializeTranscriptExport('srt', talk, undefined, text)).not.toContain('Speaker ?')
	})

	it('makes transcript, summary, and both explicit', () => {
		expect(serialize('normal', { content: 'summary' })).toBe('A short summary.')
		const both = serialize('normal', { content: 'both' })
		expect(both).toContain('Transcript\n\n00:01.250')
		expect(both).toContain('\n\nSummary\n\nA short summary.')
	})

	it('serializes Markdown with document and section headings', () => {
		const markdown = serialize('md', { content: 'both' })
		expect(markdown).toContain('# Interview & notes')
		expect(markdown).toContain('## Transcript')
		expect(markdown).toContain('**00:01.250 --> 00:03.500 · Speaker 1**')
		expect(markdown).toContain('## Summary')
	})

	it('keeps required SRT timing when display timestamps are disabled', () => {
		const srt = serialize('srt', { showTimestamps: false, showSpeakers: false, content: 'both' })
		expect(srt).toContain('1\n00:00:01,250 --> 00:00:03,500\nHello <world> & "friends"')
		expect(srt).not.toContain('[Speaker')
		expect(srt).toContain('NOTE Summary\nA short summary.')
		expect(srt).toContain('Second -> line')
	})

	it('writes a valid VTT header, timed cues, and summary note', () => {
		const vtt = serialize('vtt', { content: 'both' })
		expect(vtt).toMatch(/^WEBVTT\n\n/)
		expect(vtt).toContain('00:01.250 --> 00:03.500\n[Speaker 1] Hello')
		expect(vtt).toContain('NOTE Summary\nA short summary.')
	})

	it('keeps every line of an edited subtitle inside its cue', () => {
		const edited: Segment[] = [
			{ start: 125, stop: 350, speaker: 0, text: 'First line\nSecond line\n\nThird line\r\n \t\r\nFinal line\n' },
			{ start: 360, stop: 725, speaker: 1, text: 'Next cue' },
		]
		const summary = 'One --> two.\n\nThree.'
		expect(serializeTranscriptExport('vtt', edited, summary, { ...options, content: 'both' })).toBe(
			'WEBVTT\n\n00:01.250 --> 00:03.500\n[Speaker 1] First line\nSecond line\nThird line\nFinal line\n\n' +
				'00:03.600 --> 00:07.250\n[Speaker 2] Next cue\n\nNOTE Summary\nOne -> two.\nThree.',
		)
		expect(serializeTranscriptExport('srt', edited, undefined, options)).toBe(
			'1\n00:00:01,250 --> 00:00:03,500\n[Speaker 1] First line\nSecond line\nThird line\nFinal line\n\n' +
				'2\n00:00:03,600 --> 00:00:07,250\n[Speaker 2] Next cue',
		)
		// Only subtitles need it: a readable export keeps the paragraphs.
		expect(serializeTranscriptExport('normal', edited, undefined, options)).toContain('Second line\n\nThird line')
	})

	it('keeps text that WebVTT would read as markup or timing', () => {
		const text = 'x < 5, <b> R&D a ---> b'
		const vtt = serializeTranscriptExport('vtt', [{ start: 0, stop: 100, text }], undefined, options)
		expect(vtt).toBe('WEBVTT\n\n00:00.000 --> 00:01.000\nx &lt; 5, &lt;b> R&amp;D a --&gt; b')
		expect(serializeTranscriptExport('srt', [{ start: 0, stop: 100, text: 'x < 5 R&D' }], undefined, options)).toContain('\nx < 5 R&D')
	})

	it('escapes HTML data and applies direction without mounting DOM', () => {
		const html = serialize('html', { content: 'both', direction: 'rtl', theme: 'dark' }, 'Summary <script>alert(1)</script>')
		expect(html).toContain('<!doctype html>')
		expect(html).toContain('<html dir="rtl">')
		expect(html).toContain('<main class="html printable" dir="rtl">')
		expect(html).toContain('background:#181818')
		expect(html).toContain('\u206600:01.250 --&gt; 00:03.500\u2069')
		expect(html).toContain('<title>Interview &amp; notes</title>')
		expect(html).toContain('Hello &lt;world&gt; &amp; &quot;friends&quot;')
		expect(html).toContain('Summary &lt;script&gt;alert(1)&lt;/script&gt;')
		expect(html).not.toContain('<script>alert(1)</script>')
	})

	it('includes only selected JSON fields and converts timing to seconds', () => {
		const json = JSON.parse(serialize('json', { content: 'both', showTimestamps: true, showSpeakers: false }))
		expect(json).toEqual({
			direction: 'ltr',
			title: 'Interview & notes',
			transcript: [
				{ start: 1.25, stop: 3.5, text: 'Hello <world> & "friends"' },
				{ start: 3.6, stop: 7.25, text: 'Second --> line' },
			],
			summary: 'A short summary.',
		})
		expect(JSON.parse(serialize('json', { content: 'summary' }))).not.toHaveProperty('transcript')
		expect(JSON.parse(serialize('json', { showTimestamps: false }))).not.toHaveProperty('transcript.0.start')
		expect(JSON.parse(serialize('json', { showSpeakers: true }))).toHaveProperty('transcript.0.speaker', 1)
	})

	it('uses a stable CSV schema with optional timing and speaker columns', () => {
		const csv = serialize('csv', { content: 'both' })
		expect(csv.split('\n')[0]).toBe('content,start,end,speaker,text')
		expect(csv).toContain('"transcript","00:00:01.250","00:00:03.500","1","Hello <world> & ""friends"""')
		expect(csv).toContain('"summary","","","","A short summary."')
		const compact = serialize('csv', { showTimestamps: false, showSpeakers: false })
		expect(compact.split('\n')[0]).toBe('content,text')
	})

	it.each(['docx', 'pdf'] as const)('provides an accurate %s text approximation', (format) => {
		const preview = serialize(format, { content: 'both', showSpeakers: false })
		expect(preview).toBe(
			'Interview & notes\n\nTranscript\n\n00:01.250 --> 00:03.500\nHello <world> & "friends"\n\n00:03.600 --> 00:07.250\nSecond --> line\n\nSummary\n\nA short summary.',
		)
	})

	it('handles an unavailable summary deterministically', () => {
		expect(serializeTranscriptExport('normal', segments, undefined, { ...options, content: 'summary' })).toBe('')
		expect(JSON.parse(serializeTranscriptExport('json', segments, undefined, { ...options, content: 'summary' }))).toHaveProperty('summary', '')
	})
})
