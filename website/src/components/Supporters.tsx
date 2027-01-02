import { useEffect, useRef, useState } from 'react'
import { ArrowLeft, ArrowRight, Heart } from 'lucide-react'
import '@fontsource-variable/caveat'
import '@fontsource/gveret-levin'
import { Button } from '~/components/ui/button'
import supporters from '~/data/supporters.json'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'

// The few very long ones would set the card's height for all the others.
const messages = supporters.messages.filter((message) => message.text.length <= 170)

const SWIPE = 40
/** Time to read a message before the next one. */
const readingTime = (text: string) => 4000 + text.length * 45

/** What people wrote with their support, one note at a time, in handwriting and signed. */
export default function Supporters({ onOpenKofi }: { onOpenKofi: () => void }) {
	const root = useRef<HTMLDivElement>(null)
	const pressed = useRef<number | null>(null)
	const [index, setIndex] = useState(0)
	const [visible, setVisible] = useState(false)
	const [hovered, setHovered] = useState(false)
	const [focused, setFocused] = useState(false)
	// Once someone turns the messages by hand, they stop turning by themselves.
	const [taken, setTaken] = useState(false)
	const message = messages[index]

	useEffect(() => {
		if (!root.current) return
		const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting))
		observer.observe(root.current)
		return () => observer.disconnect()
	}, [])

	useEffect(() => {
		if (!visible || hovered || focused || taken || matchMedia('(prefers-reduced-motion: reduce)').matches) return
		const timer = setTimeout(() => setIndex((index + 1) % messages.length), readingTime(message.text))
		return () => clearTimeout(timer)
	}, [index, message.text, visible, hovered, focused, taken])

	function turn(step: 1 | -1) {
		setTaken(true)
		setIndex((index + step + messages.length) % messages.length)
	}

	function release(x: number) {
		if (pressed.current === null) return
		const moved = x - pressed.current
		pressed.current = null
		if (getSelection()?.toString()) return
		if (Math.abs(moved) < SWIPE) return turn(1)
		const forward = document.documentElement.dir === 'rtl' ? moved > 0 : moved < 0
		turn(forward ? 1 : -1)
	}

	return (
		<section className="section text-center">
			<div className="site-container">
			<Heart className="heart-beat mx-auto size-8 text-love" fill="currentColor" strokeWidth={0} aria-hidden />
			<h2 className="section-title mt-4">{m.supportersTitle()}</h2>
			<p className="mx-auto mt-3 max-w-[48ch] text-balance text-lg text-muted-foreground">
				{m.supportersText({ count: new Intl.NumberFormat(getLocale()).format(supporters.count) })}
			</p>

			<div
				ref={root}
				role="group"
				aria-label={m.supportersTitle()}
				className="mx-auto mt-[34px] max-w-2xl rounded-[2rem] bg-muted px-3 pb-3 pt-6 sm:px-5 sm:pb-4"
				onPointerEnter={(event) => event.pointerType === 'mouse' && setHovered(true)}
				onPointerLeave={() => setHovered(false)}
				onFocus={() => setFocused(true)}
				onBlur={() => setFocused(false)}>
				{/* The height and the lettering never change, so the arrows stay under the pointer from note to note. */}
				<figure aria-live={taken ? 'polite' : 'off'}>
					<div
						className="flex h-52 max-[22.5rem]:h-72 cursor-pointer touch-pan-y items-center justify-center px-3 sm:h-36 sm:px-10"
						onPointerDown={(event) => (pressed.current = event.button === 0 ? event.clientX : null)}
						onPointerUp={(event) => release(event.clientX)}
						onPointerCancel={() => (pressed.current = null)}>
						<blockquote key={index} dir="auto" className="handwritten message-in text-balance break-words">
							{message.text}
						</blockquote>
					</div>
					<figcaption className="flex items-center justify-between gap-3">
						<Button variant="ghost" size="icon" className="size-11 shrink-0" aria-label={m.messagesBack()} onClick={() => turn(-1)}>
							<ArrowLeft className="size-5 rtl:rotate-180" />
						</Button>
						<span key={index} dir="auto" className="handwritten message-in text-brand-text min-w-0 truncate px-2">
							{message.name}
						</span>
						<Button variant="ghost" size="icon" className="size-11 shrink-0" aria-label={m.messagesNext()} onClick={() => turn(1)}>
							<ArrowRight className="size-5 rtl:rotate-180" />
						</Button>
					</figcaption>
				</figure>
			</div>

			<Button variant="outline" size="lg" className="mt-[21px]" onClick={onOpenKofi}>
				{m['support-vibe']()}
			</Button>
			</div>
		</section>
	)
}
