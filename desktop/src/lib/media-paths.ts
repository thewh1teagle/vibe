import { audioExtensions, videoExtensions } from './config'

export const mediaExtensions = [...audioExtensions, ...videoExtensions]

/** More files than this out of picked folders, and the user is asked before they all join the queue. */
export const MANY_FILES = 100

function isMediaFile(path: string) {
	const lower = path.toLowerCase()
	return mediaExtensions.some((extension) => lower.endsWith(`.${extension.toLowerCase()}`))
}

/**
 * Turn picked or dropped paths into media files: files stay, folders become every media file inside
 * them, subfolders included. Only what came out of folders, which the user never saw, can be too
 * many; saying no leaves those out and keeps the files that were picked by hand.
 */
export async function collectMedia(
	paths: string[],
	listFolder: (folder: string) => Promise<string[]>,
	confirmMany: (count: number) => Promise<boolean>,
): Promise<{ files: string[]; found: boolean }> {
	// A folder picked together with something inside it must not queue the same file twice.
	const picked = new Set(paths.filter(isMediaFile))
	const fromFolders = new Set<string>()
	for (const path of paths) {
		if (picked.has(path)) continue
		try {
			for (const file of await listFolder(path)) if (!picked.has(file)) fromFolders.add(file)
		} catch {
			picked.add(path)
		}
	}
	const found = picked.size + fromFolders.size > 0
	if (fromFolders.size > MANY_FILES && !(await confirmMany(fromFolders.size))) return { files: [...picked], found }
	return { files: [...picked, ...fromFolders], found }
}
