/** What the test recordings sound like. It changes the numbers more than the choice of model does. */
const SPEECH = ['natural', 'mixed', 'phone', 'read'] as const

/** A published estimate of how many mistakes a model makes in one language. */
export interface LanguageAccuracy {
	/** Errors per 100 words, or per 100 characters for languages that do not write words apart. */
	errors: number
	unit: 'words' | 'characters'
	/** `mixed` is everyday speech averaged over podcasts, voice messages and calls, which differ a lot. */
	speech: (typeof SPEECH)[number]
	/** The test sets, by the names the source uses. */
	tests: string[]
	/** The number is our mean of `tests`; the source does not show it. */
	ourAverage: boolean
	source: { name: string; url: string }
}

/** By language code. Comparable between models of one language, never between languages. */
export type ModelAccuracy = Record<string, LanguageAccuracy>

function isRecord(value: unknown): value is Record<string, unknown> {
	return typeof value === 'object' && value !== null && !Array.isArray(value)
}

/** The catalog's `accuracy` field: one entry per source and kind of speech. An entry this app cannot describe is dropped. */
export function normalizeAccuracy(value: unknown): ModelAccuracy {
	const result: ModelAccuracy = {}
	for (const entry of Array.isArray(value) ? value : []) {
		if (!isRecord(entry) || !isRecord(entry.source) || !isRecord(entry.errors)) continue
		const { name, url } = entry.source
		const speech = SPEECH.find((kind) => kind === entry.speech)
		const unit = entry.unit === 'words' || entry.unit === 'characters' ? entry.unit : null
		const tests = Array.isArray(entry.tests) ? entry.tests.filter((test): test is string => typeof test === 'string' && !!test.trim()) : []
		if (!speech || !unit || tests.length === 0 || typeof name !== 'string' || !name.trim() || typeof url !== 'string' || !url.startsWith('https://'))
			continue
		for (const [language, errors] of Object.entries(entry.errors)) {
			if (!/^[a-z]{2,3}$/.test(language) || typeof errors !== 'number' || !(errors >= 0 && errors <= 100)) continue
			result[language] = { errors, unit, speech, tests, ourAverage: entry.ourAverage === true, source: { name, url } }
		}
	}
	return result
}
