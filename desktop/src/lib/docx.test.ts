// @vitest-environment jsdom

import { createRequire } from 'node:module'
import { expect, it } from 'vitest'
import { toDocx } from './docx'

// The zip reader that docx itself depends on.
const fromHere = createRequire(import.meta.url)
const JSZip = createRequire(fromHere.resolve('docx'))('jszip')

it('keeps the line breaks of an edited line and of a summary', async () => {
	const blob = await toDocx('Talk', [{ start: 0, stop: 100, text: 'One\nTwo\n\nThree' }], 'rtl', 'Speaker', { content: 'both', summary: '- a\n- b' })
	const zip = await JSZip.loadAsync(await blob.arrayBuffer())
	const xml = await zip.file('word/document.xml')!.async('string')
	// A run's text, with each Word line break as a newline.
	const text = xml.replace(/<w:br\/>/g, '\n').replace(/<[^>]+>/g, '')
	expect(text).toContain('One\nTwo\n\nThree')
	expect(text).toContain('- a\n- b')
})
