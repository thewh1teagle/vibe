import type { LanguageOption } from '~/components/LanguageCombobox'
import { catalogLanguages } from './models'

/** Every language Whisper, the multilingual model in the catalog, was trained on. */
const whisperLanguages =
	'af am ar as az ba be bg bn bo br bs ca cs cy da de el en es et eu fa fi fo fr gl gu ha haw he hi hr ht hu hy id is it ja jv ka kk km kn ko la lb ln lo lt lv mg mi mk ml mn mr ms mt my ne nl nn no oc pa pl ps pt ro ru sa sd si sk sl sn so sq sr su sv sw ta te tg th tk tl tr tt uk ur uz vi yi yo yue zh'.split(
		' ',
	)

/** Everything Vibe can transcribe. The models page lists only the languages that have models of their own. */
export const supportedLanguages = [...new Set([...whisperLanguages, ...catalogLanguages])]

export function languageName(locale: string, code: string) {
	try {
		return new Intl.DisplayNames([locale], { type: 'language' }).of(code) ?? code
	} catch {
		return code
	}
}

/** Each language in the site's language, findable by its English name and by its own. */
export function languageOptions(codes: string[], locale: string): LanguageOption[] {
	return codes
		.map((code) => ({
			code,
			label: languageName(locale, code),
			keywords: [languageName('en', code), languageName(code, code)],
		}))
		.sort((a, b) => a.label.localeCompare(b.label, locale))
}
