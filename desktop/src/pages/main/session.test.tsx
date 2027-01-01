// @vitest-environment jsdom

import { act, cleanup, render, screen, waitFor } from '@testing-library/react'
import { useState } from 'react'
import { MemoryRouter, Route, Routes, useNavigate } from 'react-router-dom'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { FilesProvider } from '~/providers/files-provider'
import { SessionProvider } from './session'

const fake = vi.hoisted(() => ({
	opened: [] as string[],
	models: [] as { path: string; valid: boolean }[],
	modelPath: null as string | null,
	enqueue: vi.fn(),
}))

vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (command: string) => (command === 'take_opened' ? fake.opened.splice(0) : command === 'get_models_folder' ? '/models' : null)),
}))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/path', () => ({ basename: async (path: string) => path.split('/').pop() }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ ask: vi.fn(), message: vi.fn(), open: vi.fn() }))
vi.mock('~/lib/model-deep-link-handler', () => ({ handleDownloadLink: vi.fn() }))
// Reading the models folder takes longer than handing over the opened files.
vi.mock('~/lib/model', () => ({
	listInstalledModels: vi.fn(async () => {
		await new Promise((resolve) => setTimeout(resolve, 30))
		return fake.models
	}),
}))
vi.mock('~/lib/transcripts-store', () => ({ notifyTranscriptsChanged: vi.fn() }))
vi.mock('~/lib/use-confirm-exit', () => ({ useConfirmExit: vi.fn() }))
vi.mock('~/lib/recording-controller', () => ({ isLive: () => false }))
vi.mock('~/providers/recording', () => {
	const controller = { setSavedHandler: vi.fn(), recoverInterrupted: async () => 0 }
	return { useRecordingController: () => controller }
})
vi.mock('~/providers/preference', () => ({
	usePreferenceProvider: () => {
		const [modelPath, setModelPath] = useState(fake.modelPath)
		return {
			modelPath,
			skippedSetup: false,
			setModelPath: (path: string | null) => {
				fake.modelPath = path
				setModelPath(path)
			},
		}
	},
}))
vi.mock('~/pages/home/hooks/use-audio-download', () => ({ useAudioDownload: () => ({}) }))
vi.mock('~/pages/home/hooks/use-recording', () => ({ useRecording: () => ({}) }))
vi.mock('./hooks/queue-engine', () => ({ hasUnsavedText: () => false }))
vi.mock('./hooks/use-drop-target', () => ({ useDropTarget: () => false }))
vi.mock('./hooks/use-faster-model', () => ({ useFasterModel: () => null }))
vi.mock('./hooks/use-summaries', () => ({ useSummaries: () => ({}) }))
vi.mock('./hooks/use-transcribe-queue', () => ({ useTranscribeQueue: () => ({ jobs: [], running: false, enqueue: fake.enqueue }) }))

/** The setup page, where the download ends with a click. */
function Setup() {
	const navigate = useNavigate()
	return <button onClick={() => navigate('/')}>installed</button>
}
const app = () => (
	<MemoryRouter>
		<FilesProvider>
			<Routes>
				<Route path="/" element={<SessionProvider>{null}</SessionProvider>} />
				<Route path="/setup" element={<Setup />} />
			</Routes>
		</FilesProvider>
	</MemoryRouter>
)
const queued = () => fake.enqueue.mock.calls.map(([files]) => files.map((file: { path: string }) => file.path))

beforeEach(() => {
	fake.opened = ['/media/a.mp3']
	fake.models = [{ path: '/models/m.bin', valid: true }]
	fake.modelPath = '/models/m.bin'
	fake.enqueue.mockClear()
})
afterEach(cleanup)

it('queues a file opened with Vibe once the model is known to be there', async () => {
	render(app())
	await waitFor(() => expect(queued()).toEqual([['/media/a.mp3']]))
})

it('keeps the file through setup when the saved model is gone', async () => {
	fake.models = []
	render(app())
	const installed = await screen.findByText('installed')
	expect(queued()).toEqual([])

	fake.models = [{ path: '/models/m.bin', valid: true }]
	await act(async () => installed.click())
	await waitFor(() => expect(queued()).toEqual([['/media/a.mp3']]))
})
