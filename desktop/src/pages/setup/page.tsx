import { motion } from 'framer-motion'
import { m } from '~/paraglide/messages.js'
import { viewModel } from './view-model'
import { Progress } from '~/components/ui/progress'
import { Spinner } from '~/components/ui/spinner'
import { Button } from '~/components/ui/button'
import { Dialog, DialogContent } from '~/components/ui/dialog'
import { Tooltip, TooltipContent, TooltipTrigger } from '~/components/ui/tooltip'

function App() {
	const vm = viewModel()

	return (
		<div className="flex min-h-screen items-center justify-center px-5 py-10">
			<motion.div
				initial={{ opacity: 0, y: 8 }}
				animate={{ opacity: 1, y: 0 }}
				transition={{ duration: 0.22, ease: 'easeOut' }}
				className="w-full max-w-lg text-center">
				<p className="eyebrow">{m.setup({ defaultValue: 'Setup' })}</p>
				<h1 className="mt-4 text-balance text-[28px] font-semibold leading-[1.1] tracking-[-0.03em] md:text-[36px]">{m.downloadingModel()}</h1>

				<div className="mt-9 flex flex-col items-center gap-4">
					{vm.downloadProgress > 0 && (
						<>
							<Progress className="progress-aurora h-1.5 w-full max-w-sm bg-muted" value={vm.downloadProgress} />
							<div className="flex items-center gap-3 text-[13px] text-muted-foreground">
								<span dir="ltr" className="tabular-nums">
									{Math.round(vm.downloadProgress)}%
								</span>
								{!vm?.location?.state?.downloadURL && !vm.stopped && !vm.stalled && (
									<>
										<span className="h-1 w-1 rounded-full bg-border" />
										<span>{m.thisHappensOnce()}</span>
									</>
								)}
							</div>
						</>
					)}
					{(vm.downloadProgress === 0 || vm.isOnline === null) && !vm.stopped && <Spinner className="h-6 w-6 text-muted-foreground" />}
					{/* The backend is retrying by itself: the bar stays where it was. */}
					{vm.stalled && !vm.stopped && (
						<p role="status" className="text-[13px] text-muted-foreground">
							{m.downloadResuming({ percent: String(Math.round(vm.downloadProgress)) })}
						</p>
					)}
					{vm.stopped && (
						<div role="alert" className="flex items-center gap-3 text-[13px] text-foreground">
							<span className="min-w-0 break-words text-start">{vm.stopped}</span>
							<Button size="sm" className="shrink-0 rounded-full px-4" onClick={vm.downloadIfOnline}>
								{m.downloadRetry()}
							</Button>
						</div>
					)}
				</div>

				<Tooltip>
					<TooltipTrigger asChild>
						<Button
							variant="ghost"
							size="sm"
							className="mt-8 rounded-full px-4 text-[13px] font-medium text-muted-foreground hover:text-foreground"
							onClick={vm.cancelSetup}>
							{m.cancel()}
						</Button>
					</TooltipTrigger>
					<TooltipContent>{m.infoCancelDownload()}</TooltipContent>
				</Tooltip>
			</motion.div>

			<Dialog open={vm.isOnline === false}>
				<DialogContent className="rounded-2xl">
					<h2 className="text-center text-[22px] font-semibold tracking-[-0.03em]">{m.noConnection()}</h2>
					<p className="mt-2 text-center text-[13px] leading-relaxed text-muted-foreground">{m.infoManualDownload()}</p>
					<div className="mt-6 flex flex-col justify-center gap-2">
						<Button className="rounded-full" onClick={vm.downloadIfOnline}>
							{m.tryAgain()}
						</Button>
						<Button variant="ghost" size="sm" className="rounded-full text-muted-foreground hover:text-foreground" onClick={vm.cancelSetup}>
							{m.iPreferManualSetup()}
						</Button>
					</div>
				</DialogContent>
			</Dialog>
		</div>
	)
}

export default App
