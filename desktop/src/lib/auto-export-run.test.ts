import { expect, it, vi } from 'vitest'
import { autoExportTranscript } from './auto-export-run'

const exportTranscript = vi.hoisted(() => vi.fn(async (_input: { summary?: string }) => null))
vi.mock('~/lib/auto-export', () => ({ exportTranscript, rewriteExport: vi.fn(), tauriExportIo: vi.fn() }))
vi.mock('~/lib/config-store', () => ({ readConfig: (_key: string, fallback: unknown) => fallback }))

it.each([
	[true, 'Short.'],
	[false, undefined],
	[undefined, undefined],
])('with the summary switch %s, an existing summary is exported as %s', async (summary, written) => {
	const preference = { autoExport: { enabled: true, summary }, exportOptions: {} } as unknown as Parameters<typeof autoExportTranscript>[1]
	const input = { name: 'a', path: '/a.mp3', segments: [{ start: 0, stop: 1, text: 'Hi' }], summary: 'Short.' }
	await autoExportTranscript(input, preference)
	expect(exportTranscript.mock.lastCall?.[0].summary).toBe(written)
})
