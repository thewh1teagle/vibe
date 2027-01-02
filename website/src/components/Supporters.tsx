import { useState } from 'react'
import { Heart } from 'lucide-react'
import { Button } from '~/components/ui/button'
import supporters from '~/data/supporters.json'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'
import SupportButton from './SupportButton'

export default function Supporters({ onOpenKofi }: { onOpenKofi: () => void }) {
	const [all, setAll] = useState(false)
	const shown = all ? supporters.messages : supporters.messages.slice(0, supporters.featured)

	return (
		<section className="site-container mt-24 text-center lg:mt-28">
			<Heart className="heart-beat mx-auto size-10 text-love" fill="currentColor" strokeWidth={0} aria-hidden />
			<h2 className="section-title mt-5">{m.supportersTitle()}</h2>
			<p className="mx-auto mb-7 mt-4 max-w-[48ch] text-lg text-muted-foreground">
				{m.supportersText({ count: new Intl.NumberFormat(getLocale()).format(supporters.count) })}
			</p>
			<SupportButton onClick={onOpenKofi} />

			<div className="mt-10 gap-4 text-start sm:columns-2 lg:columns-3">
				{shown.map((message, index) => (
					<figure key={index} className={`mb-4 break-inside-avoid rounded-3xl bg-love-soft p-6 ${!all && index > 2 ? 'max-sm:hidden' : ''}`}>
						<blockquote dir="auto" className="break-words leading-7">
							{message.text}
						</blockquote>
						<figcaption dir="auto" className="mt-3 flex items-center gap-2 text-sm text-muted-foreground">
							<Heart className="size-3.5 shrink-0 text-love" fill="currentColor" strokeWidth={0} aria-hidden />
							{message.name}
						</figcaption>
					</figure>
				))}
			</div>
			{!all && (
				<Button variant="ghost" className="mt-2" onClick={() => setAll(true)}>
					{m.supportersMore()}
				</Button>
			)}
		</section>
	)
}
