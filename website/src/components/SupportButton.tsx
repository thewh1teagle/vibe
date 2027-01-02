import { Heart } from 'lucide-react'
import { m } from '~/paraglide/messages.js'

/** The heart. Everywhere the site asks for support, it looks like this. */
export default function SupportButton({ onClick, small }: { onClick: () => void; small?: boolean }) {
	return (
		<button
			type="button"
			onClick={onClick}
			className={`love group inline-flex shrink-0 cursor-pointer items-center justify-center gap-2 rounded-full font-medium transition-colors ${small ? 'h-9 px-3.5 text-sm' : 'h-12 px-6'}`}>
			<Heart className={`heart ${small ? 'size-4' : 'size-5'}`} fill="currentColor" strokeWidth={0} />
			{m['support-vibe']()}
		</button>
	)
}
