import { event } from '@tauri-apps/api'
import { listen } from '@tauri-apps/api/event'
import * as dialog from '@tauri-apps/plugin-dialog'
import { useContext, useEffect, useRef, useState } from 'react'
import { toast as notify } from 'sonner'
import { m } from '~/paraglide/messages.js'
import { isNewerVersion } from '~/lib/version'
import { downloadWithFallback } from '~/lib/youtube-fallback'
import * as ytDlp from '~/lib/ytdlp'
import { ErrorModalContext } from '~/providers/error-modal'
import { usePreferenceProvider } from '~/providers/preference'
import { useToastProvider } from '~/providers/toast'

/** Used when GitHub cannot be reached and nothing was ever installed — bump it with each release. */
const FALLBACK_YTDLP_VERSION = '2026.08.19'

/** yt-dlp ships almost daily; asking GitHub more often than weekly only produces noise. */
const UPDATE_CHECK_INTERVAL_MS = 7 * 24 * 60 * 60 * 1000

/** Where a multi-link download is: which link is being fetched, out of how many. */
export interface DownloadBatch {
	index: number
	total: number
	url: string
}

export function useAudioDownload(transcribe: (paths: string[]) => Promise<void>) {
	const preference = usePreferenceProvider()
	const progressToast = useToastProvider()
	const { setState: setErrorModal } = useContext(ErrorModalContext)
	const [audioUrl, setAudioUrl] = useState('')
	const [downloadingAudio, setDownloadingAudio] = useState(false)
	const [ytdlpProgress, setYtDlpProgress] = useState<number | null>(null)
	/** Percent of the one-time download for YouTube links that failed without it; `null` when it is not running. */
	const [jsRuntimeProgress, setJsRuntimeProgress] = useState<number | null>(null)
	const [batch, setBatch] = useState<DownloadBatch | null>(null)
	/** Links waiting under the box, added by pasting several at once or with the add button. */
	const [queuedLinks, setQueuedLinks] = useState<string[]>([])
	const cancelYtDlpRef = useRef(false)
	const checkingYtDlpRef = useRef(false)
	const updatingYtDlpRef = useRef(false)
	/** The installed version, also right after an install in the middle of a run. */
	const ytDlpVersionRef = useRef(preference.ytDlpVersion)
	ytDlpVersionRef.current = preference.ytDlpVersion

	useEffect(() => {
		const unlisten = listen<number>('ytdlp-progress', ({ payload }) => {
			const progress = Math.ceil(payload)
			setYtDlpProgress((current) => (!current || progress > current ? progress : current))
		})
		const unlistenJsRuntime = listen<number>('js-runtime-progress', ({ payload }) => setJsRuntimeProgress(payload))
		return () => {
			unlisten.then((fn) => fn())
			unlistenJsRuntime.then((fn) => fn())
		}
	}, [])

	async function cancelYtDlpDownload() {
		cancelYtDlpRef.current = true
		event.emit('ytdlp-cancel')
		if (updatingYtDlpRef.current) event.emit('abort_download', ytDlp.getBinaryName())
	}

	/** Downloads the binary behind the shared progress toast. */
	async function replaceYtDlp(version: string) {
		try {
			progressToast.setMessage(m.downloadingYtdlp())
			progressToast.setProgress(0)
			progressToast.setOpen(true)
			await ytDlp.downloadYtDlp(version)
			preference.setYtDlpVersion(version)
			ytDlpVersionRef.current = version
			// The installed version is by definition not the one that was turned down.
			preference.setYtDlpDeclinedVersion(null)
			preference.setYtDlpLastUpdateCheck(Date.now())
		} finally {
			progressToast.setOpen(false)
		}
	}

	/** Installs the binary the user asked for. Returns whether it landed. */
	async function installYtDlp(version: string) {
		try {
			await replaceYtDlp(version)
			return true
		} catch (error) {
			console.error(error)
			setErrorModal?.({ log: String(error), open: true })
			return false
		}
	}

	/**
	 * Offers an update as a passive toast — never a modal, never in the way of the tab switch.
	 * Throttled to one GitHub lookup a week, and silent about a version the user already waved off;
	 * `force` drops both guards for the one case where updating is the actual fix: a failed download.
	 */
	async function offerYtDlpUpdate(force = false) {
		if (!preference.shouldCheckYtDlpVersion) return
		if (!force && Date.now() - preference.ytDlpLastUpdateCheck < UPDATE_CHECK_INTERVAL_MS) return

		let latestVersion: string
		try {
			latestVersion = await ytDlp.getLatestVersion()
		} catch (error) {
			console.error('Failed to fetch latest yt-dlp version', error)
			return
		}
		preference.setYtDlpLastUpdateCheck(Date.now())

		if (!isNewerVersion(latestVersion, ytDlpVersionRef.current)) return
		if (!force && !isNewerVersion(latestVersion, preference.ytDlpDeclinedVersion)) return

		notify.message(m.ytdlpUpdateAvailable(), {
			description: force ? m.ytdlpUpdateAfterFailure({ version: latestVersion }) : m.ytdlpUpdateAvailableInfo({ version: latestVersion }),
			action: {
				label: m.updateNow(),
				onClick: () => void installYtDlp(latestVersion),
			},
			// Ignoring the toast is an answer too: remember it so this version is only offered once.
			onDismiss: () => preference.setYtDlpDeclinedVersion(latestVersion),
			onAutoClose: () => preference.setYtDlpDeclinedVersion(latestVersion),
		})
	}

	/** Updates yt-dlp for a link that failed, without asking: the link waits for it. Returns whether it is newer now. */
	async function updateYtDlpForLink() {
		if (!preference.shouldCheckYtDlpVersion) return false
		updatingYtDlpRef.current = true
		try {
			const latestVersion = await ytDlp.getLatestVersion()
			if (cancelYtDlpRef.current || !isNewerVersion(latestVersion, ytDlpVersionRef.current)) return false
			await replaceYtDlp(latestVersion)
			return true
		} catch (error) {
			console.error('could not update yt-dlp', error)
			return false
		} finally {
			updatingYtDlpRef.current = false
		}
	}

	/** Makes sure yt-dlp is on disk, offering to install it when it is not. `null` when it still is not. */
	async function ensureYtDlp(): Promise<'present' | 'installed' | null> {
		if (checkingYtDlpRef.current) return null
		checkingYtDlpRef.current = true
		try {
			if (await ytDlp.exists()) return 'present'

			const confirmed = await dialog.ask(m.askForInstallYtdlpMessage(), {
				title: m.askForInstallYtdlpTitle(),
				kind: 'info',
				cancelLabel: m.cancel(),
				okLabel: m.installNow(),
			})
			if (!confirmed) return null

			let latestVersion: string | null = null
			try {
				latestVersion = await ytDlp.getLatestVersion()
			} catch (error) {
				console.error('Failed to fetch latest yt-dlp version', error)
			}
			const installed = await installYtDlp(latestVersion ?? preference.ytDlpVersion ?? FALLBACK_YTDLP_VERSION)
			return installed ? 'installed' : null
		} finally {
			checkingYtDlpRef.current = false
		}
	}

	async function switchToLinkTab() {
		// Only a missing binary may hold up the tab — the feature cannot work without it. An
		// update is a background matter, so the tab opens first and the check runs behind it.
		const ytDlpState = await ensureYtDlp()
		if (!ytDlpState) return
		preference.setHomeTab('link')
		if (ytDlpState === 'present') void offerYtDlpUpdate()
	}

	/**
	 * Move the box's links into the list, or the given text's; repeats are dropped. Words that are
	 * not http(s) links stay in the box so the user sees what was not taken.
	 */
	function queueLinks(text = audioUrl) {
		const { links, rest } = ytDlp.splitMediaLinks(text)
		if (!links.length) return
		setQueuedLinks((current) => [...new Set([...current, ...links])])
		setAudioUrl(rest.join(' '))
	}

	function removeQueuedLink(url: string) {
		setQueuedLinks((current) => current.filter((link) => link !== url))
	}

	/** Everything a click on Transcribe would fetch: the list, then whatever is still in the box. */
	const pendingLinks = [...new Set([...queuedLinks, ...ytDlp.parseMediaLinks(audioUrl)])]

	/**
	 * Fetch every pending link, then hand all that landed to the queue at once. A link that fails
	 * is skipped, not fatal: the others still download and the skipped ones are listed at the end.
	 * The box and the list are emptied as soon as the run starts so the next links can go in.
	 */
	async function downloadAudio() {
		const urls = pendingLinks
		if (!urls.length) return
		// The tab is remembered between runs, and the binary may be gone since it was opened
		// (antivirus, a cleanup). The links stay where they are until it is back.
		const ytDlpState = await ensureYtDlp()
		if (!ytDlpState) return
		// Anything in the box that is not one of these links is left there rather than silently
		// dropped; installing takes a while, so more may have been typed by now.
		setAudioUrl((current) =>
			current
				.split(/\s+/)
				.filter((token) => !urls.includes(token))
				.join(' '),
		)
		setQueuedLinks((current) => current.filter((link) => !urls.includes(link)))
		cancelYtDlpRef.current = false
		setDownloadingAudio(true)
		const downloaded: string[] = []
		const failed: { url: string; error: unknown }[] = []
		// Each is tried once per run, however many links fail.
		let updateTried = false
		let jsRuntime: Promise<boolean> | null = null
		/** The user gave up waiting for one of these, not on the links. */
		let cancelledWhilePreparing = false
		const prepared = async (step: Promise<boolean>) => {
			const ready = await step
			cancelledWhilePreparing = cancelYtDlpRef.current
			return ready
		}
		async function installJsRuntime() {
			try {
				return await ytDlp.prepareJsRuntime(ytDlpVersionRef.current)
			} catch (error) {
				console.error('no JavaScript runtime for yt-dlp', error)
				return false
			} finally {
				setJsRuntimeProgress(null)
			}
		}
		try {
			for (const [index, url] of urls.entries()) {
				if (cancelYtDlpRef.current) break
				setBatch({ index, total: urls.length, url })
				try {
					const outPath = await downloadWithFallback(url, {
						download: (skipVisionos) => {
							setYtDlpProgress(0)
							return ytDlp.downloadAudio(url, ytDlpVersionRef.current, skipVisionos)
						},
						updateYtDlp: async () => {
							if (updateTried) return false
							updateTried = true
							return await prepared(updateYtDlpForLink())
						},
						installJsRuntime: () => prepared((jsRuntime ??= installJsRuntime())),
						cancelled: () => cancelYtDlpRef.current,
					})
					if (outPath === null) {
						if (cancelledWhilePreparing) setQueuedLinks((current) => [...new Set([...urls.slice(index), ...current])])
						break
					}
					downloaded.push(outPath)
				} catch (error) {
					console.error(`download failed for ${url}`, error)
					failed.push({ url, error })
				}
			}
		} finally {
			cancelYtDlpRef.current = false
			setDownloadingAudio(false)
			setYtDlpProgress(null)
			setBatch(null)
		}

		if (downloaded.length) {
			preference.setHomeTab('file')
			try {
				await transcribe(downloaded)
			} catch (error) {
				console.error(error)
				setErrorModal?.({ log: String(error), open: true })
			}
		}

		if (!failed.length) return
		const reasons = failed.map(({ url, error }) => ({ url, error, reason: ytDlp.linkFailureMessage(error, url) }))
		if (!downloaded.length) {
			if (reasons.every(({ reason }) => reason !== null)) {
				// The site or the link is the problem, so there is nothing to report as a bug.
				const [only] = reasons
				notify.error(reasons.length === 1 ? only.reason : m.linksSkipped({ count: String(failed.length), total: String(urls.length) }), {
					description: reasons.length === 1 ? only.url : reasons.map(({ url, reason }) => `${url}\n${reason}`).join('\n'),
					descriptionClassName: 'whitespace-pre-line break-words',
					position: 'bottom-center',
					duration: 15000,
				})
			} else {
				setErrorModal?.({ log: failed.map(({ url, error }) => `${url}\n${String(error)}`).join('\n\n'), open: true })
			}
			// A site that stopped working is usually an extractor yt-dlp has already fixed, so this
			// is the moment the update is worth interrupting for — throttle and "later" don't apply.
			if (ytDlpState === 'present') void offerYtDlpUpdate(true)
			return
		}
		notify.warning(m.linksSkipped({ count: String(failed.length), total: String(urls.length) }), {
			description: reasons.map(({ url, error, reason }) => `${url}\n${reason ?? ytDlp.linkFailureLine(error)}`).join('\n'),
			descriptionClassName: 'whitespace-pre-line break-words',
			position: 'bottom-center',
			duration: 10000,
		})
	}

	return {
		cancelYtDlpRef,
		cancelYtDlpDownload,
		ytdlpProgress,
		setYtDlpProgress,
		jsRuntimeProgress,
		batch,
		switchToLinkTab,
		audioUrl,
		setAudioUrl,
		queuedLinks,
		queueLinks,
		removeQueuedLink,
		pendingLinks,
		downloadAudio,
		downloadingAudio,
		setDownloadingAudio,
	}
}
