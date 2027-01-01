import { motion } from 'framer-motion'
import { useEffect, useState } from 'react'
import { useSession } from '../session'
import { useTranscriptSearch } from '../hooks/use-transcript-search'
import { useTranscriptViewOptions, type TranscriptTab } from '../hooks/use-transcript-view'
import BatchBanner from './batch-banner'
import FasterModelHint from './faster-model-hint'
import FileQueue from './file-queue'
import { UnsavedBanner } from './job-notices'
import QueuePausedBanner from './queue-paused-banner'
import TranscriptToolbar from './transcript-toolbar'
import TranscriptView from './transcript-view'

export default function SessionView() {
	const { queue, summaries } = useSession()
	const [tab, setTab] = useState<TranscriptTab>('transcript')
	const options = useTranscriptViewOptions()
	const selected = queue.selectedJob
	// A saved transcript opened while the queue works is read on its own; the queue's rail and banners
	// belong to its files, and the way back to them is in the title bar.
	const reading = selected?.opened === true
	const multiple = !reading && queue.files.length > 1
	const search = useTranscriptSearch(selected?.segments, options.lines)
	const { setQuery } = search

	useEffect(() => {
		setQuery('')
		setTab('transcript')
	}, [queue.selectedId, setQuery])

	// A summary that starts, by hand or on its own, opens its tab once so the text is seen arriving.
	useEffect(() => {
		if (!summaries.showSummary) return
		if (summaries.showSummary === queue.selectedId) setTab('summary')
		summaries.clearShowSummary()
	}, [queue.selectedId, summaries])

	return (
		<motion.div
			initial={{ opacity: 0, y: 8 }}
			animate={{ opacity: 1, y: 0 }}
			transition={{ duration: 0.25, ease: 'easeOut' }}
			className="flex min-h-0 flex-1">
			{multiple && (
				<aside className="hidden w-[264px] shrink-0 border-e border-border md:block">
					<FileQueue />
				</aside>
			)}

			<div className="flex min-h-0 min-w-0 flex-1 flex-col">
				{!(reading && queue.background) && <BatchBanner />}
				{!reading && <QueuePausedBanner />}
				{!reading && <FasterModelHint />}
				<UnsavedBanner job={selected} />
				<TranscriptToolbar job={selected} search={search} options={options} tab={tab} setTab={setTab} />
				<div className="min-h-0 flex-1">
					{selected && (
						<TranscriptView
							job={selected}
							query={search.query}
							match={search.match}
							moves={search.moves}
							onMatchShown={search.markShown}
							options={options}
							tab={tab}
						/>
					)}
				</div>
			</div>
		</motion.div>
	)
}
