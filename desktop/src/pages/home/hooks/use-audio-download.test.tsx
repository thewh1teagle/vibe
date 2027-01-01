// @vitest-environment jsdom

import { act, renderHook } from '@testing-library/react'
import type { ReactNode } from 'react'
import { MemoryRouter } from 'react-router-dom'
import { expect, it, vi } from 'vitest'
import { useOpenedFiles } from '~/pages/main/hooks/use-opened-files'
import { FilesProvider } from '~/providers/files-provider'
import { useAudioDownload } from './use-audio-download'

vi.mock('@tauri-apps/api', () => ({ event: { emit: vi.fn() } }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => []) }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => undefined) }))
vi.mock('~/lib/ytdlp', () => ({
	exists: async () => true,
	splitMediaLinks: (text: string) => ({ links: text ? [text] : [], rest: [] }),
	parseMediaLinks: (text: string) => (text ? [text] : []),
	prepareJsRuntime: async () => undefined,
	downloadAudio: vi.fn(async () => '/staging/audio.m4a'),
}))
vi.mock('~/lib/model-deep-link-handler', () => ({ handleDownloadLink: vi.fn() }))
vi.mock('~/providers/error-modal', async () => ({ ErrorModalContext: (await import('react')).createContext({}) }))
vi.mock('~/providers/preference', () => ({ usePreferenceProvider: () => ({ setHomeTab: vi.fn() }) }))
vi.mock('~/providers/toast', () => ({ useToastProvider: () => ({}) }))

it('queues a downloaded link once, not again as a file opened with Vibe', async () => {
	const transcribe = vi.fn(async () => undefined)
	const openFiles = vi.fn()
	const wrapper = ({ children }: { children: ReactNode }) => (
		<MemoryRouter>
			<FilesProvider>{children}</FilesProvider>
		</MemoryRouter>
	)
	const { result } = renderHook(
		() => {
			useOpenedFiles(openFiles, true)
			return useAudioDownload(transcribe)
		},
		{ wrapper },
	)
	act(() => result.current.setAudioUrl('https://example.com/v'))
	await act(() => result.current.downloadAudio())
	expect(transcribe).toHaveBeenCalledExactlyOnceWith(['/staging/audio.m4a'])
	expect(openFiles).not.toHaveBeenCalled()
})
