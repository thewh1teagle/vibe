import { useState } from 'react'
import { Button } from '~/components/ui/button'
import supporters from '~/data/supporters.json'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'

export default function Supporters({ onOpenKofi }: { onOpenKofi: () => void }) {
	const [all, setAll] = useState(false)
	const shown = all ? supporters.messages : supporters.messages.slice(0, supporters.featured)

	return (
		<section className="site-container mt-32 lg:mt-48">
			<div className="flex flex-col gap-8 sm:flex-row sm:items-end sm:justify-between">
				<div>
					<h2 className="section-title max-w-[17ch]">{m.supportersTitle()}</h2>
					<p className="mt-5 text-lg text-muted-foreground">
						{m.supportersText({ count: new Intl.NumberFormat(getLocale()).format(supporters.count) })}
					</p>
				</div>
				<Button variant="outline" size="lg" onClick={onOpenKofi}>
					{m['support-project']()}
				</Button>
			</div>

			<div className="mt-14 gap-x-12 sm:columns-2 lg:columns-3">
				{shown.map((message, index) => (
					<figure key={index} className="break-inside-avoid border-t border-border py-7">
						<blockquote dir="auto" className="break-words text-[17px] leading-7">
							{message.text}
						</blockquote>
						<figcaption dir="auto" className="mt-3 text-sm text-muted-foreground">
							{message.name}
						</figcaption>
					</figure>
				))}
			</div>
			{!all && (
				<Button variant="ghost" className="-ms-4 mt-4" onClick={() => setAll(true)}>
					{m.supportersMore()}
				</Button>
			)}
		</section>
	)
}
