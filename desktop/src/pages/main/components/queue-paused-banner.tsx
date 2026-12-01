import { CircleAlert } from 'lucide-react'
import { m } from '~/paraglide/messages.js'
import { Button } from '~/components/ui/button'
import { useSession } from '../session'

/**
 * The run stopped on something no file caused (a full disk, a busy engine). One message for the
 * whole queue, with the way on: the files behind it are still waiting, and Continue starts again
 * from the one that hit it.
 */
export default function QueuePausedBanner() {
	const { queue } = useSession()
	if (!queue.pause) return null
	const diskFull = queue.pause.reason === 'disk_full'

	return (
		<div role="alert" className="mx-4 mt-3 flex items-center gap-3 rounded-xl border border-destructive/35 bg-destructive/10 px-3.5 py-3 text-[12px]">
			<CircleAlert aria-hidden className="h-4 w-4 shrink-0 text-destructive" />
			<div className="min-w-0 flex-1">
				<p className="font-medium text-foreground">{diskFull ? m.queueDiskFullTitle() : m.queueBusyTitle()}</p>
				<p className="mt-0.5 text-muted-foreground">{diskFull ? m.queueDiskFullBody() : m.queueBusyBody()}</p>
			</div>
			<Button size="sm" className="shrink-0 rounded-full" onClick={queue.resume}>
				{m.queueContinue()}
			</Button>
		</div>
	)
}
