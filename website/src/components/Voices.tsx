import { useEffect, useRef, useState } from 'react'
import { getLocale } from '~/paraglide/runtime.js'

/** One everyday sentence, as people would say it in each language. */
const sentences: [code: string, text: string][] = [
	['en', 'Let’s start with the good news.'],
	['es', 'Empecemos por las buenas noticias.'],
	['he', 'בואו נתחיל מהחדשות הטובות.'],
	['ja', 'まずは良いニュースから。'],
	['fr', 'Commençons par les bonnes nouvelles.'],
	['hi', 'चलिए अच्छी खबर से शुरू करते हैं।'],
	['de', 'Fangen wir mit der guten Nachricht an.'],
	['ar', 'لنبدأ بالأخبار الجيدة.'],
	['pt', 'Vamos começar pelas boas notícias.'],
	['ko', '좋은 소식부터 시작할게요.'],
	['ru', 'Начнём с хороших новостей.'],
	['zh', '先说好消息吧。'],
	['pl', 'Zacznijmy od dobrych wiadomości.'],
	['cs', 'Začněme dobrými zprávami.'],
	['bg', 'Да започнем с добрите новини.'],
	['no', 'La oss begynne med de gode nyhetene.'],
]

const BARS = 96
const SPEAKING = 1700
const WRITTEN = 3000

/** Heights that look like speech: a few words, short gaps, quieter at the ends. */
const bars = Array.from({ length: BARS }, (_, i) => {
	const words = Math.abs(Math.sin(i * 0.33) * Math.cos(i * 0.11 + 0.6))
	const grain = 0.55 + 0.45 * Math.abs(Math.sin(i * 12.9898))
	return { height: 0.1 + 0.9 * words * grain, delay: -((i * 37) % 100) / 60, duration: 0.9 + ((i * 53) % 70) / 100 }
})

/**
 * What the app does, without a sound: a voice turns into a written sentence, in one language after
 * another, the visitor's own first. Decoration only. It rests while off screen, and shows a finished
 * sentence to people who asked for less motion.
 */
export default function Voices() {
	const root = useRef<HTMLDivElement>(null)
	const [index, setIndex] = useState(() =>
		Math.max(
			0,
			sentences.findIndex(([code]) => code === getLocale().split('-')[0]),
		),
	)
	const [written, setWritten] = useState(() => matchMedia('(prefers-reduced-motion: reduce)').matches)
	const [visible, setVisible] = useState(true)

	useEffect(() => {
		if (!root.current) return
		const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting))
		observer.observe(root.current)
		return () => observer.disconnect()
	}, [])

	useEffect(() => {
		if (!visible || matchMedia('(prefers-reduced-motion: reduce)').matches) return
		const timer = setTimeout(
			() => {
				if (written) setIndex((current) => (current + 1) % sentences.length)
				setWritten(!written)
			},
			written ? WRITTEN : SPEAKING,
		)
		return () => clearTimeout(timer)
	}, [written, visible])

	const [code, text] = sentences[index]
	const rtl = code === 'he' || code === 'ar'
	// Chinese and Japanese have no spaces between words.
	const words = code === 'zh' || code === 'ja' ? [...text] : text.split(' ').map((word) => `${word} `)

	return (
		<div ref={root} aria-hidden dir="ltr" data-written={written} data-resting={!visible} className="voices relative h-36 w-full select-none overflow-hidden sm:h-44">
			<div className="absolute inset-0 flex items-center justify-between gap-[3px]">
				{bars.map((bar, i) => {
					// The sentence is written in its own direction, and the sound gives way to it in the same order.
					const order = (rtl ? BARS - i : i) / BARS
					return (
						<span key={i} className={`voice-bar h-full flex-1 ${i % 2 ? 'max-sm:hidden' : ''} ${i < BARS * 0.2 || i >= BARS * 0.8 ? 'voice-edge' : ''}`} style={{ transitionDelay: written ? `${order * 500}ms` : '0ms' }}>
							<span
								className="voice-level"
								style={{
									height: `${bar.height * 100}%`,
									animationDelay: `${bar.delay}s`,
									animationDuration: `${bar.duration}s`,
									background: `color-mix(in oklab, #4c8df6, #8e6ce6 ${(i / BARS) * 100}%)`,
								}}
							/>
						</span>
					)
				})}
			</div>
			<p
				key={index}
				lang={code}
				dir={rtl ? 'rtl' : 'ltr'}
				className="absolute inset-0 flex items-center justify-center px-5 text-center text-[clamp(1.375rem,3.6vw,2.5rem)] font-medium leading-tight tracking-[-0.02em]">
				<span>
					{words.map((word, i) => (
						<span key={i} className="voice-word whitespace-pre-wrap" style={{ transitionDelay: written ? `${200 + (i / words.length) * 600}ms` : '0ms' }}>
							{word}
						</span>
					))}
				</span>
			</p>
		</div>
	)
}
