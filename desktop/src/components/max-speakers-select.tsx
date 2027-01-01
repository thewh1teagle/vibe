import { m } from '~/paraglide/messages.js'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '~/components/ui/select'
import { maxSpeakersChoices } from '~/lib/max-speakers'
import { cn } from '~/lib/style'
import { usePreferenceProvider } from '~/providers/preference'

const AUTO = 'auto'

/** What the chosen limit means: the model's own one, or what happens to the people past it. */
export function maxSpeakersNote(maxSpeakers: number | null) {
	return maxSpeakers === null ? m.diarizeMaxSpeakersNote() : m.maxSpeakersNote()
}

/** How many speakers to tell apart, at most. Never an exact count: fewer may be found. */
export default function MaxSpeakersSelect({ className }: { className?: string }) {
	const { maxSpeakers, setMaxSpeakers } = usePreferenceProvider()
	return (
		<Select value={maxSpeakers === null ? AUTO : String(maxSpeakers)} onValueChange={(value) => setMaxSpeakers(value === AUTO ? null : Number(value))}>
			<SelectTrigger aria-label={m.maxSpeakers()} className={cn('h-9 rounded-lg', className)}>
				<SelectValue />
			</SelectTrigger>
			<SelectContent>
				<SelectItem value={AUTO}>{m.maxSpeakersAuto()}</SelectItem>
				{maxSpeakersChoices.map((count) => (
					<SelectItem key={count} value={String(count)}>
						{m.maxSpeakersUpTo({ count: String(count) })}
					</SelectItem>
				))}
			</SelectContent>
		</Select>
	)
}

/** The picker as a quiet line under a speaker recognition switch. */
export function MaxSpeakersRow() {
	return (
		<div className="mt-1 flex items-center justify-between gap-3">
			<span className="text-[13px] text-muted-foreground">{m.maxSpeakers()}</span>
			<MaxSpeakersSelect className="-me-2 h-7 w-auto shrink-0 gap-1 border-transparent bg-transparent px-2 text-[13px] shadow-none hover:bg-muted/60" />
		</div>
	)
}
