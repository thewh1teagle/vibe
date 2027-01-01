import { describe, expect, it } from 'vitest'
import { markBreaks, splitAtBreaks } from './line-breaks'

/** The lines `text` would fall into if every allowed break were taken. */
const pieces = (text: string) =>
	markBreaks(text)
		.split('\u00ad')
		.map((piece) => piece.split('\u00a0').join(' '))

describe('line breaks', () => {
	it('breaks between Japanese characters, but not before or after the wrong punctuation', () => {
		expect(pieces('長い文、「ショート」です。')).toEqual(['長', 'い', '文、', '「ショー', 'ト」', 'で', 'す。'])
	})

	it('keeps foreign words whole and breaks after spaces', () => {
		expect(pieces('OpenAI は2022年')).toEqual(['OpenAI ', 'は', '2022', '年'])
		expect(pieces('слово, и ещё')).toEqual(['слово, ', 'и ', 'ещё'])
	})

	it('finds words in Thai', () => {
		expect(pieces('สวัสดีชาวโลก').length).toBeGreaterThan(1)
		expect(pieces('สวัสดีชาวโลก').join('')).toBe('สวัสดีชาวโลก')
	})

	it('hands react-pdf an empty part, which breaks without a hyphen', () => {
		expect(splitAtBreaks(markBreaks('日本'))).toEqual(['日', '', '本'])
		expect(splitAtBreaks(markBreaks('a b'))).toEqual(['a ', '', 'b'])
		// A stretchable space would win over every other break.
		expect(splitAtBreaks('\u00a0')[0].trim()).not.toBe('')
	})
})
