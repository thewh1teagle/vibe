/** How many mistakes a model makes in one language, as measured by `scripts/model_accuracy.py`. */
export interface LanguageAccuracy {
	/** Errors are counted in words, or in characters for languages that do not write words apart. */
	metric: 'wer' | 'cer'
	/** Errors per 100 words or characters. */
	errors: number
	/** The 95% interval around `errors`. Two models whose intervals overlap may be equally good. */
	low: number
	high: number
	recordings: number
}

/** Language code to its measurement. Comparable between models of one language, never between languages. */
export type ModelAccuracy = Record<string, LanguageAccuracy>

/** The only test the app knows how to describe: clean, read-aloud sentences. */
const TEST = 'fleurs'

function isRecord(value: unknown): value is Record<string, unknown> {
	return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function normalizeLanguage(value: unknown): LanguageAccuracy | null {
	if (!isRecord(value) || (value.metric !== 'wer' && value.metric !== 'cer')) return null
	const { metric, errors, low, high, recordings } = value
	if (![errors, low, high, recordings].every((number) => typeof number === 'number' && Number.isFinite(number) && number >= 0)) return null
	const entry = { metric, errors, low, high, recordings } as LanguageAccuracy
	return entry.low <= entry.errors && entry.errors <= entry.high && entry.recordings > 0 ? entry : null
}

/**
 * The catalog's `accuracy` field. It names the file it was measured on: once the model's own hash
 * moves on, the numbers describe something else and are dropped.
 */
export function normalizeAccuracy(value: unknown, sha256: string | undefined): ModelAccuracy {
	if (!isRecord(value) || value.test !== TEST || !sha256 || value.sha256 !== sha256 || !isRecord(value.languages)) return {}
	return Object.fromEntries(
		Object.entries(value.languages).flatMap(([language, body]) => {
			const entry = /^[a-z]{2,3}$/.test(language) ? normalizeLanguage(body) : null
			return entry ? [[language, entry]] : []
		}),
	)
}
