import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { flushSync } from 'react-dom'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import { trackFasterModel } from '~/lib/analytics'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { readConfig, usePersisted } from '~/lib/config-store'
import { findFasterModel, hasRecovered, isSlow, type FasterModelOffer } from '~/lib/faster-model'
import { getVersionNumber } from '~/lib/logs'
import { getMediaDurationSeconds } from '~/lib/media'
import { downloadErrorMessage, languageForModel, listInstalledModels } from '~/lib/model'
import { installedFilename, supportedModels, toIsoLanguage, type CatalogModel } from '~/lib/model-catalog'
import { bundledCatalog } from '~/lib/model-catalog-source'
import { cancelInstall, installCatalogModel, useInstallState } from '~/lib/model-install'
import { usePreferenceProvider } from '~/providers/preference'
import { jobOptions, readModelMetadata } from './queue-engine'
import type { JobOptions, TranscribeQueue } from './queue-types'

/** "Start over" appears where "Use" was: the second half of a double click must not stop the run. */
const DOUBLE_CLICK_MS = 600

const NONE: string[] = []

interface Offer extends FasterModelOffer {
	/** The slow model's file, as the running file was queued with it. */
	slowPath: string
	language: string
	/** Where the faster model already is, or null when it has to be downloaded. */
	path: string | null
}

/** The choices of a file other than its model. Each model has its own code for the same language. */
function otherChoices({ modelOptions, diarizeEnabled, stableTimestampsEnabled }: JobOptions) {
	return JSON.stringify([{ ...modelOptions, lang: toIsoLanguage(modelOptions.lang) }, diarizeEnabled, stableTimestampsEnabled])
}

export interface FasterModel {
	model: CatalogModel
	/** On disk already, so it is a switch and not a download. */
	installed: boolean
	/** Percent of its download, null while there is none. */
	progress: number | null
	/** It is selected, and new files will use it. */
	ready: boolean
	/** Another download is going on; there can only be one. */
	busy: boolean
	/** The user has it in front of them: from now on this slow model gets no other offer. */
	markShown: () => void
	accept: () => Promise<void>
	cancelDownload: () => void
	dismiss: () => void
	/** Stop the running file and transcribe it again with the faster model, when that changes nothing but the model. */
	startOver: (() => void) | null
}

/**
 * Offers a faster model while the running file is really slow. The run itself is never touched
 * unless the user asks to start over. `wholeMs` is how long the running file takes at its present pace.
 */
export function useFasterModel(queue: TranscribeQueue, wholeMs: number | null): FasterModel | null {
	const preference = usePreferenceProvider()
	const preferenceRef = useRef(preference)
	preferenceRef.current = preference
	const [offered, setOffered] = usePersisted<string[]>(CONFIG_KEYS.fasterModelOffered, NONE)
	const [version, setVersion] = useState('')
	const [length, setLength] = useState<{ path: string; seconds: number | null } | null>(null)
	const [offer, setOffer] = useState<Offer | null>(null)
	const [restarting, setRestarting] = useState<string | null>(null)
	const { active } = useInstallState()

	useEffect(() => void getVersionNumber().then(setVersion, () => undefined), [])
	const models = useMemo(() => supportedModels(bundledCatalog.models, version), [version])

	const job = queue.jobs.find((candidate) => candidate.status === 'running')
	const path = job?.path ?? null
	const options = job?.options
	const found = useMemo(() => findFasterModel(models, options), [models, options])
	// Another model chosen since is the user's own answer.
	const candidate = found && options?.modelPath === preference.modelPath && !offered.includes(found.from.id) ? found : null

	// The length is only read for a run that is measured and could lead to something.
	const needsLength = wholeMs !== null && (candidate !== null || offer !== null) && length?.path !== path
	useEffect(() => {
		if (!needsLength || !path) return
		let stale = false
		void getMediaDurationSeconds(path).then((seconds) => !stale && setLength({ path, seconds }))
		return () => {
			stale = true
		}
	}, [needsLength, path])

	const seconds = length?.path === path ? (length?.seconds ?? null) : null
	const timed = wholeMs !== null && seconds !== null
	const slow = timed && isSlow(wholeMs, seconds)
	const recovered = timed && hasRecovered(wholeMs, seconds)

	useEffect(() => {
		const slowPath = options?.modelPath
		if (!slow || !candidate || offer || !slowPath) return
		let stale = false
		void listInstalledModels()
			.then((files) => {
				if (stale) return
				const usable = files.filter((file) => file.valid)
				const name = installedFilename(
					models,
					candidate.to,
					usable.map((file) => file.name),
				)
				const installed = usable.find((file) => file.name === name)?.path ?? null
				setOffer({ ...candidate, slowPath, language: options.modelOptions.lang, path: installed })
			})
			.catch((error) => console.error('could not look for a faster model:', error))
		return () => {
			stale = true
		}
	}, [candidate, models, offer, options, slow])

	const downloading = offer !== null && active?.id === offer.to.id
	const ready = offer !== null && preference.modelPath === offer.path
	const outdated =
		offer !== null &&
		(!queue.running ||
			// The next file of a batch may ask for something else. Between two files there is none.
			(options !== undefined && (options.modelPath !== offer.slowPath || options.modelOptions.lang !== offer.language)) ||
			(!ready && (recovered || preference.modelPath !== offer.slowPath)))
	useEffect(() => {
		// A download the user asked for goes on, and says so while there is a run to say it beside.
		if (outdated && !downloading) setOffer(null)
	}, [downloading, outdated])

	// A cancelled file can only be queued again once the run has let go of it.
	const restartingJob = restarting === null ? undefined : queue.jobs.find((candidate) => candidate.id === restarting)
	useEffect(() => {
		if (restarting === null || restartingJob?.status === 'running' || queue.isAborting) return
		setRestarting(null)
		if (restartingJob?.status === 'cancelled') queue.retryJob(restarting)
	}, [queue, restarting, restartingJob])

	const remember = useCallback((id: string) => setOffered((ids) => (ids.includes(id) ? ids : [...ids, id])), [setOffered])
	const runningRef = useRef(queue.running)
	runningRef.current = queue.running
	const acceptingRef = useRef(false)
	const selectedAtRef = useRef(0)

	if (!offer) return null
	const kind = offer.path ? 'switch' : 'download'
	// The file runs again with the settings of now. In a batch the next file would start first, and keep its own model.
	const canStartOver = ready && !queue.batch && options !== undefined && otherChoices(options) === otherChoices(jobOptions(preference))

	/** The file, or null when it did not arrive; the reason is told. */
	async function download(model: CatalogModel) {
		try {
			const result = await installCatalogModel(model)
			if (result.status === 'installed') return result.path
			if (result.status === 'offline') toast.error(m.noConnection(), { position: 'bottom-center' })
			if (result.status === 'interrupted') toast.error(m.downloadConnectionLost(), { position: 'bottom-center' })
			if (result.status === 'unverified') toast.error(m.modelCatalogVerificationFailed(), { position: 'bottom-center' })
		} catch (error) {
			console.error('the faster model could not be downloaded:', error)
			toast.error(downloadErrorMessage(error), { position: 'bottom-center', duration: 15000 })
		}
		return null
	}

	async function accept() {
		if (!offer || ready || active || acceptingRef.current) return
		acceptingRef.current = true
		void trackFasterModel('ACCEPTED', kind)
		await select(offer).finally(() => (acceptingRef.current = false))
	}

	async function select(offer: Offer) {
		const target = offer.path ?? (await download(offer.to))
		if (!target) return
		if (!offer.path) preferenceRef.current.setModelDisplayNames((names) => ({ ...names, [target]: offer.to.name }))
		const metadata = await readModelMetadata({ ...preferenceRef.current, modelPath: target, modelMetadata: null })
		const { modelPath, modelOptions, setModelPath, setModelMetadata, setModelOptions } = preferenceRef.current
		// Chosen in the settings while this one was on its way: that is the later decision.
		// The saved setting counts too: this page may be closed by now, and no longer hear of a change.
		if (modelPath !== offer.slowPath || readConfig(CONFIG_KEYS.modelPath, modelPath) !== offer.slowPath) return
		const lang = metadata ? languageForModel(modelOptions.lang, metadata.capabilities) : modelOptions.lang
		if (lang !== modelOptions.lang) setModelOptions({ ...modelOptions, lang })
		setModelMetadata(metadata)
		// Before the setting changes, or for one render it would look like the user chose a third model.
		if (runningRef.current) flushSync(() => setOffer({ ...offer, path: target }))
		else toast.success(m.fasterModelReady({ model: offer.to.name }), { position: 'bottom-center' })
		selectedAtRef.current = performance.now()
		setModelPath(target)
	}

	return {
		model: offer.to,
		installed: offer.path !== null,
		progress: downloading ? (active?.progress ?? 0) : null,
		ready,
		busy: active !== null && !downloading,
		markShown: () => {
			if (readConfig(CONFIG_KEYS.fasterModelOffered, NONE).includes(offer.from.id)) return
			remember(offer.from.id)
			void trackFasterModel('SHOWN', kind)
		},
		accept,
		cancelDownload: () => void cancelInstall(),
		dismiss: () => {
			remember(offer.from.id)
			if (!ready) void trackFasterModel('DISMISSED', kind)
			setOffer(null)
		},
		startOver: canStartOver
			? () => {
					if (!job || performance.now() - selectedAtRef.current < DOUBLE_CLICK_MS) return
					setRestarting(job.id)
					queue.cancelCurrent()
				}
			: null,
	}
}
