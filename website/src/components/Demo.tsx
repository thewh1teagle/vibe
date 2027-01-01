import { useEffect, useRef, useState } from 'react'
import { Pause, Play } from 'lucide-react'
import demo from '~/data/demo.json'
import { m } from '~/paraglide/messages.js'

/** `1:05` */
function clock(seconds: number) {
	return `${Math.floor(seconds / 60)}:${String(Math.floor(seconds % 60)).padStart(2, '0')}`
}

/**
 * A real recording with Vibe's own transcript of it: each word lights up as it is said, and a click
 * on a word plays from there. The file is fetched only on the first play.
 */
export default function Demo() {
	const audio = useRef<HTMLAudioElement>(null)
	const [playing, setPlaying] = useState(false)
	const [time, setTime] = useState(0)
	// Before the first play the whole text reads as finished, which is what it is.
	const [touched, setTouched] = useState(false)

	useEffect(() => {
		if (!playing) return
		let frame = 0
		const tick = () => {
			setTime(audio.current?.currentTime ?? 0)
			frame = requestAnimationFrame(tick)
		}
		tick()
		return () => cancelAnimationFrame(frame)
	}, [playing])

	function play(from?: number) {
		const player = audio.current
		if (!player) return
		setTouched(true)
		if (from !== undefined) {
			player.currentTime = from
			setTime(from)
		}
		player.play().catch(() => setPlaying(false))
	}

	const current = touched ? demo.words.filter((word) => word.start <= time + 0.05).length - 1 : -1

	return (
		<figure dir="ltr" className="rounded-[2rem] bg-muted p-6 text-left sm:p-10 lg:p-14">
			<audio
				ref={audio}
				src={`${import.meta.env.BASE_URL}demo.mp3`}
				preload="none"
				onPlay={() => setPlaying(true)}
				onPause={() => setPlaying(false)}
				onEnded={() => {
					setPlaying(false)
					setTouched(false)
					setTime(0)
				}}
			/>

			<p lang="en" className="max-w-[24ch] text-[clamp(1.625rem,4.2vw,3.25rem)] font-medium leading-[1.22] tracking-[-0.03em]">
				{demo.words.map((word, index) => {
					const state = !touched || index < current ? '' : index === current ? 'spoken-now' : 'text-foreground/25'
					return (
						<span key={index}>
							<button
								type="button"
								tabIndex={-1}
								onClick={() => play(word.start)}
								className={`cursor-pointer rounded-md text-start transition-colors duration-150 hover:text-brand-text ${state}`}>
								{word.text}
							</button>{' '}
						</span>
					)
				})}
			</p>

			<div className="mt-10 flex items-center gap-4 sm:gap-6 lg:mt-14">
				<button
					type="button"
					onClick={() => (playing ? audio.current?.pause() : play())}
					aria-label={playing ? m.demoPause() : m.demoPlay()}
					className="flex size-14 shrink-0 cursor-pointer items-center justify-center rounded-full bg-brand text-white transition-transform duration-150 hover:scale-105 active:scale-95 sm:size-16">
					{playing ? <Pause className="size-6" fill="currentColor" strokeWidth={0} /> : <Play className="ms-1 size-6" fill="currentColor" strokeWidth={0} />}
				</button>

				<div className="relative h-16 min-w-0 flex-1 sm:h-20">
					<div aria-hidden className="flex h-full items-center justify-between overflow-hidden">
						{demo.peaks.map((peak, index) => (
							<span
								key={index}
								className={`w-[3px] shrink-0 rounded-full odd:max-sm:hidden ${
									touched && (index + 0.5) / demo.peaks.length <= time / demo.duration ? 'bg-brand' : 'bg-foreground/20'
								}`}
								style={{ height: `${peak * 100}%` }}
							/>
						))}
					</div>
					<input
						type="range"
						min={0}
						max={demo.duration}
						step={0.1}
						value={time}
						onChange={(event) => play(Number(event.target.value))}
						aria-label={m.demoSeek()}
						aria-valuetext={clock(time)}
						className="absolute inset-0 h-full w-full cursor-pointer opacity-0"
					/>
				</div>

				<span className="hidden w-10 shrink-0 text-end text-sm tabular-nums text-muted-foreground sm:block">{clock(touched ? time : demo.duration)}</span>
			</div>

			<figcaption className="mt-6 text-sm text-muted-foreground" dir="auto">
				{m.demoCredit()}
			</figcaption>
		</figure>
	)
}
