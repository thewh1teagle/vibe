import { openUrl } from '@tauri-apps/plugin-opener'
import { useEffect } from 'react'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import { updateVersionURL } from '~/lib/config'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { readConfig, writeConfig } from '~/lib/config-store'
import { isRosetta } from '~/lib/engine'
import { listenGpuFallback } from '~/lib/gpu-memory'

/** Things the app checks or listens for once, for as long as the main window lives. Renders nothing. */
export default function LaunchNotices() {
	// A model whose GPU run failed and whose CPU retry worked starts on the CPU from then on.
	useEffect(() => listenGpuFallback(), [])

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
