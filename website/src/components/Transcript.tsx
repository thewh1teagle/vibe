import { useLayoutEffect, useRef } from 'react'
import { Pause } from 'lucide-react'
import { m } from '~/paraglide/messages.js'

// The first moments of a morning meeting, worded the way people say it in each language.
const lines = [
	{ time: '0:00', name: m.sampleHost, text: m.sampleLine1, color: 'var(--aurora-1)' },
	{ time: '0:04', name: m.sampleGuest, text: m.sampleLine2, color: 'var(--aurora-3)', playing: true },
	{ time: '0:11', name: m.sampleHost, text: m.sampleLine3, color: 'var(--aurora-1)' },
	{ time: '0:15', name: m.sampleGuest, text: m.sampleLine4, color: 'var(--aurora-3)' },
]

/** More empty space than this in the hero would look like a gap. */
const MOST_SLACK = 160

/**
 * Gives the hero the little extra space that makes the first screen end right after the second line of
 * the conversation, whatever the screen's height and the language. Where that cannot be, on a very tall
 * or a very small screen, it ends after another line, and never through one.
 */
function useCleanFirstScreen() {
	const sheet = useRef<HTMLDivElement>(null)

	useLayoutEffect(() => {
		const root = document.documentElement
		// Kept from before when this runs again further down the page, where it cannot be measured.
		let slack = parseFloat(root.style.getPropertyValue('--hero-slack')) || 0

		function fit() {
			if (!sheet.current || scrollY > 0) return
			const room = root.clientHeight + slack
			const parts = [...sheet.current.querySelectorAll('[data-line]')]
			// A highlighted line starts right where the one before it ends; the others have air between them.
			const ends = parts.map((part) => part.getBoundingClientRect().bottom + (part.nextElementSibling?.hasAttribute('data-playing') ? -3 : 8))
			const second = parts.findIndex((part) => part.hasAttribute('data-playing'))
			const end = ends.slice(second).find((end) => end <= room && room - end <= MOST_SLACK) ?? ends.filter((end) => end <= room).at(-1)
			slack = end && end !== ends.at(-1) ? room - end : 0
			root.style.setProperty('--hero-slack', `${slack}px`)
		}

		fit()
		document.fonts.addEventListener('loadingdone', fit)
		addEventListener('resize', fit)
		return () => {
			document.fonts.removeEventListener('loadingdone', fit)
			removeEventListener('resize', fit)
		}
	})

	return sheet
}

/** What people come for: a conversation, written down. It has no frame and fades into the page below. */
export default function Transcript() {
	const sheet = useCleanFirstScreen()

	return (
		<div aria-hidden className="transcript site-container pointer-events-none relative isolate mt-[34px] short:mt-[21px] select-none">
			<div ref={sheet} className="transcript-sheet mx-auto max-w-[780px] overflow-hidden rounded-[34px] p-[21px] pb-[55px] text-start sm:p-[34px] sm:pb-[55px] min-[52rem]:pb-0 sm:shorter:pt-[21px]">
				<div dir="ltr" data-line className="flex items-center gap-4 text-sm tabular-nums text-muted-foreground">
					<span className="flex size-10 shrink-0 items-center justify-center rounded-full bg-foreground text-background">
						<Pause className="size-4" fill="currentColor" strokeWidth={0} />
					</span>
					0:07
					<span className="h-1 flex-1 overflow-hidden rounded-full bg-foreground/10">
						<span className="block h-full w-[30%] rounded-full bg-foreground" />
					</span>
					0:24
				</div>
				<div className="mt-[21px] shorter:mt-[13px]">
					{lines.map(({ time, name, text, color, playing }) => (
						<div key={time} data-line data-playing={playing} className={`-mx-[13px] rounded-[21px] px-[13px] py-[13px] ${playing ? 'transcript-playing' : ''}`}>
							<p className="flex items-center gap-2 text-sm">
								<span className="size-2 rounded-full" style={{ background: color }} />
								<span className="font-medium">{name()}</span>
								<span className="tabular-nums text-muted-foreground">{time}</span>
							</p>
							<p className="mt-1 hyphens-auto break-words text-lg leading-snug tracking-[-0.01em] sm:text-xl sm:leading-snug">{text()}</p>
						</div>
					))}
				</div>
			</div>
		</div>
	)
}
