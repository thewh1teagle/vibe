import { openUrl } from '@tauri-apps/plugin-opener'
import { platform } from '@tauri-apps/plugin-os'
import { useEffect } from 'react'
import { m } from '~/paraglide/messages.js'
import { Button } from '~/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '~/components/ui/dialog'
import { updateVersionURL } from '~/lib/config'
import { checkEngineAtLaunch, reportEngineMissing, useEngineMissing } from '~/lib/engine'

/**
 * The engine binary is gone (antivirus quarantine is the usual cause on Windows). Said once at
 * launch and again by any transcription that runs into it, instead of a bug report nobody can act on.
 */
export default function EngineMissingDialog() {
	const missing = useEngineMissing()
	const file = platform() === 'windows' ? 'vibe-server.exe' : 'vibe-server'

	useEffect(() => {
		void checkEngineAtLaunch()
	}, [])

	return (
		<Dialog open={missing} onOpenChange={(open) => !open && reportEngineMissing(false)}>
			<DialogContent className="max-w-md">
				<DialogHeader>
					<DialogTitle>{m.engineMissingTitle()}</DialogTitle>
					<DialogDescription className="leading-relaxed">{m.engineMissingBody({ file })}</DialogDescription>
				</DialogHeader>
				<DialogFooter className="gap-2 sm:space-x-0">
					<Button variant="ghost" onClick={() => reportEngineMissing(false)}>
						{m.close()}
					</Button>
					<Button onClick={() => void openUrl(updateVersionURL)}>{m.engineMissingDownload()}</Button>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	)
}
