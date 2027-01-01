import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { openUrl } from '@tauri-apps/plugin-opener'
import { useEffect } from 'react'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import { updateVersionURL } from '~/lib/config'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { readConfig, writeConfig } from '~/lib/config-store'
import { isRosetta } from '~/lib/engine'
import { listenGpuFallback } from '~/lib/gpu-memory'
import { getModelsFolder } from '~/lib/model'

/** Things the app checks or listens for once, for as long as the main window lives. Renders nothing. */
export default function LaunchNotices() {
	// A model whose GPU run failed and whose CPU retry worked starts on the CPU from then on. That
	// changes how the app behaves, so it is said once, with the way back.
	useEffect(() => listenGpuFallback(() => void toast.info(m.gpuFailureRemembered(), { position: 'bottom-center', duration: 15_000 })), [])

	// The engine kept crashing until the backend started it with a lower CPU build, which it keeps.
	// That build is much slower, so the user has to know where it can be undone.
	useEffect(() => {
		const unlisten = listen('cpu_variant_fallback', () => void toast.info(m.cpuVariantLowered(), { position: 'bottom-center', duration: 15_000 }))
		return () => void unlisten.then((dispose) => dispose()).catch(() => undefined)
	}, [])

	// Partial downloads nobody came back for would stay for ever, gigabytes each. The backend only
	// removes the ones older than a week, and never one that is being written.
	useEffect(() => {
		void getModelsFolder()
			.then((folder) => invoke<string[]>('cleanup_partial_downloads', { folder }))
			.catch((error) => console.error('could not clean up partial downloads:', error))
	}, [])

	// The Intel build works on Apple silicon, only slowly. Say so once; the user may not know.
	useEffect(() => {
		if (readConfig(CONFIG_KEYS.rosettaNoticeShown, false)) return
		void isRosetta()
			.then((translated) => {
				if (!translated) return
				writeConfig(CONFIG_KEYS.rosettaNoticeShown, true)
				toast.info(m.rosettaNoticeTitle(), {
					description: m.rosettaNoticeBody(),
					duration: 30_000,
					action: { label: m.rosettaNoticeDownload(), onClick: () => void openUrl(updateVersionURL) },
				})
			})
			.catch((error) => console.error('could not check for Rosetta:', error))
	}, [])

	return null
}
