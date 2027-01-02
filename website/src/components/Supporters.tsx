import { useRef } from 'react'
import { ArrowLeft, ArrowRight, Heart } from 'lucide-react'
import '@fontsource-variable/caveat'
import '@fontsource/gveret-levin'
import '@fontsource/kalam/400.css'
import '@fontsource/patrick-hand'
import { Button } from '~/components/ui/button'
import supporters from '~/data/supporters.json'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'

// Different lengths on purpose, so the same paper, hand and angle rarely meet twice.
const papers = ['letter-butter letter-lined', 'letter-sky', 'letter-rose', 'letter-white letter-grid', 'letter-mint letter-lined']
const hands = ['hand-caveat', 'hand-kalam', 'hand-patrick']
const angles = ['-1.6deg', '1.2deg', '-0.5deg', '2deg', '-2.1deg', '0.7deg', '1.5deg']

/** The notes people left with their support, as letters in one row: the page stays the same height however many there are. */
export default function Supporters({ onOpenKofi }: { onOpenKofi: () => void }) {
	const strip = useRef<HTMLDivElement>(null)

	function turn(direction: 1 | -1) {
		const element = strip.current
		if (!element) return
		const forward = getComputedStyle(element).direction === 'rtl' ? -1 : 1
		const calm = matchMedia('(prefers-reduced-motion: reduce)').matches
		element.scrollBy({ left: direction * forward * element.clientWidth * 0.7, behavior: calm ? 'auto' : 'smooth' })
	}

	return (
		<section className="mt-24 text-center lg:mt-28">
			<div className="site-container">
			<Heart className="heart-beat mx-auto size-10 text-love" fill="currentColor" strokeWidth={0} aria-hidden />
			<h2 className="section-title mt-5">{m.supportersTitle()}</h2>
			<p className="mx-auto mb-7 mt-4 max-w-[48ch] text-lg text-muted-foreground">
				{m.supportersText({ count: new Intl.NumberFormat(getLocale()).format(supporters.count) })}
			</p>
			<Button variant="outline" size="lg" onClick={onOpenKofi}>
				{m['support-vibe']()}
			</Button>

			</div>

			<div
				ref={strip}
				tabIndex={0}
				role="region"
				aria-label={m.supportersTitle()}
				className="letters mt-8 flex snap-x items-center gap-7 overflow-x-auto overscroll-x-contain py-8 text-start">
				{supporters.messages.map((message, index) => (
					<figure
						key={index}
						dir="auto"
						className={`letter shrink-0 snap-center ${message.text.length > 150 ? 'w-[24rem]' : 'w-[18rem]'} max-w-[82vw] ${papers[index % papers.length]} ${hands[index % hands.length]}`}
						style={{ rotate: angles[index % angles.length] }}>
						<blockquote className="break-words">{message.text}</blockquote>
						<figcaption className="text-end">{message.name}</figcaption>
					</figure>
				))}
			</div>
			<div className="mt-2 flex justify-center gap-2">
				<Button variant="outline" size="icon" aria-label={m.lettersBack()} onClick={() => turn(-1)}>
					<ArrowLeft className="rtl:rotate-180" />
				</Button>
				<Button variant="outline" size="icon" aria-label={m.lettersNext()} onClick={() => turn(1)}>
					<ArrowRight className="rtl:rotate-180" />
				</Button>
			</div>
		</section>
	)
}
