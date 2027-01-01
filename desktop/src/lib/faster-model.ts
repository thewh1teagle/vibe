import type { Preference } from '~/providers/preference'
import type { LanguageAccuracy } from './model-accuracy'
import { ANY_LANGUAGE, installedFilename, toIsoLanguage, type CatalogModel } from './model-catalog'

/** When a run is slow enough to speak up, and which model to offer then. Where anything is unknown, nothing is offered. */

/** Really slow: the file takes at least this many times its own length. */
const SLOW = 2
/** An offer is taken back once the run is faster than this. Lower than `SLOW`, so that it does not flicker. */
const RECOVERED = 1.5
/** About as accurate: at most a fifth more errors than the model in use, on the same tests. */
const CLOSE = 1.2
/**
 * The catalog holds no measured speed. A model counts as faster when the catalog tags it `fast`, the
 * one in use is not, and its file is at most half as big: each word takes work in proportion to that.
 */
const SMALLER = 0.5

export const isSlow = (wholeMs: number, audioSeconds: number) => wholeMs >= SLOW * audioSeconds * 1000
export const hasRecovered = (wholeMs: number, audioSeconds: number) => wholeMs < RECOVERED * audioSeconds * 1000

const fileName = (path: string) => path.split(/[/\\]/).pop() ?? ''

/** Error rates say nothing about each other unless they come from the same tests. */
function sameTests(a: LanguageAccuracy, b: LanguageAccuracy) {
	return a.source.url === b.source.url && a.speech === b.speech && a.unit === b.unit && a.tests.join() === b.tests.join()
}

/** What a file is transcribed with, as far as it matters here. */
type RunOptions = Pick<Preference, 'modelPath' | 'modelOptions' | 'stableTimestampsEnabled'>

export interface FasterModelOffer {
	/** The slow model in use. */
	from: CatalogModel
	to: CatalogModel
}

/** The most accurate faster model for what this file is transcribed with, or null. */
export function findFasterModel(models: CatalogModel[], options: RunOptions | undefined): FasterModelOffer | null {
	if (!options?.modelPath) return null
	// The app is not told which language was detected, so with automatic detection it is not known.
	const language = toIsoLanguage(options.modelOptions.lang)
	if (!language) return null
	// The faster models cannot translate, take no prompt and do not wrap lines, and precise timestamps are slow by themselves.
	const { translate, init_prompt, max_sentence_len } = options.modelOptions
	if (translate || init_prompt?.trim() || max_sentence_len || options.stableTimestampsEnabled) return null

	const file = fileName(options.modelPath)
	const from = models.find((model) => installedFilename(models, model, [file]))
	const now = from?.accuracy[language]
	if (!from?.size || !now || from.tags.includes('fast')) return null
	const limit = { size: from.size * SMALLER, errors: now.errors * CLOSE }

	const errors = (model: CatalogModel) => model.accuracy[language].errors
	const [to] = models
		.filter((model) => {
			const accuracy = model.accuracy[language]
			if (!model.tags.includes('fast') || !model.size || model.size > limit.size) return false
			if (!model.languages.includes(language) && !model.languages.includes(ANY_LANGUAGE)) return false
			return accuracy && sameTests(accuracy, now) && accuracy.errors <= limit.errors
		})
		.sort((a, b) => errors(a) - errors(b))
	return to ? { from, to } : null
}
