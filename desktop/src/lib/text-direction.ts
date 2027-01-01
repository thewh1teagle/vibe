type Direction = 'ltr' | 'rtl'

const RTL_LETTER = /[\p{Script=Hebrew}\p{Script=Arabic}\p{Script=Syriac}\p{Script=Thaana}\p{Script=Nko}\p{Script=Adlam}]/u

/**
 * The `dir` of one line, so its punctuation sits at its own end whatever the page around it reads.
 * Its first letter decides ("auto"), except that a page set to right-to-left also claims the mixed
 * lines: "Vibe הוא כלי." starts with a Latin word and is still a Hebrew sentence.
 */
export function lineDirection(text: string, page: Direction): 'rtl' | 'auto' {
	return page === 'rtl' && RTL_LETTER.test(text) ? 'rtl' : 'auto'
}
