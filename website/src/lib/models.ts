/**
 * The model catalog shown on /models. The one source is `website/public/models.json`, which is
 * also served as-is for the desktop app to fetch; the page bundles the same file (see `modelCatalog` in
 * vite.config.ts).
 */
import catalog from 'virtual:model-catalog'

export const tags = ['recommended', 'accurate', 'fast', 'small', 'dictation'] as const
export type Tag = (typeof tags)[number]

export interface Model {
	id: string
	name: string
	/** ISO 639-1 codes, or `['*']` for a multilingual model. */
	languages: string[]
	tags: Tag[]
	/** Languages it is recommended for ahead of any model with the `recommended` tag, which covers all of a model's languages. */
	recommendedFor?: string[]
	publisher: { name: string; url: string }
	license: string
	/** The one file Install downloads. */
	url: string
	/** Other addresses of the same file (same `sha256`); the app falls back to them in order. */
	mirrors?: string[]
	size: number
	sha256: string
	/** First app version able to run it; absent when every supported version can. */
	minAppVersion?: string
	/** Locale code to text. `en-US` is always there. */
	description: Record<string, string>
	/**
	 * Published error rates, shown by the desktop app (`model-accuracy.ts`). Every model of a language must come from the
	 * same source and `tests`, and a model trained on a test gets no number for it. Read on 2027-01-01 from the
	 * ivrit.ai leaderboard (CC BY 4.0) and Open ASR v1.24.0.
	 */
	accuracy?: {
		source: { name: string; url: string }
		/** The test sets, by the names the source uses. */
		tests: string[]
		/** The numbers are our mean of `tests`; the source does not show them. */
		ourAverage?: true
		speech: 'natural' | 'mixed' | 'phone' | 'read'
		unit: 'words' | 'characters'
		/** Language code to errors per 100 words or characters. */
		errors: Record<string, number>
	}[]
}

/** The picker's value for "show me the multilingual models". */
export const ANY_LANGUAGE = 'any'

export const models = catalog.models

const isMultilingual = (model: Model) => model.languages.includes('*')

/** Every language at least one model is made for, in no particular order. */
export const catalogLanguages = [...new Set(models.flatMap((model) => model.languages.filter((code) => code !== '*')))]

function recommendedFirst(list: Model[]) {
	return [...list.filter((model) => model.tags.includes('recommended')), ...list.filter((model) => !model.tags.includes('recommended'))]
}

export interface ModelGroups {
	/** The single model to lift, always the first of `first`. */
	top: Model | undefined
	/** The cards above the divider. */
	first: Model[]
	/** The cards below it; no divider when empty. */
	rest: Model[]
	/** What the divider says about `rest`: they work in every language, or each is for specific ones. */
	divider: 'every' | 'specific'
}

/**
 * For a language: its recommended model leads (the language's own, else the multilingual one),
 * then the language's other models, then the remaining multilingual ones under the divider.
 * For "any language": the multilingual models with the recommended one leading, then the
 * language-limited models under the divider, without TinyASR's dozens of files: each is one
 * language or a few, and choosing the language finds it. Within a group the catalog's order is kept.
 */
export function modelsFor(language: string): ModelGroups {
	const multilingual = recommendedFirst(models.filter(isMultilingual))
	if (language === ANY_LANGUAGE) {
		const top = multilingual.find((model) => model.tags.includes('recommended'))
		return { top, first: multilingual, rest: models.filter((model) => !isMultilingual(model) && !model.id.startsWith('tinyasr-')), divider: 'specific' }
	}
	const specific = recommendedFirst(models.filter((model) => model.languages.includes(language)))
	const top =
		specific.find((model) => model.recommendedFor?.includes(language)) ?? [...specific, ...multilingual].find((model) => model.tags.includes('recommended'))
	const others = (list: Model[]) => list.filter((model) => model !== top)
	return { top, first: [...(top ? [top] : []), ...others(specific)], rest: others(multilingual), divider: 'every' }
}

/** The picker's starting point: the language the site is shown in when the catalog knows it. */
export function defaultLanguage(locale: string) {
	const language = locale.split('-')[0].toLowerCase()
	return catalogLanguages.includes(language) ? language : ANY_LANGUAGE
}

/** Reads `?lang=`; anything the catalog has no models for is ignored. */
export function languageFromParam(param: string | null) {
	const wanted = param?.toLowerCase()
	if (!wanted) return null
	return wanted === ANY_LANGUAGE || catalogLanguages.includes(wanted) ? wanted : null
}

/**
 * The link that opens a model in the app. The address goes in as-is: on macOS the app takes
 * everything after the prefix verbatim, so an encoded address would be downloaded encoded.
 */
export function deepLink(url: string) {
	return `vibe://download/?url=${url}`
}

/** The description in this locale, else in the same language, else in English. */
export function describe(model: Model, locale: string): { text: string; locale: string } {
	const language = locale.split('-')[0]
	const found = model.description[locale] ? locale : Object.keys(model.description).find((code) => code.split('-')[0] === language)
	const used = found ?? 'en-US'
	return { text: model.description[used], locale: used }
}

/** Whether the model asks for an app version newer than the one the site hands out today. */
export function needsNewerApp(model: Model, latestVersion: string) {
	if (!model.minAppVersion) return false
	const wanted = model.minAppVersion.split('.').map(Number)
	const latest = latestVersion.split('.').map(Number)
	for (let i = 0; i < 3; i++) if ((wanted[i] ?? 0) !== (latest[i] ?? 0)) return (wanted[i] ?? 0) > (latest[i] ?? 0)
	return false
}

export function formatSize(bytes: number, locale: string) {
	const [value, unit, digits] = bytes >= 1e9 ? [bytes / 1e9, 'gigabyte', 1] : [bytes / 1e6, 'megabyte', 0]
	try {
		return new Intl.NumberFormat(locale, { style: 'unit', unit, maximumFractionDigits: digits }).format(value)
	} catch {
		return `${value.toFixed(digits)} ${unit === 'gigabyte' ? 'GB' : 'MB'}`
	}
}
