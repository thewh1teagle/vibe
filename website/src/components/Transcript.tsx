import { Pause } from 'lucide-react'
import { m } from '~/paraglide/messages.js'

const lines = [
	{ time: '0:00', name: m.sampleHost, text: m.sampleLine1, color: 'var(--aurora-1)' },
	{ time: '0:04', name: m.sampleGuest, text: m.sampleLine2, color: 'var(--aurora-3)', playing: true },
	{ time: '0:11', name: m.sampleHost, text: m.sampleLine3, color: 'var(--aurora-1)' },
	{ time: '0:15', name: m.sampleGuest, text: m.sampleLine4, color: 'var(--aurora-3)' },
]

/** What people come for: a conversation, written down. It has no frame and fades into the page below. */
export default function Transcript() {
	return (
		<div aria-hidden className="transcript site-container pointer-events-none relative isolate mt-[34px] select-none">
			<div className="transcript-sheet mx-auto max-w-[780px] overflow-hidden rounded-[34px] p-[21px] pb-[55px] text-start sm:p-[34px] sm:pb-[55px] min-[52rem]:pb-0">
				<div dir="ltr" className="flex items-center gap-4 text-sm tabular-nums text-muted-foreground">
					<span className="flex size-10 shrink-0 items-center justify-center rounded-full bg-foreground text-background">
						<Pause className="size-4" fill="currentColor" strokeWidth={0} />
					</span>
					0:07
					<span className="h-1 flex-1 overflow-hidden rounded-full bg-foreground/10">
						<span className="block h-full w-[30%] rounded-full bg-foreground" />
					</span>
					0:24
				</div>
				<div className="mt-[21px]">
					{lines.map(({ time, name, text, color, playing }) => (
						<div key={time} className={`-mx-[13px] rounded-[21px] px-[13px] py-[13px] ${playing ? 'transcript-playing' : ''}`}>
							<p className="flex items-center gap-2 text-sm">
								<span className="size-2 rounded-full" style={{ background: color }} />
								<span className="font-medium">{name()}</span>
								<span className="tabular-nums text-muted-foreground">{time}</span>
							</p>
							<p className="mt-1 text-lg leading-snug tracking-[-0.01em] sm:text-xl sm:leading-snug">{text()}</p>
						</div>
					))}
				</div>
			</div>
		</div>
	)
}
