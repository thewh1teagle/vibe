import { expect, it, vi } from 'vitest'
import { autoExportTranscript } from './auto-export-run'

const exportTranscript = vi.hoisted(() => vi.fn(async (_input: { summary?: string }) => null))
vi.mock('~/lib/auto-export', () => ({ exportTranscript, rewriteExport: vi.fn(), tauriExportIo: vi.fn() }))
vi.mock('~/lib/config-store', () => ({ readConfig: (_key: string, fallback: unknown) => fallback }))

// The switch is about a summary that arrives later; one that is there already is part of "Export all".
it.each([true, false, undefined])('exports a summary that is already there with the switch %s', async (summary) => {
	const preference = { autoExport: { enabled: true, summary }, exportOptions: {} } as unknown as Parameters<typeof autoExportTranscript>[1]
	const input = { name: 'a', path: '/a.mp3', segments: [{ start: 0, stop: 1, text: 'Hi' }], summary: 'Short.' }
	await autoExportTranscript(input, preference)
	expect(exportTranscript.mock.lastCall?.[0].summary).toBe('Short.')
})
