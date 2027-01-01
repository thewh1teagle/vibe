import { openUrl } from '@tauri-apps/plugin-opener'
import { m } from '~/paraglide/messages.js'
import { ReactComponent as CopyIcon } from '~/icons/copy.svg'
import { ModifyState } from '~/lib/types'
import { askAndResetApp, getIssueUrl } from '~/lib/app'
import { ErrorModalState } from '~/providers/error-modal'
import * as clipboard from '@tauri-apps/plugin-clipboard-manager'
import { collectLogs } from '~/lib/logs'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '~/components/ui/dialog'
import { Button } from '~/components/ui/button'
import { Textarea } from '~/components/ui/textarea'

interface ErrorModalProps {
	state: ErrorModalState
	setState: ModifyState<ErrorModalState>
}

export default function ErrorModal({ state, setState }: ErrorModalProps) {
	async function reportIssue() {
		let info = ''
		try {
			info = await collectLogs()
		} catch (e) {
			console.error(e)
			info = `Couldn't get info: ${e}`
		}

		const url = await getIssueUrl(state?.log + '\n' + info)
		openUrl(url)
	}

	return (
		<Dialog open={state?.open} onOpenChange={(open) => setState({ ...state, open })}>
			<DialogContent>
				<DialogHeader>
					<DialogTitle>{m.errorTitle()}</DialogTitle>
					<DialogDescription>{m.modalErrorBody()}</DialogDescription>
				</DialogHeader>
				<div className="relative">
					<Textarea readOnly className="w-full max-h-20" dir="ltr" value={state?.log} />
					<button
						type="button"
						aria-label={m.exportCopy()}
						className="absolute right-4 bottom-4 z-10 cursor-pointer rounded-sm opacity-50 hover:opacity-100 focus-visible:opacity-100"
						onClick={() => clipboard.writeText(state?.log ?? '')}>
						<CopyIcon className="h-6 w-6 stroke-foreground" />
					</button>
				</div>
				<div className="flex justify-center mt-3">
					<Button onClick={reportIssue}>{m.reportIssue()}</Button>
				</div>
				<DialogFooter className="sm:justify-between">
					<Button variant="ghost" className="text-muted-foreground" onClick={askAndResetApp}>
						{m.resetApp()}
					</Button>
					<Button variant="secondary" onClick={() => setState?.({ log: '', open: false })}>
						{m.modalClose()}
					</Button>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	)
}
