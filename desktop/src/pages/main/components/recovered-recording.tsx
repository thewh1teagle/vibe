import * as dialog from '@tauri-apps/plugin-dialog'
import { AudioLines, TriangleAlert } from 'lucide-react'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'
import { Button } from '~/components/ui/button'
import { interruptedTitle } from '~/lib/recording-messages'
import { deleteTranscript, notifyTranscriptsChanged } from '~/lib/transcripts-store'
import { usePreferenceProvider } from '~/providers/preference'
import type { Job } from '../hooks/use-transcribe-queue'
import { useSession, type RecoveredRecording } from '../session'
import QuietRow from './quiet-row'

/**
 * A recording that Vibe was closed in the middle of, recovered at this launch and opened in front
 * of the user. It says what happened and what was saved, and leaves the two decisions to them:
 * transcribe it, or delete it (the normal delete, with its confirmation). Nothing is asked first
 * and nothing is transcribed unasked.
 */
export default function RecoveredRecordingCard({ job, info, dir }: { job: Job; info: RecoveredRecording; dir: 'ltr' | 'rtl' }) {
	const preference = usePreferenceProvider()
	const { queue, startNew, dismissRecoveredRecording } = useSession()

	function transcribe() {
		dismissRecoveredRecording(job.id)
		queue.transcribeJob(job.id)
	}

	async function remove() {
		if (!job.savedPath) return
		const confirmed = await dialog.ask(m.deleteTranscriptBody({ name: job.name }), { title: m.deleteTranscript(), kind: 'warning' })
		if (!confirmed || !(await deleteTranscript(job.savedPath))) return
		dismissRecoveredRecording(job.id)
		notifyTranscriptsChanged()
		startNew()
	}

	return (
		<div dir={dir} className="flex w-full max-w-md flex-col items-stretch gap-5 rounded-2xl border border-border/60 bg-card/55 p-6 shadow-xs">
			<div role="status" className="flex items-start gap-3 rounded-xl border border-amber-500/35 bg-amber-500/10 px-3.5 py-3">
				<TriangleAlert aria-hidden className="mt-0.5 h-4 w-4 shrink-0 text-amber-600 dark:text-amber-400" />
				<div className="min-w-0 text-start">
					<p className="text-sm font-semibold leading-5 text-foreground">{interruptedTitle(info.startedAt, info.durationMs, getLocale())}</p>
					<p className="mt-1 text-[13px] leading-5 text-muted-foreground">{m.recordingInterruptedInfo()}</p>
				</div>
			</div>
			<div className="flex justify-center">
				<QuietRow />
			</div>
			<div className="flex justify-center gap-2">
				<Button type="button" className="min-w-32" disabled={!preference.modelPath} onClick={transcribe}>
					<AudioLines className="h-4 w-4" />
					{m.transcribe()}
				</Button>
				<Button type="button" variant="ghost" className="min-w-24" onClick={() => void remove()}>
					{m.delete()}
				</Button>
			</div>
		</div>
	)
}
