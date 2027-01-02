import { useEffect, useRef, useState } from 'react'
import { Copy, Download, Play, Plus, Search } from 'lucide-react'
import { recordings } from '~/data/soup'
import { getLocale } from '~/paraglide/runtime.js'

const SHOWN = 6
const WORD = 130
const PAUSE = 3500
const times = ['00:00', '00:04', '00:08', '00:12']

const calm = () => matchMedia('(prefers-reduced-motion: reduce)').matches

/** The visitor's own language first, then the others. */
function ordered() {
	const own = getLocale().split('-')[0]
	return [...recordings].sort((a, b) => Number(b.code === own) - Number(a.code === own)).slice(0, SHOWN)
}

/** Chinese and Japanese have no spaces between words. */
const wordsOf = (code: string, line: string) => (code === 'zh' || code === 'ja' ? line.match(/.{1,3}/gu)! : line.split(/(?<= )/))

/**
 * The app's main window, writing a transcript as it does in real life, one recording after another.
 * Each recording is the same story in another language. Choosing one in the list stays on it.
 */
export default function AppWindow() {
	const root = useRef<HTMLDivElement>(null)
	const [files] = useState(ordered)
	const [active, setActive] = useState(0)
	const [chosen, setChosen] = useState(false)
	const [visible, setVisible] = useState(true)
	const file = files[active]
	const lines = file.lines.map((line) => wordsOf(file.code, line))
	const total = lines.flat().length
	// The first one is already finished, so nobody arrives at an empty window.
	const [written, setWritten] = useState(Infinity)
	const rtl = file.code === 'he'

	useEffect(() => {
		if (!root.current) return
		const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting))
		observer.observe(root.current)
		return () => observer.disconnect()
	}, [])

	useEffect(() => {
		if (!visible || calm()) return
		if (written >= total) {
			if (chosen) return
			const next = setTimeout(() => {
				setActive((active + 1) % files.length)
				setWritten(0)
			}, PAUSE)
			return () => clearTimeout(next)
		}
		const timer = setTimeout(() => setWritten(written + 1), written === 0 ? 600 : WORD)
		return () => clearTimeout(timer)
	}, [written, total, visible, chosen, active, files.length])

	let before = 0
	return (
		<div
			ref={root}
			dir="ltr"
			className="mx-auto grid w-full max-w-[940px] overflow-hidden rounded-2xl border border-border bg-card text-left shadow-[0_40px_80px_-40px_rgb(12_14_20/0.35)] sm:grid-cols-[210px_1fr]">
			<aside className="border-e border-border bg-muted p-3 max-sm:hidden">
				<div aria-hidden className="flex gap-1.5 px-2 pb-5 pt-1.5">
					<span className="size-2.5 rounded-full bg-[#ff5f57]" />
					<span className="size-2.5 rounded-full bg-[#febc2e]" />
					<span className="size-2.5 rounded-full bg-[#28c840]" />
				</div>
				<p aria-hidden className="flex items-center gap-2 px-2.5 pb-4 text-[13px] font-medium">
					<Plus className="size-3.5 text-muted-foreground" /> New transcription
				</p>
				{files.map((entry, index) => (
					<button
						key={entry.code}
						type="button"
						lang={entry.code}
						aria-pressed={index === active}
						onClick={() => {
							setChosen(true)
							setActive(index)
							setWritten(calm() ? Infinity : 0)
						}}
						className={`block w-full cursor-pointer truncate rounded-lg px-2.5 py-2 text-start text-[13px] transition-colors ${
							index === active ? 'bg-foreground/[0.08] font-medium' : 'text-muted-foreground hover:bg-foreground/[0.04] hover:text-foreground'
						}`}>
						{entry.name}
					</button>
				))}
			</aside>

			<div aria-hidden className="flex min-w-0 flex-col">
				<div className="flex h-12 items-center gap-5 border-b border-border px-5 text-[13px] font-medium">
					<span className="flex items-center gap-1.5">
						<Download className="size-3.5 text-muted-foreground" /> Export
					</span>
					<span className="flex items-center gap-1.5">
						<Copy className="size-3.5 text-muted-foreground" /> Copy
					</span>
					<Search className="size-3.5 text-muted-foreground" />
				</div>
				<div lang={file.code} dir={rtl ? 'rtl' : 'ltr'} className="h-[19rem] px-5 py-6 text-start sm:h-[17.5rem] sm:px-8">
					<p className="mb-5 font-semibold">{file.name}</p>
					{lines.map((words, index) => {
						const shown = Math.max(0, written - before)
						before += words.length
						return (
							<div key={index} className={`flex gap-4 py-2 transition-opacity ${shown ? '' : 'opacity-0'}`}>
								<span className="shrink-0 font-mono text-xs leading-6 text-muted-foreground">{times[index]}</span>
								<span className="leading-6">
									{words.map((word, i) => (
										<span key={i} className={`transition-opacity duration-200 ${i < shown ? '' : 'opacity-0'}`}>
											{word}
										</span>
									))}
								</span>
							</div>
						)
					})}
				</div>
				<div className="flex h-14 items-center gap-4 border-t border-border px-5">
					<span className="flex size-8 items-center justify-center rounded-full bg-[#2563eb] text-white">
						<Play className="ms-0.5 size-3.5" fill="currentColor" strokeWidth={0} />
					</span>
					<span className="h-1 flex-1 rounded-full bg-muted" />
					<span className="font-mono text-xs text-muted-foreground">0:15</span>
				</div>
			</div>
		</div>
	)
}
