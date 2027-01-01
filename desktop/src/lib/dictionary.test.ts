import { describe, expect, it } from 'vitest'
import { applyDictionary, applyDictionaryToText, dictionaryKey, validEntries, type DictionaryEntry } from './dictionary'
import type { Segment } from './transcript'
import { toSentences } from './transcript-grouping'

const entries = (...pairs: [string, string][]): DictionaryEntry[] => pairs.map(([from, to]) => ({ from, to }))
const write = (text: string, ...pairs: [string, string][]) => applyDictionaryToText(text, entries(...pairs))

describe('whole words in any case', () => {
	it.each([
		['I use VIBE, vibe and Vibe.', 'vibe', 'Vibe!', 'I use Vibe!, Vibe! and Vibe!.'],
		['vibes revibe vibe2 my_vibe', 'vibe', 'X', 'vibes revibe vibe2 my_vibe'],
		['Это КУБЕР, кубера нет', 'кубер', 'Kubernetes', 'Это Kubernetes, кубера нет'],
		['élan café', 'lan', 'X', 'élan café'],
		['cafe\u0301 noir', 'CAFÉ', 'Café', 'Café noir'],
		['İstanbul ISTANBUL', 'istanbul', 'İst', 'İst İst'],
		['ΟΔΟΣ', 'οδος', 'Οδός', 'Οδός'],
		['(anna) "anna" anna? anna-maria', 'anna', 'Hannah', '(Hannah) "Hannah" Hannah? Hannah-maria'],
		["Anna's and Anna’s l'anna", 'anna', 'Hannah', "Hannah's and Hannah’s l'Hannah"],
		["don't don’t Don", 'don', 'Dawn', "don't don’t Dawn"],
		["Anna's it's I'm we'll s", 's', 'S', "Anna's it's I'm we'll S"],
		["It's it", 'it', 'IT', "It's IT"],
		["we'll they'll ll", 'll', 'LL', "we'll they'll LL"],
		["l'orange d'or l", 'l', 'L', "l'orange d'or L"],
		["o'brien o", 'o', 'O', "o'brien O"],
		['5 3.5 5.3 1,500 5:30 5/10 5-6 .5 (5), 5.', '5', 'five', 'five 3.5 5.3 1,500 5:30 5/10 5-6 .5 (five), five.'],
		['gpt 4 gpt 4.5 gpt-4', 'gpt 4', 'GPT-4', 'GPT-4 gpt 4.5 gpt-4'],
		['v 3.5 3.5.1 13.5', '3.5', 'X', 'v X 3.5.1 13.5'],
		["м'ята ята", 'ята', 'X', "м'ята X"],
	])('%s', (text, from, to, expected) => expect(write(text, [from, to])).toBe(expected))
})

describe('phrases and order', () => {
	it('matches a phrase over any whitespace', () => {
		expect(write('the Cooper \n netties cluster, cooper', ['cooper netties', 'Kubernetes'])).toBe('the Kubernetes cluster, cooper')
	})
	it('prefers the longest entry, whatever the order', () => {
		expect(write('new york times and new york', ['new york', 'NYC'], ['New York Times', 'NYT'])).toBe('NYT and NYC')
	})
	it('never replaces a replacement', () => {
		expect(write('a b', ['a', 'b'], ['b', 'a'])).toBe('b a')
		expect(write('jon', ['jon', 'jon jon'])).toBe('jon jon')
	})
	it('lets the newest of two entries for the same words win', () => {
		expect(write('jon', ['Jon', 'John'], ['jon', 'Jonathan'])).toBe('John')
	})
})

describe('what the user may type', () => {
	it('ignores empty entries and fixes only the case of an identical one', () => {
		expect(write('a  b', ['', 'x'], ['  ', 'x'], ['a', ' '], ['\u200e', 'x'])).toBe('a  b')
		expect(write('IPHONE iPhone', ['iPhone', 'iPhone'])).toBe('iPhone iPhone')
	})
	it('takes regex characters and $ literally', () => {
		expect(write('c++ and c, a.b axb (x)', ['C++', '$& $1'], ['a.b', '\\d'], ['(x)', '[y]'])).toBe('$& $1 and c, \\d axb [y]')
		expect(write('.net asp.net', ['.net', '.NET'])).toBe('.NET asp.NET')
	})
	it('trims the ends and keeps the inside', () => {
		expect(write('foo bar', [' foo ', ' F  oo '])).toBe('F  oo bar')
	})
	it('drops anything in the config file that is not an entry', () => {
		expect(validEntries([{ from: 'a', to: 'b' }, null, 'x', { from: 'a' }, { from: 1, to: 'b' }])).toEqual([{ from: 'a', to: 'b' }])
		expect(validEntries({ a: 'b' })).toEqual([])
	})
	it('knows two spellings of the same words', () => {
		expect(dictionaryKey(' Cooper  NETTIES')).toBe(dictionaryKey('cooper netties'))
		expect(dictionaryKey('צה״ל')).toBe(dictionaryKey('צה"ל'))
	})
})

describe('Hebrew', () => {
	it.each([
		['קוברנטיס, בקוברנטיס וכשהקוברנטיס', 'קוברנטיס', 'קוברנטס', 'קוברנטס, בקוברנטס וכשהקוברנטס'],
		['עובדים בקוברנטיס', 'קוברנטיס', 'Kubernetes', 'עובדים ב-Kubernetes'],
		['קוברנטיס ב-קוברנטיס', 'קוברנטיס', 'Kubernetes', 'Kubernetes ב-Kubernetes'],
		['מקוברנטיסים גקוברנטיס', 'קוברנטיס', 'X', 'מקוברנטיסים גקוברנטיס'],
		['בkubernets', 'Kubernets', 'Kubernetes', 'בKubernetes'],
		['כלב ולב', 'לב', 'X', 'כלב ולב'],
		['שרון וברון, רון', 'רון', 'Ron', 'שרון וברון, Ron'],
		['לירון ירון', 'ירון', 'Yaron', 'לירון Yaron'],
		['שרון כהן ורון כהן', 'רון כהן', 'Ron Cohen', 'שרון כהן ורון כהן'],
		['משפחות מכתבים', 'שפחות', 'X', 'משפחות מכתבים'],
		['צה״ל צה"ל', 'צה"ל', 'צבא', 'צבא צבא'],
		['ארה"ב ארה״ב ארה', 'ארה', 'X', 'ארה"ב ארה״ב X'],
		["ג׳ורג׳ וג'ורג' ", "ג'ורג'", 'George', "George וג'ורג' "],
		['ב"ויבי" וה״ויבי״ "ויבי"', 'ויבי', 'Vibe', 'ב"Vibe" וה״Vibe״ "Vibe"'],
		['שָׁלוֹם', 'שלום', 'Shalom', 'Shalom'],
	])('%s', (text, from, to, expected) => expect(write(text, [from, to])).toBe(expected))

	it('prefers an entry that spells the prefix itself', () => {
		expect(write('בקוברנטיס וקוברנטיס', ['בקוברנטיס', 'on Kubernetes'], ['קוברנטיס', 'K8s'])).toBe('on Kubernetes ו-K8s')
	})
})

describe('languages without spaces', () => {
	it.each([
		['今日は東京都庁へ', '東京都', '東京', '今日は東京庁へ'],
		['これはバイブです', 'バイブ', 'Vibe', 'これはVibeです'],
		['サーバーとサーバ', 'サーバ', 'X', 'サーバーとX'],
		['私はvibeを使う', 'VIBE', 'Vibe', '私はVibeを使う'],
		['我用酷伯内提斯。', '酷伯内提斯', 'Kubernetes', '我用Kubernetes。'],
		['ฉันใช้ไวบ์ทุกวัน', 'ไวบ์', 'Vibe', 'ฉันใช้Vibeทุกวัน'],
		['กี', 'ก', 'X', 'กี'],
	])('%s', (text, from, to, expected) => expect(write(text, [from, to])).toBe(expected))
})

describe('lines with word times and speakers', () => {
	const line = (words: string[], speaker?: number): Segment => ({
		start: 0,
		stop: words.length * 10,
		text: words.join(''),
		...(speaker === undefined ? {} : { speaker }),
		words: words.map((text, k) => ({ start: k * 10, stop: k * 10 + 10, text })),
	})
	const spelled = (segment: Segment) => segment.words?.map((word) => word.text).join('')

	it('leaves everything alone without entries, and a line without a match', () => {
		const segments = [line([' hello'])]
		expect(applyDictionary(segments, [])).toBe(segments)
		expect(applyDictionary(segments, entries(['x', 'y']))[0]).toBe(segments[0])
	})
	it('joins several words into one with their whole time', () => {
		const [result] = applyDictionary([line([' the', ' cooper', ' net', 'ties,', ' yes'], 1)], entries(['cooper netties', 'Kubernetes']))
		expect(result).toEqual({
			start: 0,
			stop: 50,
			speaker: 1,
			text: ' the Kubernetes, yes',
			words: [
				{ start: 0, stop: 10, text: ' the' },
				{ start: 10, stop: 40, text: ' Kubernetes,' },
				{ start: 40, stop: 50, text: ' yes' },
			],
		})
	})
	it('keeps the times word for word when the count is the same, and shares them out when it is not', () => {
		const [same] = applyDictionary([line([' jon', ' smyth'])], entries(['jon smyth', 'John Smith']))
		expect(same.words).toEqual([
			{ start: 0, stop: 10, text: ' John' },
			{ start: 10, stop: 20, text: ' Smith' },
		])
		const [more] = applyDictionary([line([' bengurion'])], entries(['bengurion', 'Ben Gurion']))
		expect(more.words).toEqual([
			{ start: 0, stop: 3, text: ' Ben' },
			{ start: 3, stop: 10, text: ' Gurion' },
		])
	})
	it('handles two replacements that share a word', () => {
		const [result] = applyDictionary([line([' a', ' b-c', ' d', ' e'])], entries(['a b', 'X'], ['c d', 'Y']))
		expect(result.text).toBe(' X-Y e')
		expect(result.words).toEqual([
			{ start: 0, stop: 30, text: ' X-Y' },
			{ start: 30, stop: 40, text: ' e' },
		])
	})
	it('drops word times that did not spell the text to begin with', () => {
		const [result] = applyDictionary([{ ...line([' other']), text: 'vibe' }], entries(['vibe', 'Vibe']))
		expect(result).toEqual({ start: 0, stop: 10, text: 'Vibe' })
	})
	it('still splits into sentences by word times', () => {
		const segments = applyDictionary([line([' cooper', ' netties.', ' Next', ' one.'])], entries(['cooper netties', 'Kubernetes']))
		expect(toSentences(segments).map(({ text, start }) => [text, start])).toEqual([
			['Kubernetes.', 0],
			['Next one.', 20],
		])
	})
	it('takes characters timed one by one', () => {
		const [result] = applyDictionary([line(['こ', 'れ', 'バ', 'イ', 'ブ', 'だ'])], entries(['バイブ', 'Vibe']))
		expect(result.words?.map((word) => word.text)).toEqual(['こ', 'れ', 'Vibe', 'だ'])
		expect(spelled(result)).toBe(result.text)
	})
	it('is quick with hundreds of entries on hours of speech', () => {
		const dictionary = entries(...Array.from({ length: 800 }, (_, k): [string, string] => [`cooper name${k} here`, `N${k}`]))
		const segments = Array.from({ length: 6000 }, (_, k) => line(` so we met cooper name${k % 900} here and talked about it`.split(/(?= )/)))
		const started = performance.now()
		const result = applyDictionary(segments, dictionary)
		expect(performance.now() - started).toBeLessThan(2000)
		expect(result[1].text).toBe(' so we met N1 and talked about it')
		expect(result.every((segment) => spelled(segment) === segment.text)).toBe(true)
	})
})
