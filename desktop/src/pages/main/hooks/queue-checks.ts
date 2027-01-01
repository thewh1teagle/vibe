import { toast } from 'sonner'
import { preflight, type Preflight } from '~/lib/run-preflight'
import type { Preference } from '~/providers/preference'
import { engineOptions, readModelMetadata } from './queue-engine'
import type { JobOptions } from './queue-types'

const TOAST = { position: 'bottom-center', duration: 8000 } as const

/**
 * Checks the files of one run against the model it loads. Each file has its own language and
 * options, so each is checked by those, once for every combination: what the user has to know is
 * said once, and a download that failed is not tried again for every file.
 */
export function createChecks(current: Preference, signal: AbortSignal) {
	const results = new Map<string, Promise<Preflight>>()
	let metadata: ReturnType<typeof readModelMetadata> | undefined

	async function run(options: JobOptions) {
		metadata ??= readModelMetadata(current)
		const notice = (message: string) => toast.warning(message, { id: message, ...TOAST })
		const checked = await preflight({ ...current, ...options, modelMetadata: await metadata }, notice, signal)
		if ('stop' in checked && !signal.aborted) toast.error(checked.stop, { id: checked.stop, ...TOAST })
		return checked
	}

	function check(options: JobOptions) {
		const key = JSON.stringify([options.modelOptions.lang, options.stableTimestampsEnabled])
		const known = results.get(key) ?? run(options)
		results.set(key, known)
		return known
	}

	return {
		/** Why the model cannot run a file with these options, or null when it can. */
		async problem(options: JobOptions) {
			const checked = await check(options)
			return 'stop' in checked ? checked.stop : null
		},
		/** The file's own options as the engine takes them, without what the check had to leave out. */
		async request(options: JobOptions, modelsFolder: string) {
			const checked = await check(options)
			if ('stop' in checked) throw new Error(checked.stop)
			const { modelMetadata, stableTimestampsEnabled } = checked.preference
			return engineOptions({ ...options, stableTimestampsEnabled }, modelMetadata?.capabilities, modelsFolder)
		},
	}
}
