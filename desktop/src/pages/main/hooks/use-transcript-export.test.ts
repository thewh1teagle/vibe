// @vitest-environment jsdom

import { renderHook } from '@testing-library/react'
import { toast } from 'sonner'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { useTranscriptExport } from './use-transcript-export'

const disk = vi.hoisted(() => ({ writeTextFile: vi.fn() }))

vi.mock('@tauri-apps/api/path', () => ({
	dirname: async () => '/media',
	downloadDir: async () => '/downloads',
	join: async (...parts: string[]) => parts.join('/'),
}))
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText: vi.fn() }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ save: async ({ defaultPath }: { defaultPath: string }) => defaultPath }))
vi.mock('@tauri-apps/plugin-fs', () => ({ writeTextFile: disk.writeTextFile, writeFile: vi.fn() }))
vi.mock('sonner', () => ({ toast: { error: vi.fn(), success: vi.fn() } }))
vi.mock('~/lib/app', () => ({ openPath: vi.fn() }))
vi.mock('~/lib/config-store', () => ({ usePersisted: () => ['original'] }))
vi.mock('~/providers/preference', () => {
	const preference = { textAreaDirection: 'ltr', exportOptions: { theme: 'light' } }
	return { usePreferenceProvider: () => preference }
})

const segments = [{ start: 0, stop: 100, text: 'Hello' }]
const file = { name: 'talk', path: '/media/talk.mp4' }

function exporter() {
	return renderHook(() => useTranscriptExport({ segments, file, format: 'normal', content: 'transcript', showTimestamps: false, showSpeakers: false })).result
		.current
}

describe('saving an export', () => {
	beforeEach(() => vi.clearAllMocks())

	it('writes the previewed text and reports success', async () => {
		disk.writeTextFile.mockResolvedValue(undefined)
		await expect(exporter().save()).resolves.toBe(true)
		expect(disk.writeTextFile).toHaveBeenCalledWith(expect.stringMatching(/^\/downloads\/.+\.txt$/), 'Hello')
		expect(toast.success).toHaveBeenCalledOnce()
	})

	it('says so when the file cannot be written', async () => {
		vi.spyOn(console, 'error').mockImplementation(() => undefined)
		disk.writeTextFile.mockRejectedValue('Access is denied. (os error 5)')
		await expect(exporter().save()).resolves.toBe(false)
		expect(toast.error).toHaveBeenCalledWith(expect.stringContaining('Access is denied'), expect.anything())
		expect(toast.success).not.toHaveBeenCalled()
	})
})
