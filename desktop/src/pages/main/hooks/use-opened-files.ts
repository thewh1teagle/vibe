import { useEffect } from 'react'
import { useFilesContext } from '~/providers/files-provider'

/** Files opened with Vibe from the system join the queue like dropped ones, once the page is `ready`. */
export function useOpenedFiles(onPaths: (paths: string[]) => void, ready: boolean) {
	const { files, setFiles } = useFilesContext()

	useEffect(() => {
		if (!ready || files.length === 0) return
		// Only these: more may have arrived since this render.
		setFiles((previous) => previous.filter((file) => !files.includes(file)))
		onPaths(files.map((file) => file.path))
	}, [files, onPaths, ready, setFiles])
}
