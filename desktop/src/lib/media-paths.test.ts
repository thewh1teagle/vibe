import { describe, expect, it, vi } from 'vitest'
import { collectMedia, MANY_FILES } from './media-paths'

const many = Array.from({ length: MANY_FILES + 1 }, (_, index) => `/big/${index}.mp3`)
const folders: Record<string, string[]> = {
	'/talks': ['/talks/a.mp3', '/talks/2026/b.MP4'],
	'/empty': [],
	'/big': many,
}
const listFolder = async (folder: string) => {
	if (!(folder in folders)) throw new Error('unreadable')
	return folders[folder]
}

function collect(paths: string[], answer = true) {
	const confirm = vi.fn(async () => answer)
	return collectMedia(paths, listFolder, confirm).then((result) => ({ ...result, confirm }))
}

describe('collectMedia', () => {
	it('keeps files and replaces folders with the media inside them', async () => {
		const { files, confirm } = await collect(['/x.WAV', '/talks'])
		expect(files).toEqual(['/x.WAV', '/talks/a.mp3', '/talks/2026/b.MP4'])
		expect(confirm).not.toHaveBeenCalled()
	})

	it('reports that a folder without media held nothing', async () => {
		expect(await collect(['/empty'])).toMatchObject({ files: [], found: false })
	})

	it('queues a file once when it is picked together with its folder', async () => {
		expect((await collect(['/talks', '/talks/a.mp3'])).files).toEqual(['/talks/a.mp3', '/talks/2026/b.MP4'])
	})

	it('passes on a path that cannot be listed, so the queue can report it', async () => {
		expect((await collect(['/gone'])).files).toEqual(['/gone'])
	})

	it('asks about the folder files only, and no keeps the files picked by hand', async () => {
		const refused = await collect(['/x.wav', '/big'], false)
		expect(refused.confirm).toHaveBeenCalledWith(many.length)
		expect(refused).toMatchObject({ files: ['/x.wav'], found: true })
		expect((await collect(['/x.wav', '/big'])).files).toHaveLength(many.length + 1)
	})

	it('never asks about files picked one by one', async () => {
		expect((await collect(many)).confirm).not.toHaveBeenCalled()
	})
})
