import { Button } from '~/components/ui/button'
import { m } from '~/paraglide/messages.js'

/** The quiet ask at the end of every download window. */
export default function SupportNote({ onOpenKofi }: { onOpenKofi: () => void }) {
	return (
		<div className="mt-3 border-t border-border pt-6 text-center">
			<p className="mx-auto max-w-[40ch] text-muted-foreground">{m['support-while-you-wait']()}</p>
			<Button variant="outline" className="mt-4" onClick={onOpenKofi}>
				{m['support-vibe']()}
			</Button>
		</div>
	)
}
