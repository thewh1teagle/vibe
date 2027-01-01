import { invoke } from '@tauri-apps/api/core'
import { emit } from '@tauri-apps/api/event'
import { getLocale } from '~/paraglide/runtime.js'
import { m } from '~/paraglide/messages.js'
import type { Preference } from '~/providers/preference'
import { vadModelFilename } from './config'
import { downloadModel, getModelsFolder, isModelFileUsable, supportedLanguage, type ModelMetadata } from './model'
import { bundledHelperModel } from './model-catalog-source'

/** What a run depends on, checked before the model is loaded instead of failing on every file. */
export type Preflight =
	/** The run may start, with these settings. */
	| { preference: Preference }
	/** It cannot work; the sentence says why and what to do. */
	| { stop: string }

/** Download the VAD file when it is missing or damaged. It is under 1 MB and the run cannot do without it. */
async function ensureVadModel(notice: (message: string) => void, signal?: AbortSignal) {
	let cancel = () => {}
	try {
		const path = `${await getModelsFolder()}/${vadModelFilename}`
		if (await isModelFileUsable(path)) return true
		if (signal?.aborted) return false
		notice(m.downloadingVadModel())
		const { url, size, sha256 } = bundledHelperModel('vad')
		// Offline, the download retries for a minute and a half: a cancel must not wait for that.
		const cancelled = new Promise<null>((resolve) => {
			cancel = () => {
				// By name: a model the user is downloading meanwhile goes on.
				void emit('abort_download', vadModelFilename)
				resolve(null)
			}
		})
		signal?.addEventListener('abort', cancel)
		return (await Promise.race([downloadModel({ url, size, sha256 }, { replacePath: path }), cancelled])) !== null
	} catch (error) {
		console.error('the VAD model is not available:', error)
		return false
	} finally {
		signal?.removeEventListener('abort', cancel)
	}
}

function languageName(code: string) {
	try {
		return new Intl.DisplayNames([getLocale()], { type: 'language' }).of(code) ?? code
	} catch {
		return code
	}
}

/**
 * Check the language and the VAD file against the selected model. Anything the run does differently
 * from the settings is told through `notice`; the saved settings are left as they are. Aborting
 * `signal` ends a download in progress; what needed it counts as unavailable.
 */
export async function preflight(preference: Preference, notice: (message: string) => void, signal?: AbortSignal): Promise<Preflight> {
	// Right after launch the metadata may not have been read yet.
	const modelMetadata =
		preference.modelMetadata ??
		(await invoke<ModelMetadata | null>('get_model_metadata', { modelPath: preference.modelPath }).catch((error) => {
			console.error('failed to read model metadata:', error)
			return null
		}))
	const capabilities = modelMetadata?.capabilities
	let ready = { ...preference, modelMetadata }

	const { lang } = preference.modelOptions
	if (capabilities && supportedLanguage(lang, capabilities) === null) {
		const language = languageName(lang)
		if (!capabilities.language_detection) return { stop: m.languageNotSupported({ language }) }
		notice(m.languageNotSupportedAuto({ language }))
	}

	const requiresVad = capabilities?.requires_vad ?? false
	if ((requiresVad || preference.stableTimestampsEnabled) && !(await ensureVadModel(notice, signal))) {
		if (requiresVad) return { stop: m.vadModelUnavailable() }
		if (signal?.aborted) return { preference: ready }
		notice(m.stableTimestampsSkipped())
		ready = { ...ready, stableTimestampsEnabled: false }
	}
	return { preference: ready }
}
