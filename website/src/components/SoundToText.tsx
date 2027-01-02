import { useEffect, useRef, useState } from 'react'

/**
 * What Vibe does, without a word in any language: the sound of two people talking, whose bars
 * lie down one after another and become the lines of a transcript, each with its speaker.
 */
const TURNS = 4
const PER_TURN = 12
const STEP = 38
const HOLD = { sound: 1100, text: 4200 }

// Word lengths of each line; the first bar of a turn becomes the speaker's dot.
const words = [
	[5, 9, 4, 7, 11, 6, 8, 4, 10, 6, 7],
	[8, 4, 7, 10, 5, 6, 9, 4, 6, 0, 0],
	[4, 10, 6, 8, 5, 11, 4, 7, 9, 5, 8],
	[7, 5, 9, 4, 8, 6, 0, 0, 0, 0, 0],
]
const GAP = 1.3
const INDENT = 7

const bars = words.flatMap((line, turn) => {
	let x = INDENT
	return [null, ...line].map((width, index) => {
		const order = turn * PER_TURN + index
		const swell = Math.sin(((index + 0.7) / PER_TURN) * Math.PI)
		const sound = {
			insetInlineStart: `${(order / (TURNS * PER_TURN - 1)) * 99}%`,
			width: '0.85%',
			height: `${Math.round(10 + swell * (42 + 44 * Math.abs(Math.sin(order * 2.3))))}%`,
			top: '50%',
		}
		const top = `${12.5 + turn * 25}%`
		if (width === null) return { order, turn, sound, text: { insetInlineStart: '0%', width: '1.375rem', height: '1.375rem', top } }
		const text = { insetInlineStart: `${x}%`, width: `${width}%`, height: '0.625rem', top, opacity: width ? 1 : 0 }
		if (width) x += width + GAP
		return { order, turn, sound, text }
	})
})

const calm = () => matchMedia('(prefers-reduced-motion: reduce)').matches

export default function SoundToText() {
	const root = useRef<HTMLDivElement>(null)
	const [visible, setVisible] = useState(false)
	const [written, setWritten] = useState(calm)

	useEffect(() => {
		if (!root.current) return
		const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting), { threshold: 0.3 })
		observer.observe(root.current)
		return () => observer.disconnect()
	}, [])

	useEffect(() => {
		if (!visible || calm()) return
		const timer = setTimeout(() => setWritten(!written), written ? HOLD.text + bars.length * STEP : HOLD.sound + bars.length * STEP * 0.4)
		return () => clearTimeout(timer)
	}, [visible, written])

	return (
		<div ref={root} aria-hidden className="relative mx-auto h-44 max-w-[760px] sm:h-52">
			{bars.map((bar) => (
				<span
					key={bar.order}
					className={`sound-bar ${bar.turn % 2 ? 'bg-speaker-two' : 'bg-speaker-one'} ${written && bar.order % PER_TURN ? 'sound-bar-word' : ''}`}
					style={{ ...(written ? bar.text : bar.sound), transitionDelay: `${bar.order * (written ? STEP : STEP * 0.3)}ms` }}
				/>
			))}
		</div>
	)
}
