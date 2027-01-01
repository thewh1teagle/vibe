// @vitest-environment jsdom

import { act, renderHook } from '@testing-library/react'
import { createElement, type ReactNode } from 'react'
import { afterAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { listen } from '@tauri-apps/api/event'
import { ask } from '@tauri-apps/plugin-dialog'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import * as ytDlp from '~/lib/ytdlp'
import { ErrorModalContext } from '~/providers/error-modal'
import { useAudioDownload } from './use-audio-download'

const preference = vi.hoisted(() => ({
	setHomeTab: vi.fn(),
	setYtDlpVersion: vi.fn(),
	setYtDlpDeclinedVersion: vi.fn(),
	setYtDlpLastUpdateCheck: vi.fn(),
	shouldCheckYtDlpVersion: false,
	ytDlpVersion: null as string | null,
}))

vi.mock('@tauri-apps/api', () => ({ event: { emit: vi.fn() } }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ ask: vi.fn() }))
vi.mock('sonner', () => ({ toast: { error: vi.fn(), warning: vi.fn(), message: vi.fn() } }))
vi.mock('~/providers/files-provider', () => ({ useFilesContext: () => ({ setFiles: vi.fn() }) }))
vi.mock('~/providers/preference', () => ({ usePreferenceProvider: () => preference }))
vi.mock('~/providers/toast', () => ({ useToastProvider: () => ({ setMessage: vi.fn(), setProgress: vi.fn(), setOpen: vi.fn() }) }))
vi.mock('~/lib/ytdlp', async (original) => ({
	...(await original<typeof ytDlp>()),
	exists: vi.fn(),
	getLatestVersion: vi.fn(async () => '2026.12.01'),
	downloadYtDlp: vi.fn(async () => {}),
	getBinaryName: () => 'yt-dlp_macos',
	prepareJsRuntime: vi.fn(async () => true),
	downloadAudio: vi.fn(async () => '/staging/audio.m4a'),
}))

const LINK = 'https://a.example/1'
const transcribe = vi.fn(async () => {})
const setErrorModal = vi.fn()

function render() {
	const wrapper = ({ children }: { children: ReactNode }) =>
		createElement(ErrorModalContext.Provider, { value: { state: { open: false }, setState: setErrorModal } }, children)
	const hook = renderHook(() => useAudioDownload(transcribe), { wrapper })
	act(() => hook.result.current.setAudioUrl(`${LINK} note`))
	return hook
}

describe('useAudioDownload', () => {
	beforeEach(() => void vi.clearAllMocks())

	it('offers to install yt-dlp when it vanished since the link tab was opened, then downloads', async () => {
		vi.mocked(ytDlp.exists).mockResolvedValue(false)
		vi.mocked(ask).mockResolvedValue(true)
		const { result } = render()
		await act(() => result.current.downloadAudio())
		expect(ytDlp.downloadYtDlp).toHaveBeenCalledWith('2026.12.01')
		expect(ytDlp.downloadAudio).toHaveBeenCalledWith(LINK, '2026.12.01', false)
		expect(transcribe).toHaveBeenCalledWith(['/staging/audio.m4a'])
		expect(result.current.audioUrl).toBe('note')
	})

	it('keeps the links when the install is turned down', async () => {
		vi.mocked(ytDlp.exists).mockResolvedValue(false)
		vi.mocked(ask).mockResolvedValue(false)
		const { result } = render()
		await act(() => result.current.downloadAudio())
		expect(ytDlp.downloadAudio).not.toHaveBeenCalled()
		expect(result.current.audioUrl).toBe(`${LINK} note`)
		expect(setErrorModal).not.toHaveBeenCalled()
	})

	it('explains a known failure in a toast and reports only the unknown ones', async () => {
		vi.mocked(ytDlp.exists).mockResolvedValue(true)
		vi.mocked(ytDlp.downloadAudio).mockRejectedValueOnce('Failed to download audio: ERROR: HTTP Error 429: Too Many Requests')
		const { result } = render()
		await act(() => result.current.downloadAudio())
		expect(toast.error).toHaveBeenCalledWith(m.linkErrorRateLimited(), expect.objectContaining({ description: LINK }))
		expect(setErrorModal).not.toHaveBeenCalled()

		act(() => result.current.setAudioUrl(LINK))
		vi.mocked(ytDlp.downloadAudio).mockRejectedValueOnce('Failed to download audio: ERROR: Unable to extract title')
		await act(() => result.current.downloadAudio())
		expect(setErrorModal).toHaveBeenCalledWith({ open: true, log: expect.stringContaining('Unable to extract title') })
	})

	describe('a YouTube link that answers 403', () => {
		const YOUTUBE = 'https://www.youtube.com/watch?v=abc'
		const forbid = (times: number) => {
			for (let index = 0; index < times; index += 1)
				vi.mocked(ytDlp.downloadAudio).mockRejectedValueOnce(
					'Failed to download audio: ERROR: unable to download video data: HTTP Error 403: Forbidden',
				)
		}
		const start = () => {
			vi.mocked(ytDlp.exists).mockResolvedValue(true)
			const hook = render()
			act(() => hook.result.current.setAudioUrl(`${YOUTUBE} https://a.example/2`))
			return hook.result
		}
		const reset = () => Object.assign(preference, { shouldCheckYtDlpVersion: false, ytDlpVersion: '2026.12.01' })
		beforeEach(reset)
		afterAll(reset)

		it('shows the download of the JavaScript runtime, and uses it in the next try', async () => {
			forbid(2)
			const result = start()
			const report = vi.mocked(listen).mock.calls.find(([name]) => name === 'js-runtime-progress')![1]
			let finish = (_: boolean) => {}
			vi.mocked(ytDlp.prepareJsRuntime).mockReturnValueOnce(new Promise((resolve) => (finish = resolve)))
			let run = Promise.resolve()
			await act(async () => void (run = result.current.downloadAudio()))
			act(() => report({ event: 'js-runtime-progress', id: 1, payload: 40 }))
			expect(result.current.jsRuntimeProgress).toBe(40)
			await act(async () => {
				finish(true)
				await run
			})
			expect(result.current.jsRuntimeProgress).toBeNull()
			expect(
				vi
					.mocked(ytDlp.downloadAudio)
					.mock.calls.slice(0, 3)
					.map(([, , skip]) => skip),
			).toEqual([false, false, true])
			expect(transcribe).toHaveBeenCalledWith(['/staging/audio.m4a', '/staging/audio.m4a'])
		})

		it('updates an old yt-dlp first, and uses it at once', async () => {
			Object.assign(preference, { shouldCheckYtDlpVersion: true, ytDlpVersion: '2026.07.04' })
			forbid(2)
			const result = start()
			await act(() => result.current.downloadAudio())
			expect(ytDlp.downloadYtDlp).toHaveBeenCalledExactlyOnceWith('2026.12.01')
			expect(ytDlp.downloadAudio).toHaveBeenNthCalledWith(3, YOUTUBE, '2026.12.01', false)
			expect(ytDlp.prepareJsRuntime).not.toHaveBeenCalled()
		})

		it('keeps the links when the extra download is cancelled', async () => {
			forbid(2)
			const result = start()
			vi.mocked(ytDlp.prepareJsRuntime).mockImplementationOnce(async () => {
				await result.current.cancelYtDlpDownload()
				return false
			})
			await act(() => result.current.downloadAudio())
			expect(ytDlp.downloadAudio).toHaveBeenCalledTimes(2)
			expect(result.current.queuedLinks).toEqual([YOUTUBE, 'https://a.example/2'])
			expect(result.current.downloadingAudio).toBe(false)
			expect(setErrorModal).not.toHaveBeenCalled()
		})
	})

	it('says why a link was skipped when others landed, also for an unknown failure', async () => {
		vi.mocked(ytDlp.exists).mockResolvedValue(true)
		vi.mocked(ytDlp.downloadAudio).mockRejectedValueOnce('Failed to download audio: WARNING: old\nERROR: Unable to extract title\nmore')
		const { result } = render()
		act(() => result.current.setAudioUrl(`${LINK} https://a.example/2`))
		await act(() => result.current.downloadAudio())
		expect(transcribe).toHaveBeenCalledWith(['/staging/audio.m4a'])
		expect(toast.warning).toHaveBeenCalledWith(expect.any(String), expect.objectContaining({ description: `${LINK}\nERROR: Unable to extract title` }))
	})
})
