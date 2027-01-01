// @vitest-environment jsdom

import { resolve } from 'node:path'
import { renderHook } from '@testing-library/react'
import { writeFile } from '@tauri-apps/plugin-fs'
import { toast } from 'sonner'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { useTranscriptExport } from './use-transcript-export'

const disk = vi.hoisted(() => ({ writeTextFile: vi.fn(), isFolderAvailable: vi.fn() }))
const config = vi.hoisted(() => ({ values: {} as Record<string, unknown> }))

// Node reads the embedded font from disk, not from the dev server's address.
vi.mock('~/assets/fonts/Rubik-Regular.ttf?url', () => ({
	default: resolve(import.meta.dirname, '../../../assets/fonts/Rubik-Regular.ttf'),
}))
vi.mock('@tauri-apps/api/core', () => ({
	// Any other command finds nothing: no installed font, for the PDF.
	invoke: async (command: string, args: unknown) => (command === 'is_folder_available' ? disk.isFolderAvailable(args) : undefined),
}))
vi.mock('@tauri-apps/api/path', () => ({
	dirname: async (path: string) => path.slice(0, path.lastIndexOf('/')),
	downloadDir: async () => '/downloads',
	join: async (...parts: string[]) => parts.join('/'),
}))
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText: vi.fn() }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ save: async ({ defaultPath }: { defaultPath: string }) => defaultPath }))
vi.mock('@tauri-apps/plugin-fs', () => ({ writeTextFile: disk.writeTextFile, writeFile: vi.fn() }))
vi.mock('sonner', () => ({ toast: { error: vi.fn(), success: vi.fn() } }))
vi.mock('~/lib/app', () => ({ openPath: vi.fn() }))
vi.mock('~/lib/config-store', () => ({
	usePersisted: (key: string, initial: unknown) => [config.values[key] ?? initial, (value: unknown) => (config.values[key] = value)],
}))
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
	beforeEach(() => {
		vi.clearAllMocks()
		config.values = {}
	})

	it('writes the previewed text and reports success', async () => {
		disk.writeTextFile.mockResolvedValue(undefined)
		await expect(exporter().save()).resolves.toBe(true)
		expect(disk.writeTextFile).toHaveBeenCalledWith(expect.stringMatching(/^\/downloads\/.+\.txt$/), 'Hello')
		expect(toast.success).toHaveBeenCalledOnce()
	})

	it('suggests the folder of the last export', async () => {
		config.values['transcript.exportFolder'] = '/work/notes'
		disk.isFolderAvailable.mockResolvedValue(true)
		await exporter().save()
		expect(disk.writeTextFile).toHaveBeenCalledWith('/work/notes/talk.txt', 'Hello')
		expect(config.values['transcript.exportFolder']).toBe('/work/notes')
	})

	it.each([
		['is gone or does not answer', () => disk.isFolderAvailable.mockResolvedValue(false)],
		['cannot be checked', () => disk.isFolderAvailable.mockRejectedValue('command failed')],
	])('goes back to Downloads when that folder %s', async (_, arrange) => {
		vi.spyOn(console, 'warn').mockImplementation(() => undefined)
		config.values['transcript.exportFolder'] = '/Volumes/usb'
		arrange()
		await exporter().save()
		expect(disk.writeTextFile).toHaveBeenCalledWith('/downloads/talk.txt', 'Hello')
		expect(config.values['transcript.exportFolder']).toBe('/downloads')
	})

	it('says so when the file cannot be written', async () => {
		vi.spyOn(console, 'error').mockImplementation(() => undefined)
		disk.writeTextFile.mockRejectedValue('Access is denied. (os error 5)')
		await expect(exporter().save()).resolves.toBe(false)
		expect(toast.error).toHaveBeenCalledWith(expect.stringContaining('Access is denied'), expect.anything())
		expect(toast.success).not.toHaveBeenCalled()
		expect(config.values['transcript.exportFolder']).toBeUndefined()
	})
	it('names the font to install when no font can show a PDF', async () => {
		vi.spyOn(console, 'error').mockImplementation(() => undefined)
		const japanese = [{ start: 0, stop: 100, text: 'こんにちは' }]
		const { result } = renderHook(() =>
			useTranscriptExport({ segments: japanese, file, format: 'pdf', content: 'transcript', showTimestamps: false, showSpeakers: false }),
		)
		await expect(result.current.save()).resolves.toBe(false)
		expect(toast.error).toHaveBeenCalledWith(expect.stringContaining('Noto Sans CJK JP'), expect.anything())
		expect(writeFile).not.toHaveBeenCalled()
		expect(toast.success).not.toHaveBeenCalled()
	}, 30_000)
})
