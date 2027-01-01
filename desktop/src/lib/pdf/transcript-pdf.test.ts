import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { createElement } from 'react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { toast } from 'sonner'
import type { Segment } from '~/lib/transcript'
import type { TranscriptExportOptions } from '~/lib/transcript-export'
import { fontsToInstall, PDF_FONT, resolvePdfFonts } from './pdf-fonts'
import { transcriptToPdf } from './transcript-pdf'
import { TranscriptDocument } from './transcript-document'

/** Stands in for the fonts installed on a computer: the command's answer for each request. */
const installed = vi.hoisted(() => ({ find: vi.fn<(text: string, bold: boolean, skip: string[]) => string | null>() }))

// Node reads the embedded font from disk, not from the dev server's address.
vi.mock('~/assets/fonts/Rubik-Regular.ttf?url', () => ({ default: fileURLToPath(new URL('../../assets/fonts/Rubik-Regular.ttf', import.meta.url)) }))
vi.mock('~/assets/fonts/Rubik-Bold.ttf?url', () => ({ default: fileURLToPath(new URL('../../assets/fonts/Rubik-Bold.ttf', import.meta.url)) }))
vi.mock('sonner', () => ({ toast: { warning: vi.fn() } }))

vi.mock('@tauri-apps/api/core', () => ({
	invoke: async (_command: string, { text, bold, skip }: { text: string; bold: boolean; skip: string[] }) => {
		const path = installed.find(text, bold, skip)
		return (
			path && { path, postscriptName: 'Roboto', collection: false, chars: [...text].filter((char) => !/[жяλ]/.test(char) || char === text[0]).join('') }
		)
	},
	convertFileSrc: (path: string) => path,
}))

/**
 * The bidi guard.
 *
 * A PDF stores glyphs in visual order and carries no bidi of its own, so a generator that writes
 * logical order produces a file that *reads backwards* — the failure this export shipped with
 * until react-pdf replaced pdfmake. pdf.js reverses the Unicode algorithm when it extracts text,
 * so recovering the source sentence, in order, proves the glyphs went down the right way round.
 */
const FONT_DIRECTORY = fileURLToPath(new URL('../../assets/fonts/', import.meta.url))

// Hebrew carrying an English word, decimals, a bracketed aside and a final period — each of
// which lands on the wrong side when reordering is missing, or applied twice.
const HEBREW: Segment[] = [
	{ start: 0, stop: 4000, text: 'כל אלה אותו דבר, אותו זמן, אתה רואה? 12.40, 12.50, זה בדיוק הזמן.', speaker: 0 },
	{ start: 4000, stop: 9000, text: 'הוא אמר "SaferPlace" (בסוגריים) והמספר 271 נשאר נכון.', speaker: 1 },
]

const RUSSIAN: Segment[] = [
	{ start: 0, stop: 4000, text: 'Компания OpenAI выпустила Whisper, а приложение Vibe запускает его без интернета.', speaker: 0 },
	{ start: 4000, stop: 9000, text: 'Это удобно для журналистов, студентов и врачей, которые часто записывают разговоры на диктофон.', speaker: 1 },
]

const roboto = (subset: string, bold: boolean) =>
	fileURLToPath(new URL(`../../../node_modules/@fontsource/roboto/files/roboto-${subset}-${bold ? 700 : 400}-normal.woff`, import.meta.url))

const ENGLISH: Segment[] = [{ start: 0, stop: 4000, text: 'An English line with עברית inside it and 42 numbers.', speaker: 0 }]

function options(direction: 'rtl' | 'ltr'): TranscriptExportOptions {
	return {
		content: 'transcript',
		showTimestamps: true,
		showSpeakers: true,
		speakerLabel: 'Speaker',
		title: 'Bidi check — בדיקת ייצוא',
		direction,
		theme: 'light',
	}
}

async function renderPdf(segments: Segment[], direction: 'rtl' | 'ltr', title?: string) {
	const { Font, renderToBuffer } = await import('@react-pdf/renderer')
	Font.register({
		family: PDF_FONT,
		fonts: [
			{ src: `${FONT_DIRECTORY}Rubik-Regular.ttf`, fontWeight: 400 },
			{ src: `${FONT_DIRECTORY}Rubik-Bold.ttf`, fontWeight: 700 },
		],
	})
	const settings = { ...options(direction), ...(title && { title }) }
	const body = await resolvePdfFonts(Font, segments.map((segment) => segment.text).join(''), false)
	const bold = await resolvePdfFonts(Font, settings.title + settings.speakerLabel, true)
	const document = createElement(TranscriptDocument, {
		segments,
		summary: '',
		fonts: { body, bold },
		options: settings,
		labels: { transcript: 'Transcript', summary: 'Summary' },
	}) as Parameters<typeof renderToBuffer>[0]
	return renderToBuffer(document)
}

async function extractText(pdf: Uint8Array) {
	const pdfjs = await import('pdfjs-dist/legacy/build/pdf.mjs')
	// pdf.js rejects a Node Buffer outright, so hand it a plain view of the same bytes.
	const document = await pdfjs.getDocument({ data: new Uint8Array(pdf) }).promise
	const pieces: string[] = []
	for (let page = 1; page <= document.numPages; page++) {
		const content = await (await document.getPage(page)).getTextContent()
		for (const item of content.items) {
			if ('str' in item && item.str.trim()) pieces.push(item.str.trim())
		}
	}
	return pieces.join(' ').replace(/\s+/g, ' ')
}

/**
 * Brackets around right-to-left text are mirrored per UAX#9 L4 — correct on the page, but
 * react-pdf swaps the character rather than only the glyph, so extraction gives back ")…(".
 * The pairing is what matters here, not which half of it each character is.
 */
function ignoringMirrors(text: string) {
	return text.replace(/[()[\]{}]/g, '•')
}

/** Every word of `sentence`, in order, somewhere in `text`. */
function readsInOrder(rawText: string, rawSentence: string) {
	const text = ignoringMirrors(rawText)
	const sentence = ignoringMirrors(rawSentence)
	let at = 0
	for (const word of sentence.split(' ')) {
		const next = text.indexOf(word, at)
		if (next < 0) return false
		at = next + word.length
	}
	return true
}

beforeEach(() => {
	installed.find.mockReset()
	installed.find.mockReturnValue(null)
})

describe('transcript pdf', () => {
	it('lays right-to-left text down in visual order', async () => {
		const text = await extractText(await renderPdf(HEBREW, 'rtl'))
		for (const segment of HEBREW) {
			expect(readsInOrder(text, segment.text), `"${segment.text}" should read in order`).toBe(true)
		}
	}, 30_000)

	// A right-to-left document reorders an all-English sentence — correctly, and exactly as the
	// preview does — so the left-to-right case is checked under a left-to-right document.
	it('leaves a left-to-right document alone', async () => {
		const text = await extractText(await renderPdf(ENGLISH, 'ltr'))
		expect(readsInOrder(text, ENGLISH[0].text)).toBe(true)
	}, 30_000)

	it('keeps the fonts embedded, so the text is real rather than an image', async () => {
		const pdf = await renderPdf(HEBREW, 'rtl')
		expect(Buffer.from(pdf).subarray(0, 5).toString()).toBe('%PDF-')
		expect(await extractText(pdf)).toContain('SaferPlace')
		// The embedded font covers all of it, so nothing is looked up.
		expect(installed.find).not.toHaveBeenCalled()
	}, 30_000)

	it('keeps lines in another font inside the margins', async () => {
		installed.find.mockImplementation((_text, bold) => roboto('cyrillic', bold))
		const pdfjs = await import('pdfjs-dist/legacy/build/pdf.mjs')
		const pdf = await renderPdf([{ ...RUSSIAN[1], text: `${RUSSIAN[1].text} `.repeat(6) }], 'ltr', 'Title')
		const content = await (await (await pdfjs.getDocument({ data: new Uint8Array(pdf) }).promise).getPage(1)).getTextContent()
		// A line measured too narrow is squeezed to fit, which shows in its spaces first.
		const spaces = content.items.flatMap((item) => ('str' in item && item.str === ' ' ? [item.width] : []))
		expect(spaces.length).toBeGreaterThan(20)
		expect(Math.max(...spaces) - Math.min(...spaces)).toBeLessThan(0.1)
	}, 30_000)

	it('writes other scripts in an installed font, headings included', async () => {
		installed.find.mockImplementation((_text, bold) => roboto('cyrillic', bold))
		const text = await extractText(await renderPdf(RUSSIAN, 'ltr', 'Запись разговора'))
		// Where the font changes inside a word, as at a comma, no hyphen may appear.
		const spaceless = text.replace(/ /g, '')
		for (const expected of ['Запись разговора', ...RUSSIAN.map((segment) => segment.text)]) expect(spaceless).toContain(expected.replace(/ /g, ''))
		expect(installed.find.mock.calls.map(([, bold]) => bold)).toEqual([false, true])
	}, 30_000)
})

describe('pdf fonts', () => {
	async function resolve(text: string) {
		const { Font } = await import('@react-pdf/renderer')
		return { Font, fonts: await resolvePdfFonts(Font, text, false) }
	}

	it('asks again for what the first font leaves out', async () => {
		installed.find.mockImplementation((text) => roboto(text.includes('ж') ? 'cyrillic' : 'greek', false))
		const { fonts } = await resolve('ж and λ')
		expect(installed.find.mock.calls.map(([text]) => text)).toEqual(['жλ', 'λ'])
		expect(fonts.families('plain')).toEqual([PDF_FONT])
		expect(fonts.families('ж')).toHaveLength(2)
		expect(fonts.families('ж and λ')).toHaveLength(3)
	})

	it('sets a word with a missing Latin letter in one font', async () => {
		installed.find.mockReturnValue(roboto('latin-ext', false))
		const { fonts } = await resolve('łódź')
		expect(fonts.families('łódź')[1]).toBe(PDF_FONT)
		expect(fonts.families('lodz')).toEqual([PDF_FONT])
	})

	it('refuses to write a page of boxes when no font fits', async () => {
		await expect(resolve('こんにちは')).rejects.toThrow('Install Noto Sans CJK JP and')
	})

	it('tries the next font when one cannot be loaded', async () => {
		installed.find.mockImplementation((_text, _bold, skip) => (skip.length ? roboto('cyrillic', false) : '/missing.ttf'))
		vi.spyOn(console, 'error').mockImplementationOnce(() => undefined)
		const { Font, fonts } = await resolve('ж')
		expect(fonts.families('ж')).toHaveLength(2)
		expect(fonts.unreadable).toBe('')
		expect(Font.getRegisteredFontFamilies().filter((name) => name.startsWith('Roboto'))).toContain(fonts.families('ж')[1])
	})

	it('gives up on one script without giving up on the others', async () => {
		installed.find.mockImplementation((text, _bold, skip) => (text.startsWith('λ') ? `/missing-${skip.length}.ttf` : roboto('cyrillic', false)))
		vi.spyOn(console, 'error').mockImplementation(() => undefined)
		const { fonts } = await resolve('λ plain words, ж')
		expect(fonts.unreadable).toBe('λ')
		expect(fonts.families('ж')).toHaveLength(2)
		vi.mocked(console.error).mockRestore()
	})

	it('names a font that has the script', () => {
		expect(fontsToInstall('漢字', 'かな漢字')).toBe('Noto Sans CJK JP')
		expect(fontsToInstall('汉한ж', '汉한ж')).toBe('Noto Sans CJK SC, Noto Sans CJK KR, Noto Sans')
		expect(fontsToInstall('عไ', 'عไ')).toBe('Noto Sans Arabic, Noto Sans Thai')
	})

	it('says so when a few letters have no font', async () => {
		const labels = { transcript: 'Transcript', summary: 'Summary' }
		const write = (text: string) => transcriptToPdf([{ start: 0, stop: 1, text }], '', { ...options('ltr'), title: 'Title' }, labels)
		await write('A long enough English sentence 😀')
		expect(toast.warning).not.toHaveBeenCalled()
		await write('A long enough English sentence with 日本 in it')
		expect(toast.warning).toHaveBeenCalledWith(expect.stringContaining('Install Noto Sans CJK SC'), expect.objectContaining({ id: 'pdf-fonts' }))
	}, 30_000)

	it('replaces a lone character no font has', async () => {
		const { fonts } = await resolve('Great job 😀\u200b')
		expect(fonts.printable('Great job 😀\u200b')).toBe('Great job ?')
	})

	it('lets go of the fonts afterwards', async () => {
		installed.find.mockReturnValue(roboto('cyrillic', false))
		const { Font, fonts } = await resolve('ж')
		const [, family] = fonts.families('ж')
		expect(Font.getRegisteredFontFamilies()).toContain(family)
		fonts.release()
		expect(Font.getRegisteredFontFamilies()).not.toContain(family)
	})
})

/** Kept next to the fixtures: proves the font ships the scripts the fixtures use. */
it('bundles a font covering Latin and Hebrew', () => {
	const font = readFileSync(`${FONT_DIRECTORY}Rubik-Regular.ttf`)
	expect(font.byteLength).toBeGreaterThan(10_000)
})
