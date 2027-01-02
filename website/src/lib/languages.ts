import type { LanguageOption } from '~/components/LanguageCombobox'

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
