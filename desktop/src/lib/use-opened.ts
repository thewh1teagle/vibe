import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useEffect } from 'react'
import { useNavigate } from 'react-router-dom'
import { pathToNamedPath } from './fs'
import { isDownloadLink } from './model-deep-link'
import { handleDownloadLink } from './model-deep-link-handler'
import type { ModifyState, NamedPath } from './types'

/**
 * Files and `vibe://` links the system asked the app to open, at launch or while it runs. The
 * backend (`opened.rs`) keeps them until they are taken, so none is lost before this listens.
 */
export function useOpened(setFiles: ModifyState<NamedPath[]>) {
	const navigate = useNavigate()

	useEffect(() => {
		async function take() {
			const opened = await invoke<string[]>('take_opened')
			const files = await Promise.all(opened.filter((item) => !item.toLowerCase().startsWith('vibe://')).map(pathToNamedPath))
			if (files.length > 0) setFiles((previous) => [...previous, ...files])
			const link = opened.find(isDownloadLink)
			if (link) await handleDownloadLink(link, navigate)
		}
		const report = (error: unknown) => console.error('could not open what the app was given:', error)
		const unlisten = listen('opened', () => void take().catch(report))
		void unlisten.then(take).catch(report)
		return () => void unlisten.then((dispose) => dispose())
	}, [])
}
