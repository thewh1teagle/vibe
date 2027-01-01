import type { Segment, Word } from './transcript'
import { wordRanges } from './transcript-grouping'

/**
 * The user's own dictionary: what the engine keeps writing, and what to write instead. Applied to the
 * engine's output before it is shown or stored, never to a transcript that already exists.
 */
export interface DictionaryEntry {
	from: string
	to: string
}

/** One letter with its marks, or one run of whitespace. `key` is what two spellings are compared by. */
interface Glyph {
	key: string
	from: number
	to: number
}

interface Rule {
	keys: string[]
	to: string
	/** Hebrew prefixes may be attached to it: no other word is spelled like that. */
	prefixable: boolean
	/** The same, with the word itself in quotes after the prefix. */
	quotable: boolean
}

/** The rules as a tree of keys, so a place in the text is checked against all of them in one walk. */
interface Rules {
	next: Map<string, Rules>
	rule?: Rule
}

interface Match {
	from: number
	to: number
	text: string
}

const GLYPH = /\s+|[^\s\p{M}\p{Cf}][\p{M}\p{Cf}]*|[\p{M}\p{Cf}]+/gu
/** Invisible characters and Hebrew points, which do not make a different word. */
const IGNORED = /[\p{Cf}\u0591-\u05bd\u05bf\u05c1\u05c2\u05c4\u05c5\u05c7]/gu
const APOSTROPHE = /^['’‘ʼ`׳]/
const QUOTE = /^["“”„״]/
const WORD = /^[\p{L}\p{N}\p{M}_]/u
const LETTER = /^\p{L}/u
const CYRILLIC = /^\p{Script=Cyrillic}/u
const HEBREW = /^[א-ת]/
/** Scripts written without spaces, where a word can start and end anywhere. */
const UNSPACED = /^[ー\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Thai}\p{Script=Lao}\p{Script=Khmer}\p{Script=Myanmar}]/u
/** Kana that belong to the one before them, so no word starts there. */
const EXTENDS_KANA = /^[ーぁぃぅぇぉゃゅょゎァィゥェォャュョヮ]/
/** "and", "that", "when", "in", "to", "from", "as", "the", in the order Hebrew attaches them. */
const HEBREW_PREFIX = /^ו?(?:לכש|כש|מש|בש|ש)?[בלכמ]?ה?$/
const MAX_PREFIX = 6
/**
 * A prefix before a shorter word can spell another one: רון and שרון, כתבים and מכתבים. Among the 58,000
 * most common Hebrew words, no such pair was found from seven letters on.
 */
const MIN_PREFIXED_LETTERS = 7
const DIGIT = /^\p{N}/u
/** What is written between the digits of one number, time or date. */
const IN_NUMBER = /^[.,:/'٫٬\-‐‑–]/
/** After or before an apostrophe, what is no longer than this is a piece of a word: 's, 'll, l', qu'. */
const MAX_PIECE = 2

/** Text repeats few glyphs, and comparing each one afresh is most of the work. */
const knownKeys = new Map<string, string>()

function keyOf(glyph: string): string {
	let key = knownKeys.get(glyph)
	if (key === undefined) knownKeys.set(glyph, (key = foldGlyph(glyph)))
	return key
}

function foldGlyph(glyph: string): string {
	if (/^\s/.test(glyph)) return ' '
	const bare = glyph.normalize('NFC').replace(IGNORED, '')
	if (APOSTROPHE.test(bare)) return "'"
	if (QUOTE.test(bare)) return '"'
	// Upper then lower: also joins the two sigmas and the Turkish i's.
	return bare
		.toUpperCase()
		.toLowerCase()
		.normalize('NFC')
		.replace(/^i\u0307$/, 'i')
}

function glyphs(text: string): Glyph[] {
	const result: Glyph[] = []
	for (const match of text.matchAll(GLYPH)) {
		const key = keyOf(match[0])
		if (key) result.push({ key, from: match.index, to: match.index + match[0].length })
	}
	return result
}

/** The same for every spelling that matches the same text. */
export function dictionaryKey(from: string): string {
	return glyphs(from.trim())
		.map((glyph) => glyph.key)
		.join('')
}

/** What the config file holds, without anything that is not an entry: people edit that file by hand. */
export function validEntries(stored: unknown): DictionaryEntry[] {
	if (!Array.isArray(stored)) return []
	return stored.filter((entry): entry is DictionaryEntry => typeof entry?.from === 'string' && typeof entry?.to === 'string')
}

function compile(entries: DictionaryEntry[]): Rules {
	const rules: Rules = { next: new Map() }
	for (const entry of entries) {
		const to = entry.to.trim()
		const keys = glyphs(entry.from.trim()).map((glyph) => glyph.key)
		if (!to || keys.length === 0) continue
		let node = rules
		for (const key of keys) {
			let next = node.next.get(key)
			if (!next) node.next.set(key, (next = { next: new Map() }))
			node = next
		}
		const space = keys.indexOf(' ')
		const quotable = LETTER.test(keys[0]) && keys.length > 1
		const prefixable = LETTER.test(keys[0]) && (!HEBREW.test(keys[0]) || (space < 0 ? keys.length : space) >= MIN_PREFIXED_LETTERS)
		// The newest entry comes first, so it wins over an older one for the same words.
		node.rule ??= { keys, to, prefixable, quotable }
	}
	return rules
}

const compiled = new WeakMap<DictionaryEntry[], Rules>()

function rulesOf(entries: DictionaryEntry[]): Rules {
	let rules = compiled.get(entries)
	if (!rules) compiled.set(entries, (rules = compile(entries)))
	return rules
}

/** Whether the letters from `at` on, in the direction of `step`, are too few to be a word beside an apostrophe. */
function isPiece(text: Glyph[], at: number, step: 1 | -1): boolean {
	let length = 0
	while (length <= MAX_PIECE && WORD.test(text[at + length * step]?.key ?? '')) length++
	return length <= MAX_PIECE
}

/** Whether the mark at `at` keeps what is on its `side` from being a word of its own: צה"ל, м'ята, don't, 3.5. */
function joins(text: Glyph[], at: number, side: 'before' | 'after'): boolean {
	const key = text[at]?.key ?? ''
	const before = text[at - 1]?.key ?? ''
	const after = text[at + 1]?.key ?? ''
	if (IN_NUMBER.test(key) && DIGIT.test(after) && (DIGIT.test(before) || (key === '.' && !WORD.test(before)))) return true
	if (key !== "'" && key !== '"') return false
	if (HEBREW.test(before) && HEBREW.test(after)) return true
	if (key === '"' || !LETTER.test(before) || !LETTER.test(after) || UNSPACED.test(before) || UNSPACED.test(after)) return false
	if (CYRILLIC.test(before) && CYRILLIC.test(after)) return true
	// A longer word beside an apostrophe stands on its own: Anna's, l'orange.
	if (side === 'after') return isPiece(text, at + 1, 1)
	return isPiece(text, at - 1, -1) || (after === 't' && !WORD.test(text[at + 2]?.key ?? ''))
}

/** Whether a word can end before the glyph at `at` and another start with it. */
function isBoundary(text: Glyph[], at: number): boolean {
	const before = text[at - 1]?.key
	const after = text[at]?.key
	if (before === undefined || after === undefined) return true
	if (WORD.test(before) && WORD.test(after)) return !EXTENDS_KANA.test(after) && (UNSPACED.test(before) || UNSPACED.test(after))
	return !joins(text, at - 1, 'after') && !joins(text, at, 'before')
}

/** The longest rule whose words are written at `at` and end there. */
function ruleAt(text: Glyph[], at: number, rules: Rules, accepts?: (rule: Rule) => boolean): Rule | undefined {
	let best: Rule | undefined
	let node = rules.next.get(text[at]?.key)
	for (let end = at + 1; node; end++) {
		if (node.rule && isBoundary(text, end) && (!accepts || accepts(node.rule))) best = node.rule
		node = node.next.get(text[end]?.key)
	}
	return best
}

/** Like `ruleAt`, for words with Hebrew prefixes attached: וברושם, or ב"רושם" with its name in quotes. */
function prefixedRuleAt(text: Glyph[], at: number, rules: Rules): { rule: Rule; start: number; quoted: boolean } | undefined {
	let best: { rule: Rule; start: number; quoted: boolean } | undefined
	let prefix = ''
	for (let start = at + 1; start <= at + MAX_PREFIX && HEBREW.test(text[start - 1]?.key ?? ''); start++) {
		prefix += text[start - 1].key
		if (!HEBREW_PREFIX.test(prefix)) continue
		const quoted = text[start]?.key === '"'
		const first = quoted ? start + 1 : start
		const rule = ruleAt(text, first, rules, (rule) => (quoted ? rule.quotable && text[first + rule.keys.length]?.key === '"' : rule.prefixable))
		if (rule && (!best || first + rule.keys.length > best.start + best.rule.keys.length)) best = { rule, start: first, quoted }
	}
	return best
}

/** Every replacement in `source`, left to right, the longest at each place. A replacement is never looked at again. */
function findMatches(source: string, rules: Rules): Match[] {
	if (rules.next.size === 0) return []
	const text = glyphs(source)
	const matches: Match[] = []
	let at = 0
	while (at < text.length) {
		if (!isBoundary(text, at)) {
			at++
			continue
		}
		let start = at
		let rule = ruleAt(text, at, rules)
		let hyphen = ''
		const prefixed = HEBREW.test(text[at].key) ? prefixedRuleAt(text, at, rules) : undefined
		if (prefixed && (!rule || prefixed.start + prefixed.rule.keys.length > at + rule.keys.length)) {
			;({ rule, start } = prefixed)
			// Hebrew sets a prefix apart from a word in another script: ב-Kubernetes.
			if (!prefixed.quoted && HEBREW.test(text[start].key) && WORD.test(rule.to) && !HEBREW.test(rule.to)) hyphen = '-'
		}
		if (!rule) {
			at++
			continue
		}
		at = start + rule.keys.length
		const match = { from: text[start].from, to: text[at - 1].to, text: hyphen + rule.to }
		if (source.slice(match.from, match.to) !== match.text) matches.push(match)
	}
	return matches
}

/** `text` from `from` to `to` with the matches inside it replaced. */
function rewrite(text: string, matches: Match[], from = 0, to = text.length): string {
	let result = ''
	let at = from
	for (const match of matches) {
		result += text.slice(at, match.from) + match.text
		at = match.to
	}
	return result + text.slice(at, to)
}

/** New text for the time some words took: word for word when the count is the same, else shared out by length. */
function retime(text: string, words: Word[]): Word[] {
	const parts = text.match(/\s*\S+/g) ?? []
	const lead = /^\s*/.exec(words[0].text)?.[0] ?? ''
	const trail = /\s*$/.exec(words[words.length - 1].text)?.[0] ?? ''
	const { start } = words[0]
	const { stop } = words[words.length - 1]
	const length = parts.reduce((sum, part) => sum + part.length, 0)
	let passed = 0
	return parts.map((part, k) => {
		const begins = Math.round(start + ((stop - start) * passed) / length)
		passed += part.length
		const ends = Math.round(start + ((stop - start) * passed) / length)
		const times = parts.length === words.length ? { start: words[k].start, stop: words[k].stop } : { start: begins, stop: ends }
		return { ...times, text: (k === 0 ? lead : '') + part + (k === parts.length - 1 ? trail : '') }
	})
}

/** The segment's words spelling its new text. Words no replacement touched keep their own times. */
function rewriteWords(segment: Segment, matches: Match[]): Word[] | undefined {
	const ranges = wordRanges(segment)
	const words = segment.words?.filter((word) => word.text.trim())
	if (!ranges || !words) return undefined
	const result: Word[] = []
	let next = 0
	for (let first = 0; first < ranges.length; first++) {
		let last = first
		let end = next
		// A replacement can cover several words, and a word can hold the end of one and the start of another.
		while (end < matches.length && matches[end].from < ranges[last].to) {
			while (last + 1 < ranges.length && ranges[last + 1].from < matches[end].to) last++
			end++
		}
		if (end === next) {
			result.push(words[first])
			continue
		}
		const text = rewrite(segment.text, matches.slice(next, end), ranges[first].from, ranges[last].to)
		result.push(...retime(text, words.slice(first, last + 1)))
		next = end
		first = last
	}
	return result
}

/** Plain text, for dictation. */
export function applyDictionaryToText(text: string, entries: DictionaryEntry[]): string {
	return rewrite(text, findMatches(text, rulesOf(entries)))
}

/** Lines as the engine sent them. Times and speakers stay; a line with nothing to replace is returned as it is. */
export function applyDictionary(segments: Segment[], entries: DictionaryEntry[]): Segment[] {
	const rules = rulesOf(entries)
	if (rules.next.size === 0) return segments
	return segments.map((segment) => {
		const matches = findMatches(segment.text, rules)
		if (matches.length === 0) return segment
		const { words, ...rest } = segment
		const changed: Segment = { ...rest, text: rewrite(segment.text, matches) }
		const rewritten = words && rewriteWords(segment, matches)
		return rewritten ? { ...changed, words: rewritten } : changed
	})
}
