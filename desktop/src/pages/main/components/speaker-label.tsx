import { ChevronRight, Plus } from 'lucide-react'
import { useEffect, useId, useRef, useState } from 'react'
import { m } from '~/paraglide/messages.js'
import { Input } from '~/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '~/components/ui/popover'
import { speakerName, unknownSpeaker, type SpeakerNames } from '~/lib/transcript'
import { cn } from '~/lib/style'

interface SpeakerLabelProps {
	/** This line's speaker; undefined when diarization left the line unattributed. */
	speaker?: number
	/** Every speaker index the transcript knows, in order. */
	speakers: number[]
	speakerNames?: SpeakerNames
	/** A finished transcript can be edited; a running one only shows the label. */
	editable: boolean
	/**
	 * The speaker of the line above. The same one again shows its tag only on hover or focus, out of
	 * the text's way; a line without a speaker under a named one is marked, or it would seem to be theirs.
	 */
	speakerAbove?: number
	onRename: (speaker: number, name: string) => void
	/** Give every line of this speaker to another. `name` is what the editor calls this one, saved or not. */
	onMerge: (into: number, name: string) => void
	/** Move this line to another speaker, or to a brand-new one past the last index. */
	onAssign: (speaker: number) => void
}

const chipClass = 'me-2 align-baseline text-[11px] font-semibold text-muted-foreground'
const interactiveChipClass =
	'-mx-1 cursor-pointer rounded-md px-1 transition-colors duration-150 hover:bg-muted hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/80'
const choiceClass = 'max-w-full cursor-pointer truncate rounded-full border px-2.5 py-1 text-[12px] font-medium transition-colors duration-150'
const otherChoiceClass = 'border-border bg-muted/50 text-muted-foreground hover:text-foreground'

/**
 * The "Speaker N" tag in front of a line. Clicking it opens a small editor: the name typed there
 * replaces the tag on every line of that speaker, and clearing it brings the default back. The
 * same popover merges the whole speaker into another one, or moves just this line. Typing a name
 * another speaker has never merges them, as two people can share one. A line diarization missed gets
 * a dashed placeholder instead, so it can be given a speaker too.
 */
export function SpeakerLabel({ speaker, speakers, speakerNames, editable, speakerAbove, onRename, onMerge, onAssign }: SpeakerLabelProps) {
	const label = m.speakerPrefix()
	const repeated = speaker != null && speaker === speakerAbove
	const unknown = speaker == null && speakerAbove != null
	const current = speaker != null ? speakerNames?.[speaker] : undefined
	const [open, setOpen] = useState(false)
	const [draft, setDraft] = useState(current ?? '')
	const [merging, setMerging] = useState(false)
	const mergeId = useId()
	// Escape throws the draft away; every other way of closing (Enter, clicking elsewhere) keeps it.
	const cancelledRef = useRef(false)

	useEffect(() => {
		if (open) setDraft(current ?? '')
	}, [current, open])

	if (unknown && !editable) return <span className={chipClass}>{unknownSpeaker(label)}</span>
	if (speaker == null && (!editable || speakers.length === 0)) return null
	if (repeated && !editable) return null
	if (speaker != null && !editable) return <span className={chipClass}>{speakerName(speaker, label, speakerNames)}</span>

	function saveName() {
		if (speaker != null) onRename(speaker, draft)
	}

	function handleOpenChange(next: boolean) {
		if (next) setMerging(false)
		else if (!cancelledRef.current) saveName()
		cancelledRef.current = false
		setOpen(next)
	}

	function assign(target: number) {
		// The name edit still lands, then the line moves; the popover closes without saving twice.
		cancelledRef.current = true
		saveName()
		setOpen(false)
		if (target !== speaker) onAssign(target)
	}

	function merge(into: number) {
		// One change, name and lines together, so one undo takes it back.
		cancelledRef.current = true
		setOpen(false)
		onMerge(into, draft)
	}

	const others = speakers.filter((candidate) => candidate !== speaker)
	const nextSpeaker = speakers.length ? Math.max(...speakers) + 1 : 0

	return (
		<Popover open={open} onOpenChange={handleOpenChange}>
			<PopoverTrigger asChild>
				{speaker != null ? (
					<button
						type="button"
						title={m.renameSpeaker()}
						className={cn(
							chipClass,
							interactiveChipClass,
							repeated &&
								'absolute end-0 -top-3 z-10 me-0 border border-border bg-background opacity-0 group-hover:opacity-100 focus-visible:opacity-100 data-[state=open]:opacity-100',
						)}>
						{speakerName(speaker, label, speakerNames)}
					</button>
				) : (
					<button
						type="button"
						title={m.assignSpeaker()}
						className={cn(
							chipClass,
							interactiveChipClass,
							!unknown &&
								'inline-flex items-center gap-0.5 border border-dashed border-border text-muted-foreground/70 opacity-0 group-hover:opacity-100 focus-visible:opacity-100 data-[state=open]:opacity-100',
						)}>
						{unknown ? (
							unknownSpeaker(label)
						) : (
							<>
								<Plus className="h-3 w-3" />
								{label}
							</>
						)}
					</button>
				)}
			</PopoverTrigger>
			<PopoverContent
				align="start"
				collisionPadding={8}
				className="max-h-(--radix-popover-content-available-height) w-64 overflow-y-auto overscroll-contain rounded-2xl p-3"
				onEscapeKeyDown={() => {
					// Radix closes the popover on Escape; mark it so the close does not save the draft.
					cancelledRef.current = true
				}}>
				{speaker != null && (
					<form
						className="mb-3"
						onSubmit={(event) => {
							event.preventDefault()
							saveName()
							setOpen(false)
						}}>
						<p className="mb-2 text-[11px] font-medium tracking-[0.08em] text-muted-foreground uppercase">{m.renameSpeaker()}</p>
						<Input
							autoFocus
							value={draft}
							onChange={(event) => setDraft(event.target.value.slice(0, 64))}
							placeholder={`${label} ${speaker + 1}`}
							className="h-9"
						/>
						{others.length > 0 && (
							<button
								type="button"
								id={`${mergeId}-label`}
								aria-expanded={merging}
								aria-controls={mergeId}
								onClick={() => setMerging(!merging)}
								className="-mx-1 mt-1.5 flex cursor-pointer items-center gap-1 rounded-md px-1 py-0.5 text-start text-[12px] text-muted-foreground transition-colors duration-150 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/80">
								{m.mergeSpeaker()}
								<ChevronRight
									aria-hidden
									className={cn('h-3 w-3 shrink-0 transition-transform duration-150', merging ? 'rotate-90' : 'rtl:rotate-180')}
								/>
							</button>
						)}
					</form>
				)}
				{/* Both share one place, as tall as the taller: opening the choices moves nothing, and only one set can be clicked. */}
				<div className="grid *:[grid-area:1/1]">
					{speaker != null && others.length > 0 && (
						<div
							id={mergeId}
							role="group"
							aria-labelledby={`${mergeId}-label`}
							className={cn('flex min-w-0 flex-wrap content-start gap-1.5', !merging && 'invisible')}>
							{others.map((candidate) => (
								<button
									key={candidate}
									type="button"
									// Two people can share a name; the number tells them apart.
									title={`${label} ${candidate + 1}`}
									onClick={() => merge(candidate)}
									className={cn(choiceClass, otherChoiceClass)}>
									{speakerName(candidate, label, speakerNames)}
								</button>
							))}
						</div>
					)}
					<div className={cn('min-w-0', merging && 'invisible')}>
						<p className="mb-2 text-[11px] font-medium tracking-[0.08em] text-muted-foreground uppercase">{m.speakerOfThisLine()}</p>
						<div className="flex flex-wrap gap-1.5">
							{speakers.map((candidate) => (
								<button
									key={candidate}
									type="button"
									aria-pressed={candidate === speaker}
									onClick={() => assign(candidate)}
									className={cn(
										choiceClass,
										candidate === speaker ? 'border-foreground/20 bg-foreground text-background' : otherChoiceClass,
									)}>
									{speakerName(candidate, label, speakerNames)}
								</button>
							))}
							<button
								type="button"
								onClick={() => assign(nextSpeaker)}
								className="inline-flex cursor-pointer items-center gap-1 rounded-full border border-dashed border-border px-2.5 py-1 text-[12px] font-medium text-muted-foreground transition-colors duration-150 hover:text-foreground">
								<Plus className="h-3 w-3" />
								{m.newSpeaker()}
							</button>
						</div>
					</div>
				</div>
			</PopoverContent>
		</Popover>
	)
}
