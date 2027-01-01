import { openUrl } from '@tauri-apps/plugin-opener'
import { Check, Copy } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import { ModifyState } from '~/lib/types'
import { askAndResetApp, getIssueUrl } from '~/lib/app'
import { ErrorModalState } from '~/providers/error-modal'
import * as clipboard from '@tauri-apps/plugin-clipboard-manager'
import { collectLogs } from '~/lib/logs'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '~/components/ui/dialog'
import { Button } from '~/components/ui/button'
import { Textarea } from '~/components/ui/textarea'

const COPIED_MS = 2000

interface ErrorModalProps {
	state: ErrorModalState
	setState: ModifyState<ErrorModalState>
}

export default function ErrorModal({ state, setState }: ErrorModalProps) {
	const [copied, setCopied] = useState(false)
	const timer = useRef(0)
	useEffect(() => () => window.clearTimeout(timer.current), [])

	async function copy() {
		try {
			await clipboard.writeText(state?.log ?? '')
		} catch (error) {
			console.error('Failed to copy the error', error)
			toast.error(m.copyFailed(), { description: String(error), position: 'bottom-center' })
			return
		}
		setCopied(true)
		window.clearTimeout(timer.current)
		timer.current = window.setTimeout(() => setCopied(false), COPIED_MS)
	}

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
					<Textarea readOnly className="w-full max-h-28 pr-12" dir="ltr" value={state?.log} />
					<Button
						variant="ghost"
						size="sm"
						aria-label={copied ? m.copied() : m.exportCopy()}
						className="absolute right-1.5 top-1.5 h-8 min-w-8 gap-1.5 bg-card px-2 text-xs font-medium text-muted-foreground"
						onClick={() => void copy()}>
						{copied ? <Check className="text-success" /> : <Copy />}
						{copied && m.copied()}
					</Button>
				</div>
				<DialogFooter>
					<Button variant="ghost" className="text-muted-foreground sm:me-auto" onClick={askAndResetApp}>
						{m.resetApp()}
					</Button>
					<Button variant="secondary" onClick={() => setState?.({ log: '', open: false })}>
						{m.modalClose()}
					</Button>
					<Button onClick={reportIssue}>{m.reportIssue()}</Button>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	)
}
