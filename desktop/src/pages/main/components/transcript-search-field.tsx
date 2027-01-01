import { ChevronDown, ChevronUp, Search, X } from 'lucide-react'
import type { RefObject } from 'react'
import { m } from '~/paraglide/messages.js'
import { Button } from '~/components/ui/button'
import type { TranscriptSearch } from '../hooks/use-transcript-search'

/** The toolbar's search row: the query, where the reader is among the matches, and the way between them. */
export function TranscriptSearchField({
	search,
	inputRef,
	onClose,
}: {
	search: TranscriptSearch
	inputRef: RefObject<HTMLInputElement | null>
	onClose: () => void
}) {
	const { query, setQuery, count, at, step } = search

	return (
		<>
			<Search className="h-4 w-4 shrink-0 text-muted-foreground" />
			<input
				ref={inputRef}
				autoFocus
				autoComplete="off"
				autoCorrect="off"
				autoCapitalize="none"
				spellCheck={false}
				value={query}
				onChange={(event) => setQuery(event.target.value)}
				onKeyDown={(event) => {
					// Enter and Esc also confirm and cancel an input method's suggestion.
					// WebKit ends the composition first and marks that key only with the legacy code 229.
					if (event.nativeEvent.isComposing || event.keyCode === 229) return
					if (event.key === 'Escape') onClose()
					if (event.key === 'Enter') step(event.shiftKey ? -1 : 1)
				}}
				placeholder={m.searchTranscript()}
				aria-label={m.searchTranscript()}
				className="h-9 w-full min-w-0 bg-transparent text-sm text-foreground placeholder:text-muted-foreground focus:outline-none"
			/>
			{query && (
				<>
					<span role="status" dir="ltr" className="shrink-0 text-[12px] whitespace-nowrap text-muted-foreground tabular-nums">
						{count > 0 ? `${at + 1} / ${count}` : '0'}
					</span>
					<div className="flex shrink-0 items-center">
						<Button
							variant="ghost"
							size="iconSm"
							onClick={() => step(-1)}
							disabled={count === 0}
							aria-label={m.previousMatch()}
							title={m.previousMatch()}
							className="rounded-full">
							<ChevronUp className="h-4 w-4" />
						</Button>
						<Button
							variant="ghost"
							size="iconSm"
							onClick={() => step(1)}
							disabled={count === 0}
							aria-label={m.nextMatch()}
							title={m.nextMatch()}
							className="rounded-full">
							<ChevronDown className="h-4 w-4" />
						</Button>
					</div>
				</>
			)}
			<Button variant="ghost" size="iconSm" onClick={onClose} aria-label={m.close()} className="shrink-0 rounded-full">
				<X className="h-4 w-4" />
			</Button>
		</>
	)
}
