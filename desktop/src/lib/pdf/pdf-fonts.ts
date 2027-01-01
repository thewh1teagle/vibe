import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { m } from '~/paraglide/messages.js'

/**
 * Fonts for the PDF export.
 *
 * The embedded Rubik covers Western European Latin and Hebrew. react-pdf draws any other character
 * with the wrong glyphs on top of each other, so those are looked up in the fonts installed on
 * this computer: every desktop ships them for the languages it displays, and only the glyphs used
 * end up in the file.
 */
export const PDF_FONT = 'Rubik'

type Store = (typeof import('@react-pdf/renderer'))['Font']

interface SystemFont {
	path: string
	postscriptName: string
	collection: boolean
	/** The writing system it was picked for, as the characters asked about. */
	chars: string
}

interface Fallback {
	family: string
	has: (char: string) => boolean
}

/** One text style's fonts: which to use for a piece of text, and the text as they can draw it. */
export interface PdfFonts {
	families: (text: string) => string[]
	printable: (text: string) => string
	/** Letters no installed font has. */
	unreadable: string
	release: () => void
}

// Joiners and marks steer shaping or direction and have nothing to draw.
const INVISIBLE = /[\p{Default_Ignorable_Code_Point}\p{Cc}]/u
const SPACE = /[\p{Zs}\t]/u
const BOX = '□'
const MAX_FAILURES = 3

const coverage = (Font: Store, family: string, fontWeight: number) => {
	const data = Font.getFont({ fontFamily: family, fontWeight }).data
	return (char: string) => data?.hasGlyphForCodePoint(char.codePointAt(0) ?? 0) ?? false
}

let loads = 0

interface ShapedGlyph {
	codePoints: number[]
	advanceWidth: number
	_metrics?: object
}

interface ShapingFont {
	_glyphs: object
	getGlyph: (id: number, ...args: unknown[]) => ShapedGlyph | null
	layout: (text: string, ...args: unknown[]) => { glyphs: { codePoints: number[] }[] }
}

/** The embedded font stays loaded between exports. */
const corrected = new WeakSet<ShapingFont>()

/**
 * Two corrections to fontkit, whose glyphs carry the characters they stand for. react-pdf counts
 * those to find where a line ends, so a wrong count drops letters there.
 *
 * It keeps one object per glyph and reuses its characters for the next word, though "આ" and "અ", or
 * "а" and "a", share a glyph: here every glyph is a new object. And a Khmer vowel drawn on both
 * sides of its consonant counts twice: then only characters that are in the text are kept.
 */
function correctShaping(Font: Store, fontFamily: string, fontWeight: number) {
	const data = Font.getFont({ fontFamily, fontWeight }).data as unknown as ShapingFont
	if (corrected.has(data)) return
	corrected.add(data)
	const getGlyph = data.getGlyph.bind(data)
	const measured = new Map<number, ShapedGlyph>()
	data.getGlyph = (id, ...args) => {
		data._glyphs = {}
		const glyph = getGlyph(id, ...args)
		const first = measured.get(id)
		if (!glyph) return glyph
		if (!first) measured.set(id, glyph)
		// Measuring decodes the outline and keeps it, which adds up over a long transcript: once per glyph is enough.
		else if (first.advanceWidth >= 0) glyph._metrics = first._metrics
		return glyph
	}
	const layout = data.layout.bind(data)
	data.layout = (text, ...args) => {
		const run = layout(text, ...args)
		const left = Array.from(text, (char) => char.codePointAt(0))
		if (run.glyphs.reduce((count, glyph) => count + glyph.codePoints.length, 0) <= left.length) return run
		for (const glyph of run.glyphs) {
			glyph.codePoints = glyph.codePoints.filter((codePoint) => {
				// Shaping only reorders within a syllable, so a match further on belongs to another glyph.
				const at = left.slice(0, 8).indexOf(codePoint)
				if (at >= 0) left.splice(at, 1)
				return at >= 0
			})
		}
		return run
	}
}

async function load(Font: Store, font: SystemFont): Promise<Fallback> {
	// A name of its own, so that releasing it after one export cannot take it from another.
	const family = `${font.postscriptName} ${++loads}`
	Font.register({ family, src: convertFileSrc(font.path), ...(font.collection && { postscriptName: font.postscriptName }) })
	try {
		await Font.load({ fontFamily: family })
		correctShaping(Font, family, 400)
		return { family, has: coverage(Font, family, 400) }
	} catch (error) {
		delete Font.getRegisteredFonts()[family]
		throw error
	}
}

/** Free fonts by script. Plain Noto Sans has Latin, Greek and Cyrillic only. */
const NOTO: [RegExp, string][] = [
	[/[\p{Script=Hiragana}\p{Script=Katakana}]/u, 'Noto Sans CJK JP'],
	[/\p{Script=Hangul}/u, 'Noto Sans CJK KR'],
	[/[\p{Script=Han}\p{Script=Bopomofo}]/u, 'Noto Sans CJK SC'],
	[/\p{Script=Arabic}/u, 'Noto Sans Arabic'],
	[/\p{Script=Devanagari}/u, 'Noto Sans Devanagari'],
	[/\p{Script=Bengali}/u, 'Noto Sans Bengali'],
	[/\p{Script=Gurmukhi}/u, 'Noto Sans Gurmukhi'],
	[/\p{Script=Gujarati}/u, 'Noto Sans Gujarati'],
	[/\p{Script=Tamil}/u, 'Noto Sans Tamil'],
	[/\p{Script=Telugu}/u, 'Noto Sans Telugu'],
	[/\p{Script=Kannada}/u, 'Noto Sans Kannada'],
	[/\p{Script=Malayalam}/u, 'Noto Sans Malayalam'],
	[/\p{Script=Sinhala}/u, 'Noto Sans Sinhala'],
	[/\p{Script=Thai}/u, 'Noto Sans Thai'],
	[/\p{Script=Lao}/u, 'Noto Sans Lao'],
	[/\p{Script=Khmer}/u, 'Noto Sans Khmer'],
	[/\p{Script=Myanmar}/u, 'Noto Sans Myanmar'],
	[/\p{Script=Tibetan}/u, 'Noto Serif Tibetan'],
	[/\p{Script=Georgian}/u, 'Noto Sans Georgian'],
	[/\p{Script=Armenian}/u, 'Noto Sans Armenian'],
	[/\p{Script=Ethiopic}/u, 'Noto Sans Ethiopic'],
	[/[\p{Script=Latin}\p{Script=Cyrillic}\p{Script=Greek}]/u, 'Noto Sans'],
]

/** The fonts that have `letters`, to name in a message. `text` tells Japanese kanji from Chinese. */
export function fontsToInstall(letters: string, text: string) {
	const japanese = NOTO[0][0].test(text)
	const fonts = [...letters].map((char) => {
		if (japanese && /\p{Script=Han}/u.test(char)) return NOTO[0][1]
		return NOTO.find(([script]) => script.test(char))?.[1] ?? 'Noto'
	})
	return [...new Set(fonts)].join(', ')
}

/** Find installed fonts for everything in `text` that the embedded font cannot draw. */
export async function resolvePdfFonts(Font: Store, text: string, bold: boolean): Promise<PdfFonts> {
	const fontWeight = bold ? 700 : 400
	await Font.load({ fontFamily: PDF_FONT, fontWeight })
	correctShaping(Font, PDF_FONT, fontWeight)
	const embedded = coverage(Font, PDF_FONT, fontWeight)

	const fallbacks: Fallback[] = []
	let missing = [...new Set(text)].filter((char) => !INVISIBLE.test(char) && !SPACE.test(char) && !embedded(char))
	const unreadable: string[] = []
	const skip: string[] = []
	const search = async () => {
		let failures = 0
		while (missing.length > 0) {
			const font = await invoke<SystemFont | null>('find_system_font', { text: missing.join(''), bold, skip })
			if (!font) break
			const fallback = await load(Font, font).catch((error) => console.error('failed to load a font for the PDF:', font.path, error))
			if (fallback && missing.some(fallback.has)) {
				fallbacks.push(fallback)
				missing = missing.filter((char) => !fallback.has(char))
				failures = 0
				continue
			}
			if (fallback) delete Font.getRegisteredFonts()[fallback.family]
			skip.push(font.path)
			// Fonts can be large, so a script whose first few all fail is given up, and the others still get theirs.
			if (++failures < MAX_FAILURES) continue
			unreadable.push(...missing.filter((char) => font.chars.includes(char)))
			missing = missing.filter((char) => !font.chars.includes(char))
			failures = 0
		}
		unreadable.push(...missing)
		missing = []
	}
	await search()

	const unreadableLetters = unreadable.filter((char) => /\p{L}/u.test(char)).join('')
	const letters = [...text].filter((char) => /\p{L}/u.test(char))
	// A file name in another script is no reason to withhold a transcript that can be read.
	if (!bold && letters.filter((char) => unreadableLetters.includes(char)).length * 2 > letters.length) {
		for (const { family } of fallbacks) delete Font.getRegisteredFonts()[family]
		throw new Error(m.exportPdfNoFont({ fonts: fontsToInstall(unreadableLetters, text) }))
	}
	if (unreadable.length > 0) {
		// An emoji or a rare symbol: an empty box, like everywhere else a glyph is missing.
		missing = [BOX]
		await search()
	}
	const replacement = unreadable.length > 0 && !unreadable.includes(BOX) ? BOX : '?'

	return {
		families: (piece) => {
			const missing = [...piece].filter((char) => !INVISIBLE.test(char) && !embedded(char))
			const used = fallbacks.filter((fallback) => missing.some(fallback.has))
			// "ł" from one font inside a word set in another looks broken, so there the other font goes first.
			const latin = missing.filter((char) => /\p{Script=Latin}/u.test(char))
			const lead = latin.length > 0 && used.find((fallback) => latin.every(fallback.has))
			const families = [PDF_FONT, ...used.filter((fallback) => fallback !== lead).map(({ family }) => family)]
			return lead ? [lead.family, ...families] : families
		},
		printable: (piece) =>
			[...piece]
				.map((char) => {
					if (unreadable.includes(char)) return replacement
					if (char === '\n' || embedded(char) || fallbacks.some((fallback) => fallback.has(char))) return char
					// No font has it: a narrow or wide space becomes a plain one, a control character goes.
					return SPACE.test(char) ? ' ' : ''
				})
				.join(''),
		unreadable: unreadableLetters,
		// Some of these run to 50 MB.
		release: () => {
			for (const { family } of fallbacks) delete Font.getRegisteredFonts()[family]
		},
	}
}
