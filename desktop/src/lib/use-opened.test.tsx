// @vitest-environment jsdom

import { act, cleanup, render, waitFor } from '@testing-library/react'
import { MemoryRouter } from 'react-router-dom'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useOpenedFiles } from '~/pages/main/hooks/use-opened-files'
import { FilesProvider } from '~/providers/files-provider'
import { handleDownloadLink } from './model-deep-link-handler'

const backend = vi.hoisted(() => ({ opened: [] as string[], notify: null as (() => void) | null }))

vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (command: string) => (command === 'take_opened' ? backend.opened.splice(0) : null)),
}))
vi.mock('@tauri-apps/api/event', () => ({
	listen: vi.fn(async (_event: string, handler: () => void) => {
		backend.notify = handler
		return () => undefined
	}),
}))
vi.mock('@tauri-apps/api/path', () => ({ basename: async (path: string) => path.split('/').pop() }))
vi.mock('./model-deep-link-handler', () => ({ handleDownloadLink: vi.fn(async () => undefined) }))

const added: string[][] = []
const addFiles = (paths: string[]) => void added.push(paths)

function Page({ ready }: { ready: boolean }) {
	useOpenedFiles(addFiles, ready)
	return null
}
const app = (ready: boolean) => (
	<MemoryRouter>
		<FilesProvider>
			<Page ready={ready} />
		</FilesProvider>
	</MemoryRouter>
)

beforeEach(() => {
	backend.opened = []
	backend.notify = null
	added.length = 0
	vi.mocked(handleDownloadLink).mockClear()
})
afterEach(cleanup)

describe('files opened with Vibe', () => {
	it('loads the files of the launch, then those that arrive while it runs, each once', async () => {
		backend.opened = ['/media/100%.MP3']
		render(app(true))
		await waitFor(() => expect(added).toEqual([['/media/100%.MP3']]))

		backend.opened = ['/media/b.wav', '/media/c.wav']
		await act(async () => backend.notify?.())
		await waitFor(() => expect(added).toEqual([['/media/100%.MP3'], ['/media/b.wav', '/media/c.wav']]))
	})

	it('keeps them until there is a model', async () => {
		backend.opened = ['/media/a.mp3']
		const view = render(app(false))
		await waitFor(() => expect(backend.opened).toHaveLength(0))
		await act(async () => undefined)
		expect(added).toEqual([])
		view.rerender(app(true))
		await waitFor(() => expect(added).toEqual([['/media/a.mp3']]))
	})

	it('hands a model link to the download flow and never treats a link as a file', async () => {
		backend.opened = ['vibe://download/?url=https://huggingface.co/a/b.bin', 'vibe://other']
		render(app(true))
		await waitFor(() => expect(handleDownloadLink).toHaveBeenCalledWith('vibe://download/?url=https://huggingface.co/a/b.bin', expect.anything()))
		expect(added).toEqual([])
	})
})
