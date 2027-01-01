import { describe, expect, it, vi } from 'vitest'
import {
	DEFAULT_AUTO_EXPORT,
	exportTranscript,
	rewriteExport,
	sharedFolder,
	summarizeResults,
	type ExportIo,
	type ExportInput,
	type ExportRendering,
} from './auto-export'
import { transcriptToPdf } from '~/lib/pdf/transcript-pdf'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/path', () => ({ join: vi.fn(), dirname: vi.fn() }))
vi.mock('@tauri-apps/plugin-fs', () => ({ exists: vi.fn(), mkdir: vi.fn(), writeTextFile: vi.fn(), writeFile: vi.fn() }))
vi.mock('~/lib/docx', () => ({ toDocx: vi.fn() }))
vi.mock('~/lib/pdf/transcript-pdf', () => ({ transcriptToPdf: vi.fn() }))
vi.mock('~/lib/transcripts-store', () => ({ transcriptsFolder: vi.fn() }))

const input: ExportInput = {
	name: 'interview-02',
	path: '/rec/interview-02.mp4',
	segments: [{ start: 0, stop: 120, text: 'Hello there', speaker: 0 }],
}
const rendering: ExportRendering = {
	direction: 'ltr',
	theme: 'light',
	showTimestamps: true,
	showSpeakers: true,
	speakerLabel: 'Speaker',
	labels: { transcript: 'Transcript', summary: 'Summary' },
}
const messages = { skipped: (names: string) => `already had ${names}`, fallback: 'source folder is read-only' }

/** A fake disk: a set of existing paths, a log of writes, and one folder that refuses writes. */
function fakeIo(existing: string[] = [], readOnly: string | null = null) {
	const writes: string[] = []
	const io: ExportIo = {
		besidePath: async (source, suffix) => source.replace(/\.[^.]+$/, '') + suffix,
		projectsFolder: async () => '/projects',
		join: async (...parts) => parts.join('/'),
		dirname: async (path) => path.slice(0, path.lastIndexOf('/')),
		exists: async (path) => existing.includes(path),
		mkdir: async () => {},
		writeText: async (path) => {
			if (readOnly && path.startsWith(readOnly)) throw new Error('EACCES: permission denied')
			writes.push(path)
		},
		writeBytes: async (path) => {
			writes.push(path)
		},
		readBytes: async () => new Uint8Array(),
	}
	return { io, writes }
}

describe('exportTranscript', () => {
	it('writes every format beside the recording', async () => {
		const { io, writes } = fakeIo()
		const result = await exportTranscript(input, { ...DEFAULT_AUTO_EXPORT, formats: ['vtt', 'srt'] }, rendering, io, messages)
		expect(result.status).toBe('exported')
		expect(writes).toEqual(['/rec/interview-02.vtt', '/rec/interview-02.srt'])
		expect(result.folder).toBe('/rec')
	})

	it('still writes the other formats when no font can show the PDF', async () => {
		vi.mocked(transcriptToPdf).mockRejectedValueOnce(new Error('Install Noto Sans CJK JP'))
		const { io, writes } = fakeIo()
		const result = await exportTranscript(input, { ...DEFAULT_AUTO_EXPORT, formats: ['pdf', 'vtt'] }, rendering, io, messages)
		expect(result.status).toBe('failed')
		expect(result.detail).toContain('Install Noto Sans CJK JP')
		expect(writes).toEqual(['/rec/interview-02.vtt'])
	})

	it('keeps an existing file and says so, unless replace is on', async () => {
		const { io, writes } = fakeIo(['/rec/interview-02.vtt'])
		const kept = await exportTranscript(input, { ...DEFAULT_AUTO_EXPORT, formats: ['vtt'] }, rendering, io, messages)
		expect(kept.status).toBe('skipped')
		expect(kept.detail).toBe('already had interview-02.vtt')
		expect(writes).toEqual([])

		const replaced = await exportTranscript(input, { ...DEFAULT_AUTO_EXPORT, formats: ['vtt'], replace: true }, rendering, io, messages)
		expect(replaced.status).toBe('exported')
		expect(writes).toEqual(['/rec/interview-02.vtt'])
	})

	it('is exported, not skipped, when only some formats already exist', async () => {
		const { io, writes } = fakeIo(['/rec/interview-02.vtt'])
		const result = await exportTranscript(input, { ...DEFAULT_AUTO_EXPORT, formats: ['vtt', 'srt'] }, rendering, io, messages)
		expect(result.status).toBe('exported')
		expect(result.formats).toEqual(['srt'])
		expect(result.detail).toBe('already had interview-02.vtt')
		expect(writes).toEqual(['/rec/interview-02.srt'])
	})

	it('falls back to the projects folder when the recording folder is read-only', async () => {
		const { io, writes } = fakeIo([], '/rec')
		const result = await exportTranscript(input, { ...DEFAULT_AUTO_EXPORT, formats: ['vtt'] }, rendering, io, messages)
		expect(result.status).toBe('fallback')
		expect(result.detail).toBe('source folder is read-only')
		expect(writes).toEqual(['/projects/interview-02.vtt'])
	})

	it('writes to the chosen folder with the project name', async () => {
		const { io, writes } = fakeIo()
		const result = await exportTranscript(
			input,
			{ ...DEFAULT_AUTO_EXPORT, formats: ['srt'], destination: 'folder', folder: '/out' },
			rendering,
			io,
			messages,
		)
		expect(result.status).toBe('exported')
		expect(writes).toEqual(['/out/interview-02.srt'])
	})

	it('reports a failure instead of throwing', async () => {
		const { io } = fakeIo()
		io.writeText = async () => {
			throw new Error('disk full')
		}
		const result = await exportTranscript(input, { ...DEFAULT_AUTO_EXPORT, formats: ['vtt'] }, rendering, io, messages)
		expect(result.status).toBe('failed')
		expect(result.detail).toContain('disk full')
	})
})

describe('rewriteExport', () => {
	const settings = { ...DEFAULT_AUTO_EXPORT, destination: 'folder' as const, folder: '/out', replace: true }
	const withSummary = { ...input, summary: 'They said hello.' }

	/** A disk that keeps what was written. */
	function disk() {
		const { io } = fakeIo()
		const texts = new Map<string, string>()
		io.writeText = async (path, text) => void texts.set(path, text)
		io.writeBytes = async (path, bytes) => void texts.set(path, new TextDecoder().decode(bytes))
		io.readBytes = async (path) => new TextEncoder().encode(texts.get(path))
		io.exists = async (path) => texts.has(path)
		return { io, texts }
	}

	it('adds the summary to the files the export wrote, and only to those still there', async () => {
		const { io, texts } = disk()
		const exported = await exportTranscript(input, { ...settings, formats: ['md', 'normal'] }, rendering, io, messages)
		texts.delete('/out/interview-02.txt')
		await rewriteExport(withSummary, exported, rendering, io)
		expect([...texts.keys()]).toEqual(['/out/interview-02.md'])
		expect(texts.get('/out/interview-02.md')).toContain('Hello there')
		expect(texts.get('/out/interview-02.md')).toContain('They said hello.')
	})

	it('keeps what the user changed in a file since, and still updates the others', async () => {
		const { io, texts } = disk()
		vi.mocked(transcriptToPdf).mockImplementation(async (_segments, summary) => new TextEncoder().encode(`pdf ${summary}`))
		const exported = await exportTranscript(input, { ...settings, formats: ['md', 'pdf', 'normal'] }, rendering, io, messages)
		const fixed = texts.get('/out/interview-02.md')!.replace('Hello', 'Hallo')
		texts.set('/out/interview-02.md', fixed)
		await rewriteExport(withSummary, exported, rendering, io)
		expect(texts.get('/out/interview-02.md')).toBe(fixed)
		expect(texts.get('/out/interview-02.pdf')).toBe('pdf They said hello.')
		expect(texts.get('/out/interview-02.txt')).toContain('They said hello.')

		// A second summary follows the first, until the user edits that file too.
		await rewriteExport({ ...input, summary: 'Again.' }, exported, rendering, io)
		expect(texts.get('/out/interview-02.txt')).toContain('Again.')
		texts.set('/out/interview-02.txt', 'my notes')
		await rewriteExport(withSummary, exported, rendering, io)
		expect(texts.get('/out/interview-02.txt')).toBe('my notes')
	})

	it('reports a file that cannot be written after updating the others', async () => {
		const { io, texts } = disk()
		const exported = await exportTranscript(input, { ...settings, formats: ['md', 'normal'] }, rendering, io, messages)
		const { writeText } = io
		io.writeText = async (path, text) => {
			if (path.endsWith('.md')) throw new Error('locked')
			await writeText(path, text)
		}
		await expect(rewriteExport(withSummary, exported, rendering, io)).rejects.toThrow('locked')
		expect(texts.get('/out/interview-02.txt')).toContain('They said hello.')
	})

	it('leaves a file the export skipped alone', async () => {
		const { io, texts } = disk()
		texts.set('/out/interview-02.md', 'mine')
		const skipped = await exportTranscript(input, { ...settings, formats: ['md'], replace: false }, rendering, io, messages)
		await rewriteExport(withSummary, skipped, rendering, io)
		expect(texts.get('/out/interview-02.md')).toBe('mine')
	})

	it('keeps the text of a same-named recording that replaced the file', async () => {
		const { io, texts } = disk()
		const first = await exportTranscript(input, { ...settings, formats: ['md'] }, rendering, io, messages)
		const other = { ...input, segments: [{ start: 0, stop: 100, text: 'Another talk' }] }
		const second = await exportTranscript(other, { ...settings, formats: ['md'] }, rendering, io, messages)
		await rewriteExport(withSummary, first, rendering, io)
		expect(texts.get('/out/interview-02.md')).toContain('Another talk')
		expect(texts.get('/out/interview-02.md')).not.toContain('They said hello.')

		await rewriteExport({ ...other, summary: 'Second summary.' }, second, rendering, io)
		expect(texts.get('/out/interview-02.md')).toContain('Second summary.')
	})

	it('keeps every paragraph of a summary inside the VTT note', async () => {
		const { io, texts } = disk()
		const exported = await exportTranscript(input, { ...settings, formats: ['vtt'] }, rendering, io, messages)
		await rewriteExport({ ...input, summary: 'First.\n\n- One --> two\n \nLast.' }, exported, rendering, io)
		const blocks = texts.get('/out/interview-02.vtt')!.split('\n\n')
		expect(blocks[blocks.length - 1]).toBe('NOTE Summary\nFirst.\n- One -> two\nLast.')
	})

	it('never adds a summary to SRT', async () => {
		const { io, texts } = disk()
		const exported = await exportTranscript(input, { ...settings, formats: ['srt', 'vtt'] }, rendering, io, messages)
		await rewriteExport(withSummary, exported, rendering, io)
		expect(texts.get('/out/interview-02.srt')).not.toContain('They said hello.')
		expect(texts.get('/out/interview-02.vtt')).toContain('They said hello.')
	})
})

describe('summaries', () => {
	it('counts by outcome and finds the one shared folder', () => {
		const results = [
			{ status: 'exported' as const, paths: ['/rec/a.vtt'], formats: ['vtt' as const], folder: '/rec' },
			{ status: 'skipped' as const, paths: [], formats: [], folder: '/rec' },
			{ status: 'fallback' as const, paths: ['/projects/c.vtt'], formats: ['vtt' as const], folder: '/projects' },
		]
		expect(summarizeResults(results)).toEqual({ exported: 1, skipped: 1, fallback: 1, failed: 0 })
		expect(sharedFolder(results)).toBeNull()
		expect(sharedFolder(results.slice(0, 2))).toBe('/rec')
	})
})
