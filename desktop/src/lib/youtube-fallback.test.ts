import { describe, expect, it, vi } from 'vitest'
import { downloadWithFallback, mayNeedJsRuntime } from './youtube-fallback'

const YOUTUBE = 'https://www.youtube.com/watch?v=abc'
const FORBIDDEN = 'Failed to download audio: ERROR: unable to download video data: HTTP Error 403: Forbidden'
const WARNING = 'WARNING: [youtube] No supported JavaScript runtime could be found.'

/** `results` are the outcomes of the downloads, in order: a path, or a failure. */
function steps(results: (string | { fail: string })[], prepared = { update: true, runtime: true }) {
	const done: string[] = []
	const state = { cancelled: false }
	return {
		done,
		state,
		steps: {
			download: vi.fn(async (skipVisionos: boolean) => {
				done.push(skipVisionos ? 'download without visionos' : 'download')
				const result = results.shift()!
				if (typeof result === 'string') return result
				throw result.fail
			}),
			updateYtDlp: async () => (done.push('update'), prepared.update),
			installJsRuntime: async () => (done.push('runtime'), prepared.runtime),
			cancelled: () => state.cancelled,
		},
	}
}

describe('downloadWithFallback', () => {
	it('does nothing extra for a link that works', async () => {
		const run = steps(['/a'])
		expect(await downloadWithFallback(YOUTUBE, run.steps)).toBe('/a')
		expect(run.done).toEqual(['download'])
	})

	it('tries again, then updates yt-dlp, then gets the runtime, and stops at the first success', async () => {
		const order = ['download', 'download', 'update', 'download', 'runtime', 'download without visionos']
		const fail = { fail: FORBIDDEN }
		for (const [failures, length] of [
			[1, 2],
			[2, 4],
			[3, 6],
		]) {
			const run = steps([...Array<typeof fail>(failures).fill(fail), '/a'])
			expect(await downloadWithFallback(YOUTUBE, run.steps)).toBe('/a')
			expect(run.done).toEqual(order.slice(0, length))
		}
	})

	it('fails with the original error when nothing newer and no runtime can be had', async () => {
		const run = steps([{ fail: FORBIDDEN }, { fail: FORBIDDEN }], { update: false, runtime: false })
		await expect(downloadWithFallback(YOUTUBE, run.steps)).rejects.toBe(FORBIDDEN)
		expect(run.done).toEqual(['download', 'download', 'update', 'runtime'])
	})

	it('keeps the original error when the runtime does not start', async () => {
		const noClients = { fail: 'ERROR: [youtube] abc: No player clients have been requested' }
		const run = steps([{ fail: FORBIDDEN }, { fail: FORBIDDEN }, noClients], { update: false, runtime: true })
		await expect(downloadWithFallback(YOUTUBE, run.steps)).rejects.toBe(FORBIDDEN)
	})

	it('stops at once at a failure the runtime does not fix, also in a later try', async () => {
		const bot = 'ERROR: [youtube] abc: Sign in to confirm you’re not a bot'
		const run = steps([{ fail: FORBIDDEN }, { fail: bot }])
		await expect(downloadWithFallback(YOUTUBE, run.steps)).rejects.toBe(bot)
		expect(run.done).toEqual(['download', 'download'])
	})

	it('resolves to null when cancelled, and tries nothing more', async () => {
		const run = steps([{ fail: FORBIDDEN }, { fail: FORBIDDEN }])
		run.steps.updateYtDlp = async () => (run.state.cancelled = true)
		expect(await downloadWithFallback(YOUTUBE, run.steps)).toBeNull()
		expect(run.done).toEqual(['download', 'download'])
	})
})

describe('mayNeedJsRuntime', () => {
	it.each([
		[YOUTUBE, FORBIDDEN],
		['https://youtu.be/abc', 'ERROR: [youtube] abc: Requested format is not available. Use --list-formats'],
		['https://music.youtube.com/watch?v=abc', 'ERROR: [youtube] abc: This video is not available'],
		['https://blog.example/post', `${WARNING}\n${FORBIDDEN}`],
	])('is so for %s: %s', (url, error) => expect(mayNeedJsRuntime(url, error)).toBe(true))

	it.each([
		['https://vimeo.com/1', FORBIDDEN],
		['https://notyoutube.com/1', FORBIDDEN],
		['https://youtube.com.example.org/1', FORBIDDEN],
		[YOUTUBE, `${WARNING}\nERROR: [youtube] abc: Sign in to confirm you're not a bot`],
		[YOUTUBE, 'ERROR: [youtube] abc: Private video. Sign in if'],
		[YOUTUBE, 'ERROR: [youtube] abc: Video unavailable. This video has been removed by the uploader'],
		[YOUTUBE, 'ERROR: HTTP Error 429: Too Many Requests'],
		[YOUTUBE, 'ffmpeg was not found'],
	])('is not so for %s: %s', (url, error) => expect(mayNeedJsRuntime(url, error)).toBe(false))
})
