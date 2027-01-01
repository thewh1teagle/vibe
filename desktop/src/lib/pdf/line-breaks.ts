/**
 * Line breaks for text in fallback fonts.
 *
 * On its own react-pdf breaks at spaces, and anywhere else it adds a hyphen. That fails twice here:
 * a Japanese paragraph is one "word" running off the page, and every change of font inside a word
 * ("слово" and its comma) counts as a place to hyphenate. So the allowed breaks are marked in the
 * text, and the hyphenation callback turns each mark into an empty part: a break that draws nothing.
 *
 * Spaces travel as no-break spaces until then. react-pdf would otherwise prefer them over our
 * marks at any cost and leave lines half empty.
 */

/** react-pdf keeps a soft hyphen in the font around it, so marking a break never splits a run. */
const BREAK = '\u00ad'
const SPACE = '\u00a0'
/** Draws nothing. Keeps a space that stands alone from being taken for a stretchable one. */
const JOINER = '\u2060'

const CJK = '\\p{Script=Han}\\p{Script=Hiragana}\\p{Script=Katakana}\\p{Script=Bopomofo}\\u3000-\\u303f\\u30fb\\u30fc\\uff00-\\uffef'
/** Written without spaces, and only a dictionary knows where the words end. */
const DICTIONARY = '\\p{Script=Thai}\\p{Script=Lao}\\p{Script=Khmer}\\p{Script=Myanmar}'

const PIECES = new RegExp(`[${CJK}]\\p{M}* *|[${DICTIONARY}]+ *|[^${CJK}${DICTIONARY} ]+ *| +`, 'gu')
const IS_DICTIONARY = new RegExp(`^[${DICTIONARY}]`, 'u')

/** Characters that may not start a line, and those that may not end one. */
const NOT_FIRST = /^[、。，．・：；？！）」』】〉》〕］｝〗〙〛ーぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮヵヶ々ゝゞヽヾ’”…‥,.:;?!)\]}%]/u
const NOT_LAST = /[（「『【〈《〔［｛〖〘〚‘“([{]$/u

/** A link or a file name too long to trust to one line, and the parts it may fall into: after a separator if there is one. */
const LONG = /[^\s]{25,}/gu
const PART = /(?:[^\s]{1,23}[/_.?&=-]|[^\s]{1,24})\p{M}*/gu

interface WordSegmenter {
	segment: (text: string) => Iterable<{ segment: string }>
}

/** The words of a run, or the run itself where the webview has no dictionary. */
function dictionaryWords(run: string) {
	// Missing from the ES2020 library this project compiles against.
	const Segmenter = (Intl as unknown as { Segmenter?: new (locale: string, options: { granularity: 'word' }) => WordSegmenter }).Segmenter
	return Segmenter ? [...new Segmenter('th', { granularity: 'word' }).segment(run)].map(({ segment }) => segment) : [run]
}

/** `text` with every place a line may end marked for `splitAtBreaks`. */
export function markBreaks(text: string) {
	const pieces = (text.split(BREAK).join('').match(PIECES) ?? []).flatMap((piece) => (IS_DICTIONARY.test(piece) ? dictionaryWords(piece) : [piece]))
	let marked = ''
	for (const piece of pieces) {
		const breakable = marked !== '' && piece.trim() !== '' && !NOT_LAST.test(marked) && !(NOT_FIRST.test(piece) && !marked.endsWith(SPACE))
		marked +=
			(breakable ? BREAK : '') +
			piece
				.replace(LONG, (run) => (run.match(PART) ?? []).join(BREAK))
				.split(' ')
				.join(SPACE)
	}
	return marked
}

/** react-pdf's hyphenation callback for marked text. */
export function splitAtBreaks(word: string): string[] {
	return word
		.split(new RegExp(`(${BREAK})`))
		.filter(Boolean)
		.map((part) => {
			if (part === BREAK) return ''
			const shown = part.split(SPACE).join(' ')
			return shown.trim() === '' ? shown + JOINER : shown
		})
}
