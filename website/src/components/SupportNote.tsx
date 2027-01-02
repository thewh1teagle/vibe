import { Heart } from 'lucide-react'
import { Button } from '~/components/ui/button'
import { m } from '~/paraglide/messages.js'

/** The quiet ask at the end of every download window. */
export default function SupportNote({ onOpenKofi }: { onOpenKofi: () => void }) {
	return (
		<div className="mt-6 flex justify-center">
			<Button variant="outline" onClick={onOpenKofi}>
				<Heart className="size-4 text-love" fill="currentColor" strokeWidth={0} aria-hidden />
				{m['support-vibe']()}
			</Button>
		</div>
	)
}
