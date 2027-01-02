import { useEffect, useRef, useState } from 'react'
import { FileAudio } from 'lucide-react'
import { getLocale } from '~/paraglide/runtime.js'

/** How a meeting opens, as people say it in each language. */
const sentences: Record<string, string> = {
	en: 'Thanks for joining, everyone. Let’s go over what we decided last week, and who is doing what.',
	es: 'Gracias a todos por venir. Repasemos lo que decidimos la semana pasada y quién hace qué.',
	he: 'תודה שהצטרפתם. בואו נעבור על מה שהחלטנו בשבוע שעבר, ומי עושה מה.',
	ja: 'お集まりいただきありがとうございます。先週決めたことと、担当を確認しましょう。',
	fr: 'Merci à tous d’être là. Revoyons ce que nous avons décidé la semaine dernière, et qui fait quoi.',
	de: 'Danke, dass ihr da seid. Gehen wir durch, was wir letzte Woche beschlossen haben und wer was macht.',
	ar: 'شكرًا لحضوركم. لنراجع ما قررناه الأسبوع الماضي، ومن يقوم بماذا.',
	pt: 'Obrigado a todos por virem. Vamos rever o que decidimos na semana passada e quem faz o quê.',
	hi: 'आने के लिए सबका धन्यवाद। चलिए देखते हैं कि पिछले हफ्ते हमने क्या तय किया था और कौन क्या कर रहा है।',
	ko: '참석해 주셔서 감사합니다. 지난주에 결정한 내용과 담당자를 확인해 볼까요?',
	zh: '谢谢大家参加。我们来看一下上周的决定，以及各自的分工。',
	ru: 'Спасибо, что пришли. Давайте вспомним, что мы решили на прошлой неделе и кто что делает.',
	pl: 'Dziękuję wszystkim za przybycie. Przejdźmy przez to, co ustaliliśmy w zeszłym tygodniu i kto co robi.',
	cs: 'Děkuji všem, že jste přišli. Projděme si, co jsme minulý týden rozhodli a kdo co dělá.',
	bg: 'Благодаря, че се включихте. Нека минем през това, което решихме миналата седмица, и кой какво прави.',
	no: 'Takk for at dere kom. La oss gå gjennom hva vi bestemte forrige uke, og hvem som gjør hva.',
	'zh-HK': '謝謝大家參加。我們來看一下上週的決定，以及各自的分工。',
}

const SHOWN = 8
const WORD = 170
const PAUSE = 3200

const calm = () => matchMedia('(prefers-reduced-motion: reduce)').matches

/** The visitor's own language first, then the others. */
function ordered() {
	const locale = getLocale()
	const own = locale in sentences ? locale : locale.split('-')[0]
	return [own, ...Object.keys(sentences).filter((code) => code !== own && code.split('-')[0] !== own.split('-')[0])].slice(0, SHOWN)
}

const wordsOf = (code: string) => (/^(zh|ja)/.test(code) ? sentences[code].match(/.{1,2}/gu)! : sentences[code].split(/(?<= )/))

function ownName(code: string) {
	const name = new Intl.DisplayNames([code], { type: 'language' }).of(code.split('-')[0]) ?? code
	return name.charAt(0).toLocaleUpperCase(code) + name.slice(1)
}

/** What Vibe does, and nothing else: a recording becomes words, in one language after another. */
export default function Spoken() {
	const root = useRef<HTMLDivElement>(null)
	const [codes] = useState(ordered)
	const [active, setActive] = useState(0)
	const [chosen, setChosen] = useState(false)
	const [visible, setVisible] = useState(true)
	// The first one is already written, so nobody arrives at an empty space.
	const [written, setWritten] = useState(Infinity)
	const code = codes[active]
	const words = wordsOf(code)

	useEffect(() => {
		if (!root.current) return
		const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting))
		observer.observe(root.current)
		return () => observer.disconnect()
	}, [])

	useEffect(() => {
		if (!visible || calm()) return
		if (written >= words.length) {
			if (chosen) return
			const next = setTimeout(() => {
				setActive((active + 1) % codes.length)
				setWritten(0)
			}, PAUSE)
			return () => clearTimeout(next)
		}
		const timer = setTimeout(() => setWritten(written + 1), WORD)
		return () => clearTimeout(timer)
	}, [written, words.length, visible, chosen, active, codes.length])

	return (
		<div ref={root} className="rounded-[2rem] bg-tint px-6 py-8 sm:px-12 sm:py-10">
			<p aria-hidden dir="ltr" className="flex items-center justify-center gap-2 text-sm text-tint-ink">
				<FileAudio className="size-4" strokeWidth={1.75} />
				meeting.mp3
			</p>
			<div className="flex min-h-[15rem] items-center justify-center sm:min-h-[13rem]">
				<p
					key={code}
					lang={code}
					dir={/^(he|ar)/.test(code) ? 'rtl' : 'ltr'}
					className="max-w-[30ch] text-center text-[clamp(1.5rem,3.5vw,2.625rem)] font-medium leading-[1.3] tracking-[-0.02em] [&:dir(rtl)]:tracking-normal">
					{words.map((word, index) => (
						<span key={index} className={`transition-opacity duration-300 ${index < written ? '' : 'opacity-15'}`}>
							{word}
						</span>
					))}
				</p>
			</div>
			<div className="flex flex-wrap justify-center gap-x-5 gap-y-1">
				{codes.map((entry, index) => (
					<button
						key={entry}
						type="button"
						lang={entry}
						aria-pressed={index === active}
						onClick={() => {
							setChosen(true)
							setActive(index)
							setWritten(calm() ? Infinity : 0)
						}}
						className={`cursor-pointer py-1 text-sm transition-colors ${index === active ? 'font-semibold text-foreground' : 'text-tint-ink hover:text-foreground'}`}>
						{ownName(entry)}
					</button>
				))}
			</div>
		</div>
	)
}
