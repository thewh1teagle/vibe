import { Gauge, X } from 'lucide-react'
import { useEffect, useRef } from 'react'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'
import { Button } from '~/components/ui/button'
import { formatModelSize } from '~/lib/model-catalog'
import { useSession } from '../session'

/** Isolated: model names are Latin and would be reordered inside a Hebrew sentence. */
const isolated = (text: string) => `\u2068${text}\u2069`

/** One line under the batch progress while a file is really slow: a faster model, and a click to get it. */
export default function FasterModelHint() {
	const { fasterModel: hint } = useSession()
	const cardRef = useRef<HTMLDivElement>(null)
	const hadFocus = useRef(false)
	const shown = hint !== null
	const step = !hint ? 'none' : hint.progress !== null ? 'downloading' : hint.ready ? 'ready' : 'offer'

	const markShown = useRef(hint?.markShown)
	markShown.current = hint?.markShown
	useEffect(() => {
		if (!shown) return
		// Long files run while nobody is looking, and the one offer is not spent on an empty chair.
		const look = () => document.hasFocus() && markShown.current?.()
		look()
		window.addEventListener('focus', look)
		return () => window.removeEventListener('focus', look)
	}, [shown])

	// Every step has its own button, so the keyboard would be left nowhere.
	useEffect(() => {
		if (hadFocus.current && document.activeElement === document.body) cardRef.current?.focus()
	}, [step])

	// The region is always there: a screen reader only announces what changes inside one it knows.
	return (
		<div role="status" aria-atomic="false">
			{hint && (
				<div
					ref={cardRef}
					tabIndex={-1}
					onFocus={() => (hadFocus.current = true)}
					onBlur={(event) => event.relatedTarget && (hadFocus.current = event.currentTarget.contains(event.relatedTarget))}
					className="mx-4 mt-3 mb-1 flex items-center gap-3 rounded-xl border border-border bg-muted/50 py-2 ps-3.5 pe-2 text-[12px] animate-in-smooth focus:outline-none">
					<Gauge aria-hidden className="h-4 w-4 shrink-0 text-muted-foreground" />
					<p className="min-w-0 flex-1 leading-[18px] text-foreground">
						{hint.ready ? m.fasterModelReady({ model: isolated(hint.model.name) }) : m.fasterModelHint({ model: isolated(hint.model.name) })}
					</p>
					<div aria-live="off" className="flex shrink-0 items-center gap-1.5">
						{step === 'offer' && (
							<>
								{!hint.installed && hint.model.size && (
									<bdi className="me-1 text-muted-foreground tabular-nums">{formatModelSize(hint.model.size, getLocale())}</bdi>
								)}
								<Button
									key="accept"
									size="sm"
									variant="outline"
									className={actionClass}
									disabled={hint.busy}
									onClick={() => void hint.accept()}>
									{hint.installed ? m.modelCatalogUse() : m.modelCatalogInstall()}
								</Button>
							</>
						)}
						{step === 'downloading' && (
							<>
								<bdi className="me-1 text-muted-foreground tabular-nums">{Math.round(hint.progress ?? 0)}%</bdi>
								<Button key="cancel" size="sm" variant="outline" className={actionClass} onClick={hint.cancelDownload}>
									{m.cancel()}
								</Button>
							</>
						)}
						{step === 'ready' && hint.startOver && (
							<Button key="start-over" size="sm" variant="outline" className={actionClass} onClick={hint.startOver}>
								{m.fasterModelStartOver()}
							</Button>
						)}
						{step !== 'downloading' && (
							<button
								type="button"
								onClick={hint.dismiss}
								aria-label={m.dismiss()}
								className="cursor-pointer rounded-full p-1 text-muted-foreground transition-colors duration-150 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/80">
								<X className="h-3.5 w-3.5" />
							</button>
						)}
					</div>
				</div>
			)}
		</div>
	)
}

const actionClass = 'h-7 rounded-full px-3 text-[12px]'
