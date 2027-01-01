import { describe, expect, it } from 'vitest'
import { m } from '~/paraglide/messages.js'
import { linkFailureMessage, parseMediaLinks, splitMediaLinks } from './ytdlp'

describe('parseMediaLinks', () => {
	it('takes one link per line, or several on a line, without repeats', () => {
		expect(parseMediaLinks('https://a.example/1\nhttps://a.example/2\r\n\n  https://a.example/1 https://a.example/3  ')).toEqual([
			'https://a.example/1',
			'https://a.example/2',
			'https://a.example/3',
		])
		expect(parseMediaLinks('   ')).toEqual([])
	})

	it('keeps only http and https links, so nothing else can reach yt-dlp as an option', () => {
		expect(parseMediaLinks('--exec=touch https://a.example/1 -a file:///etc/passwd http://b.example/2 javascript:alert(1)')).toEqual([
			'https://a.example/1',
			'http://b.example/2',
		])
		expect(splitMediaLinks('hello https://a.example/1 --update-to=x').rest).toEqual(['hello', '--update-to=x'])
	})
})

describe('linkFailureMessage', () => {
	const failed = (stderr: string) => `Failed to download audio: ${stderr}\n\nLocation:\n    src/cmd/ytdlp.rs:283:20`

	it.each([
		['ERROR: [youtube] abc: Unable to download webpage: HTTP Error 429: Too Many Requests', m.linkErrorRateLimited()],
		[
			"ERROR: [youtube] abc: Video unavailable. This content isn't available, try again later. The current session has been rate-limited by YouTube",
			m.linkErrorRateLimited(),
		],
		['ERROR: Unsupported URL: https://example.com/login?next=private', m.linkErrorUnsupported()],
		["ERROR: [youtube] abc: Private video. Sign in if you've been granted access to this video", m.linkErrorUnavailable()],
		['ERROR: [youtube] abc: Video unavailable. This video has been removed by the uploader', m.linkErrorUnavailable()],
		["ERROR: [youtube] abc: Sign in to confirm you're not a bot. Use --cookies-from-browser or --cookies for the authentication", m.linkErrorBotCheck()],
		['ERROR: [youtube] abc: Sign in to confirm you’re not a bot. Use --cookies', m.linkErrorBotCheck()],
		['ERROR: [youtube] abc: Sign in to confirm your age. This video may be inappropriate for some users. Use --cookies', m.linkErrorLogin()],
		['ERROR: [Instagram] abc: Requested content is not available, rate-limit reached or login required. Use --cookies', m.linkErrorLogin()],
	])('explains %s', (stderr, message) => {
		expect(linkFailureMessage(failed(stderr))).toBe(message)
	})

	it('explains a video without sound', () => {
		expect(linkFailureMessage('The link has no audio track\n\nLocation:\n    src/cmd/ytdlp.rs:1')).toBe(m.linkErrorNoAudio())
	})

	it('adds the JavaScript runtime to the original error when it could not be had', () => {
		const url = 'https://www.youtube.com/watch?v=abc'
		const warning = 'WARNING: [youtube] No supported JavaScript runtime could be found. Only deno is enabled by default'
		const forbidden = 'ERROR: unable to download video data: HTTP Error 403: Forbidden'
		expect(linkFailureMessage(failed(`${warning}\n${forbidden}`), url)).toBe(`${m.linkErrorJsRuntime()}\n${forbidden}`)
		expect(linkFailureMessage(failed(forbidden), url)).toBeNull()
		expect(linkFailureMessage(failed(`${warning}\nERROR: [youtube] abc: Private video. Sign in if`), url)).toBe(m.linkErrorUnavailable())
		expect(linkFailureMessage(failed(`${warning}\nERROR: [youtube] abc: Unable to extract title`), url)).toBeNull()
	})

	it('ignores warnings, and leaves the rest to the error report', () => {
		expect(linkFailureMessage(failed('WARNING: [x] login required, trying another client\nERROR: [x] abc: Unable to extract title'))).toBeNull()
		expect(linkFailureMessage('ffmpeg was not found')).toBeNull()
	})
})
