import { useEffect, useRef, useState } from 'react'
import { m } from '../paraglide/messages.js'
import { Button } from '~/components/ui/button'
import { Dialog, DialogContent, DialogTitle } from '~/components/ui/dialog'
import Chip from '~/icons/Chip'
import Linux from '~/icons/Linux'
import Mac from '~/icons/Mac'
import Windows from '~/icons/Windows'
import { onDownloadRequest } from '~/lib/download-intent'
import linuxInstallOptions from '~/lib/linux_install_options.json'
import { isVersionOverride, release } from '~/lib/release'
import CopyButton from './CopyButton'
import PostDownload from './PostDownload'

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
	const [own] = useState(ownPlatform)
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
	const others = (Object.keys(platforms) as Platform[]).filter((platform) => platform !== own)

	return (
		<div id="download" className="flex shrink-0 scroll-mt-24 flex-col items-center">
			<Button size="xl" variant="brand" onClick={() => download(own)}>
				{!phone && <Icon className="size-5" />}
				{phone ? m.download() : `${m['download-for']()}${platforms[own].name}`}
			</Button>
			<p className="mt-4 flex flex-wrap items-center justify-center gap-x-4 gap-y-1 text-sm text-muted-foreground">
				{others.map((platform) => (
					<button key={platform} type="button" onClick={() => download(platform)} className="text-link cursor-pointer hover:text-foreground">
						{platforms[platform].name}
					</button>
				))}
				<span dir="ltr" className="tabular-nums">
					{release.version}
					{isVersionOverride && ' beta'}
				</span>
			</p>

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
								className="flex flex-col gap-1.5 rounded-2xl bg-muted p-5 transition-colors hover:bg-border">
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
				<DialogContent className="w-[92vw] max-w-2xl p-7 sm:max-w-2xl md:p-9">
					<DialogTitle className="pe-8 text-2xl font-semibold tracking-[-0.03em]">{m['install-on-linux']()}</DialogTitle>
					{linuxInstallOptions.map((option) => {
						const command = option.command.replace('{tag}', release.version)
						return (
							<div key={option.title} className="mt-6" dir="ltr">
								<p className="mb-2 text-sm text-muted-foreground">{option.title}</p>
								<div className="flex items-center gap-1 rounded-xl bg-muted pe-1">
									<code className="block min-w-0 flex-1 overflow-x-auto whitespace-nowrap p-3.5 font-mono text-[13px]">{command}</code>
									<CopyButton text={command} />
								</div>
							</div>
						)
					})}
				</DialogContent>
			</Dialog>

			<PostDownload {...open('started')} onOpenKofi={onOpenKofi} />
		</div>
	)
}
