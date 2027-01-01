import { m } from '../paraglide/messages.js'
import { Button } from '~/components/ui/button'
import { Dialog, DialogContent, DialogTitle } from '~/components/ui/dialog'

interface PostDownloadProps {
	open: boolean
	onOpenChange: (open: boolean) => void
	onOpenKofi: () => void
}

const steps = [m['post-download-step-open-installer'], m['post-download-step-follow-prompts'], m['post-download-step-launch']]

export default function PostDownload({ open, onOpenChange, onOpenKofi }: PostDownloadProps) {
	return (
		<Dialog open={open} onOpenChange={onOpenChange}>
			<DialogContent className="w-[92vw] max-w-md p-7">
				<DialogTitle className="pe-8 text-xl font-semibold tracking-[-0.02em]">{m['your-download-is-starting']()}</DialogTitle>
				<ol className="mt-5 list-decimal space-y-2 ps-5 text-muted-foreground marker:text-foreground">
					{steps.map((step, index) => (
						<li key={index}>{step()}</li>
					))}
				</ol>
				<p className="mt-7 border-t border-border pt-6 text-muted-foreground">{m['support-while-you-wait']()}</p>
				<Button variant="outline" className="mt-4 w-full" onClick={onOpenKofi}>
					{m['support-project']()}
				</Button>
			</DialogContent>
		</Dialog>
	)
}
