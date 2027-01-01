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
 * them, subfolders included. `folderFiles` counts what came out of folders, which the user never saw.
 */
export async function expandMediaPaths(paths: string[], listFolder: (folder: string) => Promise<string[]>) {
	// A folder picked together with something inside it must not queue the same file twice.
	const files = new Set<string>()
	let folderFiles = 0
	for (const path of paths) {
		if (isMediaFile(path)) {
			files.add(path)
			continue
		}
		try {
			for (const file of await listFolder(path)) {
				if (files.has(file)) continue
				files.add(file)
				folderFiles += 1
			}
		} catch {
			files.add(path)
		}
	}
	return { files: [...files], folderFiles }
}
