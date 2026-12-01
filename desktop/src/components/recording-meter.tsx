import { Mic, Volume2 } from 'lucide-react'
import { m } from '~/paraglide/messages.js'
import type { SourceRole, SourceState } from '~/lib/recorder'
import { cn } from '~/lib/style'

/**
 * What one source row says besides its meter. A warning is a certain failure; "waiting" is system
 * audio with nothing playing, which is normal and must not look like one.
 */
export type SourceNote = 'no_signal' | 'failed' | 'waiting' | 'not_selected' | null

export function sourceNote(role: SourceRole, source: { state: SourceState; problem?: 'no_signal' | 'failed' | null } | undefined): SourceNote {
	if (!source) return 'not_selected'
	if (source.problem === 'no_signal') return 'no_signal'
	if (source.problem === 'failed' || source.state === 'failed') return 'failed'
	if (role === 'system' && (source.state === 'quiet' || source.state === 'no_data')) return 'waiting'
	return null
}

export function sourceNoteLabel(note: SourceNote) {
	switch (note) {
		case 'no_signal':
			return m.recordingIndicatorNoSignal()
		case 'failed':
			return m.recordingIndicatorFailed()
		case 'waiting':
			return m.recordingIndicatorWaiting()
		case 'not_selected':
			return m.recordingIndicatorNotSelected()
		default:
			return ''
	}
}

export function isWarning(note: SourceNote) {
	return note === 'no_signal' || note === 'failed'
}

export function SourceIcon({ role, className }: { role: SourceRole; className?: string }) {
	const Icon = role === 'mic' ? Mic : Volume2
	return <Icon aria-hidden className={className} />
}

const SEGMENTS = 8

/** Eight small bars, the last two "hot". Always left-to-right: a level is not text. */
export function SegmentMeter({ level, className, tone = 'light' }: { level: number; className?: string; tone?: 'light' | 'theme' }) {
	const lit = Math.round(Math.min(Math.max(level, 0), 1) * SEGMENTS)
	return (
		<span dir="ltr" aria-hidden className={cn('flex h-3.5 items-end gap-[2px]', className)}>
			{Array.from({ length: SEGMENTS }, (_, index) => (
				<span
					key={index}
					className={cn(
						'w-[3px] rounded-[1px] transition-[height,background-color] duration-100 ease-out',
						index < lit
							? index > 5
								? 'h-full bg-amber-400'
								: cn('h-full', tone === 'light' ? 'bg-emerald-400' : 'bg-success')
							: cn('h-1', tone === 'light' ? 'bg-white/20' : 'bg-muted-foreground/25'),
					)}
				/>
			))}
		</span>
	)
}

/** A horizontal level bar for the Record panel. */
export function LevelBar({ level, className }: { level: number; className?: string }) {
	const percent = Math.round(Math.min(Math.max(level, 0), 1) * 100)
	return (
		<span dir="ltr" aria-hidden className={cn('block h-1.5 overflow-hidden rounded-full bg-muted-foreground/15', className)}>
			<span className="block h-full rounded-full bg-foreground/80 transition-[width] duration-100 ease-out" style={{ width: `${percent}%` }} />
		</span>
	)
}
