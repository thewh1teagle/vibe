import { describe, expect, it } from 'vitest'
import { expandMediaPaths } from './media-paths'

const folders: Record<string, string[]> = {
	'/talks': ['/talks/a.mp3', '/talks/2026/b.MP4'],
	'/empty': [],
}
const listFolder = async (folder: string) => {
	if (!(folder in folders)) throw new Error('unreadable')
	return folders[folder]
}

describe('expandMediaPaths', () => {
	it('keeps files and replaces folders with the media inside them', async () => {
		expect(await expandMediaPaths(['/x.WAV', '/talks'], listFolder)).toEqual({
			files: ['/x.WAV', '/talks/a.mp3', '/talks/2026/b.MP4'],
			folderFiles: 2,
		})
	})

	it('reports an empty result for a folder without media', async () => {
		expect(await expandMediaPaths(['/empty'], listFolder)).toEqual({ files: [], folderFiles: 0 })
	})

	it('queues a file once when it is picked together with its folder', async () => {
		expect((await expandMediaPaths(['/talks/a.mp3', '/talks'], listFolder)).files).toEqual(['/talks/a.mp3', '/talks/2026/b.MP4'])
	})

	it('passes on a path that cannot be listed, so the queue can report it', async () => {
		expect(await expandMediaPaths(['/gone'], listFolder)).toEqual({ files: ['/gone'], folderFiles: 0 })
	})
})
