import { Copy, Download, Mic, Pause, Play, Search, Square, Volume2 } from 'lucide-react'

/**
 * Pieces of the app, drawn with its own layout and words. In code rather than as screenshots, so
 * they stay sharp, follow the theme and weigh nothing. The app itself is the reference.
 */
const shell = 'pointer-events-none w-full select-none rounded-2xl border border-border bg-card text-left shadow-[0_24px_60px_-28px_rgb(12_14_20/0.35)]'

export function RecorderPiece() {
	return (
		<div aria-hidden dir="ltr" className={`${shell} mx-auto max-w-[440px] p-6 sm:p-7`}>
			<p className="text-center font-mono text-[2rem] leading-none">24:16</p>
			<div className="mt-8 space-y-5">
				{[
					{ icon: Mic, name: 'Microphone', device: 'MacBook Pro Microphone', delay: '0s' },
					{ icon: Volume2, name: 'System audio', device: 'MacBook Pro Speakers', delay: '-0.7s' },
				].map((source) => (
					<div key={source.name} className="flex items-center gap-3">
						<source.icon className="size-4 shrink-0 text-muted-foreground" />
						<span className="min-w-0 flex-1">
							<span className="block text-sm">{source.name}</span>
							<span className="block truncate text-xs text-muted-foreground">{source.device}</span>
						</span>
						<span className="h-1.5 w-28 overflow-hidden rounded-full bg-muted sm:w-36">
							<span className="level block h-full rounded-full bg-foreground/55" style={{ animationDelay: source.delay }} />
						</span>
					</div>
				))}
			</div>
			<div className="mt-7 grid grid-cols-2 gap-2 text-[13px] font-medium">
				<span className="flex h-10 items-center justify-center gap-2 rounded-full border border-border">
					<Pause className="size-3.5" fill="currentColor" strokeWidth={0} /> Pause
				</span>
				<span className="flex h-10 items-center justify-center gap-2 rounded-full bg-[#2f5bd3] text-white">
					<Square className="size-3" fill="currentColor" strokeWidth={0} /> Stop
				</span>
			</div>
		</div>
	)
}

const talk = [
	{ who: 'Maya', color: 'text-[#3b6fe0] dark:text-[#82abff]', time: '00:04', text: 'Before we start, did everyone get the new plan?' },
	{ who: 'Daniel', color: 'text-[#a24fb8] dark:text-[#dc9bee]', time: '00:08', text: 'I did. The second page still has the old dates.' },
	{ who: 'Maya', color: 'text-[#3b6fe0] dark:text-[#82abff]', time: '00:13', text: 'Good catch. Let’s fix that first, then the budget.', active: true },
]

export function TranscriptPiece() {
	return (
		<div aria-hidden dir="ltr" className={`${shell} overflow-hidden`}>
			<div className="flex h-12 items-center gap-5 border-b border-border px-5 text-[13px] font-medium">
				<span className="flex items-center gap-2">
					<Download className="size-4 text-muted-foreground" /> Export
				</span>
				<span className="flex items-center gap-2">
					<Copy className="size-4 text-muted-foreground" /> Copy
				</span>
				<Search className="size-4 text-muted-foreground" />
			</div>
			<div className="space-y-5 px-5 py-7 sm:px-8">
				{talk.map((line) => (
					<div key={line.time} className={`flex gap-4 rounded-xl px-3 py-2 ${line.active ? 'bg-muted' : ''}`}>
						<span className="pt-0.5 font-mono text-xs leading-5 text-muted-foreground">{line.time}</span>
						<span>
							<span className={`block text-[13px] font-medium ${line.color}`}>{line.who}</span>
							<span className="block text-[15px] leading-6">{line.text}</span>
						</span>
					</div>
				))}
			</div>
			<div className="flex h-14 items-center gap-4 border-t border-border px-5">
				<span className="flex size-8 items-center justify-center rounded-full bg-[#2f5bd3] text-white">
					<Play className="ms-0.5 size-3.5" fill="currentColor" strokeWidth={0} />
				</span>
				<span className="font-mono text-xs text-muted-foreground">0:14</span>
				<span className="h-1 flex-1 overflow-hidden rounded-full bg-muted">
					<span className="block h-full w-[18%] rounded-full bg-foreground/60" />
				</span>
				<span className="font-mono text-xs text-muted-foreground">31:20</span>
			</div>
		</div>
	)
}

export function DictationPiece() {
	return (
		<div aria-hidden dir="ltr" className="relative mx-auto w-full max-w-[460px] pb-8">
			<div className={`${shell} p-6`}>
				<p className="border-b border-border pb-3 text-[13px] text-muted-foreground">To: Noa</p>
				<p className="pt-4 text-[15px] leading-7">
					Hi Noa, the recording from this morning is ready. I’ll send the summary after lunch
					<span className="ms-0.5 inline-block h-5 w-[2px] translate-y-1 bg-brand" />
				</p>
				<div className="h-14" />
			</div>
			<div className="absolute inset-x-0 bottom-0 flex justify-center">
				<span className="flex h-12 items-center gap-3 rounded-full bg-[#16181d] px-5 text-[13px] text-white shadow-xl ring-1 ring-white/10">
					<span className="flex h-4 items-center gap-[3px]">
						{[8, 14, 10, 16, 7].map((height, index) => (
							<span key={index} className="w-[3px] rounded-full bg-[#8fa0ff]" style={{ height }} />
						))}
					</span>
					Listening…
				</span>
			</div>
		</div>
	)
}
