/** What the app can do for a YouTube link that failed. Both resolve to whether it is worth trying again. */
export interface FallbackSteps {
	/** Downloads the link and resolves to the file. */
	download: (skipVisionos: boolean) => Promise<string>
	/** Installs a newer yt-dlp, when there is one. */
	updateYtDlp: () => Promise<boolean>
	/** Makes sure the JavaScript runtime is there. */
	installJsRuntime: () => Promise<boolean>
	cancelled: () => boolean
}

function isYouTubeLink(url: string) {
	try {
		return /(^|\.)(youtube(-nocookie|kids)?\.com|youtu\.be)\.?$/.test(new URL(url).hostname)
	} catch {
		return false
	}
}

/**
 * Whether this is a failure yt-dlp can have for want of a JavaScript runtime. Not "not a bot",
 * private or removed videos: a runtime changes nothing there.
 */
export function mayNeedJsRuntime(url: string, error: unknown): boolean {
	const text = String(error)
	// Its own warning also tells of a YouTube video inside another site's page.
	if (!isYouTubeLink(url) && !/\[youtube\] No supported JavaScript runtime/.test(text)) return false
	const reason = text.slice(Math.max(0, text.indexOf('ERROR:')))
	return /HTTP Error 403|requested format is not available|no video formats found|this video is not available(?! (in|from))/i.test(reason)
}

/**
 * Downloads a link; the first try is always a plain one. When YouTube fails it in a way that may
 * pass or be fixed, in order: once more at once (its 403s come and go), with the newest yt-dlp,
 * with the JavaScript runtime. Resolves to `null` when cancelled.
 */
export async function downloadWithFallback(url: string, steps: FallbackSteps): Promise<string | null> {
	const tries = [
		{ prepare: async () => true },
		{ prepare: async () => true },
		{ prepare: steps.updateYtDlp },
		// https://github.com/yt-dlp/yt-dlp/issues/18323
		{ prepare: steps.installJsRuntime, skipVisionos: true },
	]
	let failure: unknown = null
	for (const { prepare, skipVisionos = false } of tries) {
		if (failure !== null && !mayNeedJsRuntime(url, failure)) break
		const ready = await prepare()
		if (steps.cancelled()) return null
		if (!ready) continue
		try {
			const path = await steps.download(skipVisionos)
			return steps.cancelled() ? null : path
		} catch (error) {
			if (steps.cancelled()) return null
			// The runtime is there but does not start: what went wrong before says more.
			if (!/No player clients have been requested/.test(String(error))) failure = error
		}
	}
	throw failure
}
