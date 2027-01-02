import { useEffect, useRef, useState } from 'react'
import { m } from '../paraglide/messages.js'
import { Button } from '~/components/ui/button'
import { Dialog, DialogContent, DialogTitle } from '~/components/ui/dialog'
import Chip from '~/icons/Chip'
import Github from '~/icons/Github'
import Linux from '~/icons/Linux'
import Mac from '~/icons/Mac'
import Windows from '~/icons/Windows'
import { onDownloadRequest } from '~/lib/download-intent'
import linuxInstallOptions from '~/lib/linux_install_options.json'
import { isVersionOverride, release } from '~/lib/release'
import CopyButton from './CopyButton'
import PostDownload from './PostDownload'
import SupportNote from './SupportNote'

type Platform = 'macos' | 'windows' | 'linux'

const platforms: Record<Platform, { name: string; icon: typeof Mac }> = {
	macos: { name: 'macOS', icon: Mac },
	windows: { name: 'Windows', icon: Windows },
	linux: { name: 'Linux', icon: Linux },
}

const assetOf = (platform: Platform, arch?: string) =>
	release.assets.find((asset) => asset.platform?.toLowerCase() === platform && (!arch || asset.arch === arch))

const windowsAsset = assetOf('windows')
const macSiliconAsset = assetOf('macos', 'darwin-aarch64')
const macIntelAsset = assetOf('macos', 'darwin-x86_64')

/** An iPad calls itself a Mac; the touch points give it away. */
function onPhone() {
	return /android|iphone|ipad|ipod|mobile/i.test(navigator.userAgent) || (/mac/i.test(navigator.platform) && navigator.maxTouchPoints > 1)
}

function ownPlatform(): Platform {
	const platform = navigator.platform?.toLowerCase() ?? ''
	if (platform.includes('win')) return 'windows'
	if (platform.includes('linux')) return 'linux'
	return 'macos'
}

/** The main download button. Every other Download button on the site hands its click to this one. */
export default function Cta({ onOpenKofi }: { onOpenKofi: () => void }) {
	const [own, setOwn] = useState(ownPlatform)
	const [phone] = useState(onPhone)
	const [dialog, setDialog] = useState<Platform | 'phone' | 'started' | null>(null)
	const open = (name: typeof dialog) => ({ open: dialog === name, onOpenChange: (next: boolean) => !next && setDialog(null) })

	function download(platform: Platform) {
		if (phone) return setDialog('phone')
		if (platform !== 'windows') return setDialog(platform)
		if (windowsAsset) window.location.assign(windowsAsset.url)
		setDialog('started')
	}

	const latest = useRef(download)
	latest.current = download
	useEffect(() => onDownloadRequest(() => latest.current(own)), [own])

	const Icon = platforms[own].icon

	return (
		<div id="download" className="flex shrink-0 scroll-mt-24 flex-col items-center">
			{/* Both as wide as the longer one, and wide enough that switching system does not move them. */}
			<div className="grid gap-3 sm:auto-cols-[minmax(16.75rem,1fr)] sm:grid-flow-col">
				<Button size="xl" onClick={() => download(own)}>
					{!phone && <Icon className="size-5" />}
					{phone ? m.download() : `${m['download-for']()}${platforms[own].name}`}
				</Button>
				<Button size="xl" variant="outline" className="border-foreground/15 bg-background/60 backdrop-blur-md hover:bg-background" asChild>
					<a href="https://github.com/thewh1teagle/vibe" target="_blank" rel="noreferrer">
						<Github width="20" height="20" />
						{m['star-on-github']()}
					</a>
				</Button>
			</div>
			<div className="mt-4 flex flex-col items-center gap-1.5">
				<div className="flex gap-1 rounded-full border border-foreground/15 bg-background/60 p-1 backdrop-blur-md">
					{(Object.keys(platforms) as Platform[]).map((platform) => {
						const { name, icon: PlatformIcon } = platforms[platform]
						return (
							<button
								key={platform}
								type="button"
								aria-label={name}
								title={name}
								aria-pressed={platform === own}
								onClick={() => setOwn(platform)}
								className={`flex size-9 cursor-pointer items-center justify-center rounded-full transition-colors ${
									platform === own ? 'bg-foreground/10 text-foreground' : 'text-muted-foreground hover:text-foreground'
								}`}>
								<PlatformIcon className="size-[18px]" />
							</button>
						)
					})}
				</div>
				<span dir="ltr" className="text-sm tabular-nums text-muted-foreground">
					{release.version}
					{isVersionOverride && ' beta'}
				</span>
			</div>

			<Dialog {...open('phone')}>
				<DialogContent className="w-[92vw] max-w-md p-7">
					<DialogTitle className="pe-8 text-xl font-semibold tracking-[-0.02em]">{m['download-on-pc']()}</DialogTitle>
					<p className="mt-2 text-muted-foreground">{m['available-for']()} macOS, Windows, Linux</p>
					<Button className="mt-6 w-full" onClick={() => navigator.clipboard.writeText(location.href).then(() => setDialog(null))}>
						{m['copy-download-link']()}
					</Button>
				</DialogContent>
			</Dialog>

			<Dialog {...open('macos')}>
				<DialogContent className="w-[92vw] max-w-xl p-7 sm:max-w-xl md:p-9">
					<DialogTitle className="pe-8 text-2xl font-semibold tracking-[-0.03em]">{m['download-for-mac']()}</DialogTitle>
					<p className="mt-2 text-muted-foreground">{m['which-mac']()}</p>
					<div className="mt-6 grid gap-3 sm:grid-cols-2">
						{[
							{ asset: macSiliconAsset, label: m['apple-silicon'](), hint: m['apple-silicon-hint'](), icon: <Mac className="size-5" /> },
							{ asset: macIntelAsset, label: m.intel(), hint: m['intel-hint'](), icon: <Chip /> },
						].map((build) => (
							<a
								key={build.label}
								href={build.asset?.url}
								onClick={() => setDialog('started')}
								className="flex flex-col gap-1.5 rounded-2xl border border-border bg-muted p-5 transition-colors hover:bg-border dark:bg-background dark:hover:bg-border">
								<span className="flex items-center gap-2 font-semibold">
									{build.icon}
									{build.label}
								</span>
								<span className="text-sm text-muted-foreground">{build.hint}</span>
							</a>
						))}
					</div>
				</DialogContent>
			</Dialog>

			<Dialog {...open('linux')}>
				<DialogContent className="w-[92vw] max-w-3xl p-7 sm:max-w-3xl md:p-9">
					<DialogTitle className="pe-8 text-2xl font-semibold tracking-[-0.03em]">{m['install-on-linux']()}</DialogTitle>
					<div className="min-w-0 space-y-5" dir="ltr">
						{linuxInstallOptions.map((option) => {
							const command = option.command.replace('{tag}', release.version)
							return (
								<div key={option.title} className="min-w-0">
									<p className="mb-2 text-sm font-medium">{option.title}</p>
									<div className="flex min-w-0 items-center rounded-xl border border-border bg-muted dark:bg-background">
										<code className="min-w-0 flex-1 overflow-x-auto whitespace-nowrap py-3.5 ps-4 font-mono text-[13px]">{command}</code>
										<CopyButton text={command} className="mx-2 size-9" />
									</div>
								</div>
							)
						})}
					</div>
					<SupportNote onOpenKofi={onOpenKofi} />
				</DialogContent>
			</Dialog>

			<PostDownload {...open('started')} onOpenKofi={onOpenKofi} />
		</div>
	)
}
