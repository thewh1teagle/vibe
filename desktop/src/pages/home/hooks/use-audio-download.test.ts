// @vitest-environment jsdom

import { act, renderHook } from '@testing-library/react'
import { createElement, type ReactNode } from 'react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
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
	prepareJsRuntime: vi.fn(async () => {}),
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
		expect(ytDlp.downloadAudio).toHaveBeenCalledWith(LINK)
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

	it('shows the download of the JavaScript runtime, and tries the link even without it', async () => {
		vi.mocked(ytDlp.exists).mockResolvedValue(true)
		const { result } = render()
		const report = vi.mocked(listen).mock.calls.find(([name]) => name === 'js-runtime-progress')![1]
		let fail = (_: unknown) => {}
		vi.mocked(ytDlp.prepareJsRuntime).mockReturnValueOnce(new Promise((_, reject) => (fail = reject)))
		let run = Promise.resolve()
		await act(async () => void (run = result.current.downloadAudio()))
		act(() => report({ event: 'js-runtime-progress', id: 1, payload: 40 }))
		expect(result.current.jsRuntimeProgress).toBe(40)
		expect(ytDlp.downloadAudio).not.toHaveBeenCalled()

		vi.mocked(ytDlp.downloadAudio).mockRejectedValueOnce('Failed to download audio: ERROR: Unable to extract title')
		await act(async () => {
			fail('Failed to install Deno: blocked')
			await run
		})
		expect(result.current.jsRuntimeProgress).toBeNull()
		expect(ytDlp.downloadAudio).toHaveBeenCalledWith(LINK)
		expect(setErrorModal).toHaveBeenCalledWith({ open: true, log: expect.stringContaining('Failed to install Deno: blocked') })
	})

	it('downloads no link after a cancel during the runtime download', async () => {
		vi.mocked(ytDlp.exists).mockResolvedValue(true)
		const { result } = render()
		vi.mocked(ytDlp.prepareJsRuntime).mockImplementationOnce(async () => void (await result.current.cancelYtDlpDownload()))
		await act(() => result.current.downloadAudio())
		expect(ytDlp.downloadAudio).not.toHaveBeenCalled()
		expect(result.current.downloadingAudio).toBe(false)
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
