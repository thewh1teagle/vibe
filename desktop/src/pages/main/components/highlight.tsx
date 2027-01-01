/** The text cut at every occurrence of the query, which the search counts the same way. */
export function splitByQuery(text: string, query: string) {
	if (!query) return [{ text, match: false }]
	// A capturing group puts the occurrences at the odd positions.
	const parts = text.split(new RegExp(`(${query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')})`, 'ig'))
	return parts.map((part, index) => ({ text: part, match: index % 2 === 1 }))
}

/** Text with every occurrence of the search query marked; `current` is the one the reader is at. */
export function Highlight({ text, query, current = -1 }: { text: string; query: string; current?: number }) {
	if (!query) return <>{text}</>
	return (
		<>
			{splitByQuery(text, query).map((part, index) =>
				part.match ? (
					<mark
						key={index}
						data-current={(index - 1) / 2 === current || undefined}
						className="rounded bg-primary/20 text-foreground data-current:bg-primary data-current:text-primary-foreground">
						{part.text}
					</mark>
				) : (
					<span key={index}>{part.text}</span>
				),
			)}
		</>
	)
}
