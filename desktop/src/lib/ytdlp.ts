import { platform, arch } from '@tauri-apps/plugin-os'
import { invoke } from '@tauri-apps/api/core'
import * as fs from '@tauri-apps/plugin-fs'
import * as path from '@tauri-apps/api/path'
import { m } from '~/paraglide/messages.js'
import { ytDlpAssetNames } from './config'
import { mayNeedJsRuntime } from './youtube-fallback'

// Resolved on demand rather than at import time: `platform()` reads `window`, so touching
// it at module scope makes this file unimportable outside a webview (tests included).
function getPlatformArch() {
	return `${platform()}-${arch()}`
}

/** The name of the yt-dlp binary on this system, which is also how its download is cancelled. */
export function getBinaryName() {
	return ytDlpAssetNames[getPlatformArch()]
}

async function getBinaryPath() {
	const localDataPath = await path.appLocalDataDir()
	return await path.join(localDataPath, getBinaryName())
}

export async function exists() {
	const binaryPath = await getBinaryPath()
	return await fs.exists(binaryPath)
}

export async function getLatestVersion(): Promise<string> {
	return await invoke<string>('get_latest_ytdlp_version')
}

/** The backend builds the release URL, checks the release's SHA2-256SUMS and picks the path. */
export async function downloadYtDlp(version: string) {
	await invoke('download_ytdlp', { version })
}

/** Downloads the JavaScript runtime yt-dlp wants for YouTube, unless it is there. Resolves to whether it can be used. */
export async function prepareJsRuntime(ytdlpVersion: string | null) {
	return await invoke<boolean>('prepare_js_runtime', { ytdlpVersion })
}

/** An installed JavaScript runtime is used when `ytdlpVersion` knows how to. */
export async function downloadAudio(url: string, ytdlpVersion: string | null, skipVisionos = false) {
	const outPath = await invoke<string>('get_temp_path', { ext: 'm4a' })
	await invoke<string>('download_audio', { url, outPath, ytdlpVersion, skipVisionos })
	return outPath
}

function isHttpUrl(token: string) {
	try {
		const { protocol } = new URL(token)
		return protocol === 'http:' || protocol === 'https:'
	} catch {
		return false
	}
}

/**
 * The box's text split into http(s) links (one per line or several separated by spaces, without
 * repeats) and the leftover words that are not links. Only links ever reach yt-dlp.
 */
export function splitMediaLinks(input: string): { links: string[]; rest: string[] } {
	const tokens = input.split(/\s+/).filter(Boolean)
	return { links: [...new Set(tokens.filter(isHttpUrl))], rest: tokens.filter((token) => !isHttpUrl(token)) }
}

/** Every http(s) link in the box, without repeats. */
export function parseMediaLinks(input: string): string[] {
	return splitMediaLinks(input).links
}

/** Failures of a link, not of Vibe, by the words yt-dlp uses. Checked in order: a private video also asks to sign in. */
const linkFailures: [RegExp, () => string][] = [
	[/the link has no audio track/i, () => m.linkErrorNoAudio()],
	[/HTTP Error 429|too many requests|rate-limited by/i, () => m.linkErrorRateLimited()],
	[/unsupported URL/i, () => m.linkErrorUnsupported()],
	[
		/private video|(video|post|account) is private|video unavailable|video is (not available|unavailable)|no longer available|has been removed|not available (in|from) your (country|location)/i,
		() => m.linkErrorUnavailable(),
	],
	// YouTube words this as a request to sign in, for public videos too; it is about the network.
	[/not a bot/i, () => m.linkErrorBotCheck()],
	[/sign in to|log ?in required|--cookies|only available for registered users/i, () => m.linkErrorLogin()],
]

function failureText(error: unknown) {
	const text = String(error)
	return text.slice(Math.max(0, text.indexOf('ERROR:')))
}

/** The first line of a failure in yt-dlp's own words, for one that is not known. */
export function linkFailureLine(error: unknown): string {
	return failureText(error).split('\n', 1)[0].trim()
}

/**
 * A short explanation of a failed download, or `null` when it is not a known failure. Only what
 * follows `ERROR:` counts: yt-dlp also warns about problems it then gets around.
 */
export function linkFailureMessage(error: unknown, url = ''): string | null {
	// By now the runtime was tried, so this warning means that it could not be had.
	if (/No supported JavaScript runtime/.test(String(error)) && mayNeedJsRuntime(url, error)) {
		return `${m.linkErrorJsRuntime()}\n${linkFailureLine(error)}`
	}
	const reason = failureText(error)
	return linkFailures.find(([pattern]) => pattern.test(reason))?.[1]() ?? null
}
