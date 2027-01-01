import { useEffect } from 'react'
import { useLocation, useOutletContext } from 'react-router-dom'
import { DictationPiece, RecorderPiece, TranscriptPiece } from '~/components/AppPieces'
import Cta from '~/components/Cta'
import Demo from '~/components/Demo'
import LanguageFinder from '~/components/LanguageFinder'
import Supporters from '~/components/Supporters'
import { Button } from '~/components/ui/button'
import { requestDownload } from '~/lib/download-intent'
import latestRelease from '~/lib/latest_release.json'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'

const chapters = [
	{ title: m.recordTitle, text: m.recordText, piece: <RecorderPiece /> },
	{ title: m.editTitle, text: m.editText, piece: <TranscriptPiece /> },
	{ title: m.dictateTitle, text: m.dictateText, piece: <DictationPiece /> },
]

const more = [
	{ title: m.moreQueueTitle, text: m.moreQueueText },
	{ title: m.moreLinksTitle, text: m.moreLinksText },
	{ title: m.moreSummaryTitle, text: m.moreSummaryText },
	{ title: m.moreDictionaryTitle, text: m.moreDictionaryText },
	{ title: m.morePhoneTitle, text: m.morePhoneText },
	{ title: m.moreApiTitle, text: m.moreApiText },
]

export default function Home() {
	const { onOpenKofi } = useOutletContext<{ onOpenKofi: () => void }>()
	const { hash } = useLocation()
	const compact = new Intl.NumberFormat(getLocale(), { notation: 'compact', maximumFractionDigits: 1 })

	// The old /features page lives here now, and its links arrive as /#features.
	useEffect(() => {
		if (hash === '#features') document.getElementById('features')?.scrollIntoView()
	}, [hash])

	const proof = [
		{ value: compact.format(latestRelease.stats.downloads), label: m.proofDownloads() },
		{ value: compact.format(latestRelease.stats.stars), label: m.proofStars() },
		{ value: '100', label: m.proofLanguages() },
		{ value: '$0', label: m.proofPrice() },
	]

	return (
		<>
			<section className="site-container pt-16 sm:pt-24 lg:pt-28">
				<h1 className="max-w-[12ch] text-[clamp(3rem,9vw,7.25rem)] font-semibold leading-[0.96] tracking-[-0.05em]">{m.homeTitle()}</h1>
				<div className="mt-9 flex flex-col gap-9 lg:mt-12 lg:flex-row lg:items-end lg:justify-between">
					<p className="max-w-[40ch] text-lg leading-relaxed text-muted-foreground sm:text-xl sm:leading-relaxed">{m.homeLead()}</p>
					<Cta onOpenKofi={onOpenKofi} />
				</div>
				<div className="mt-14 lg:mt-20">
					<Demo />
				</div>
				<dl className="mt-12 grid grid-cols-2 gap-x-6 gap-y-9 lg:grid-cols-4">
					{proof.map((item) => (
						<div key={item.label} className="flex flex-col-reverse justify-end">
							<dt className="text-muted-foreground">{item.label}</dt>
							<dd className="text-[2rem] font-semibold leading-tight tracking-[-0.03em] sm:text-[2.5rem]">
								<bdi>{item.value}</bdi>
							</dd>
						</div>
					))}
				</dl>
			</section>

			<section className="site-container mt-32 lg:mt-48">
				<h2 className="max-w-[16ch] text-[clamp(2.5rem,6.4vw,5rem)] font-semibold leading-none tracking-[-0.045em]">{m.privateTitle()}</h2>
				<p className="mt-8 max-w-[54ch] text-lg leading-relaxed text-muted-foreground sm:text-xl sm:leading-relaxed">{m.privateText()}</p>
			</section>

			<section id="features" className="site-container mt-24 space-y-24 lg:mt-36 lg:space-y-36">
				{chapters.map((chapter, index) => (
					<div key={index} className="grid grid-cols-1 items-center gap-10 lg:grid-cols-[1fr_1.35fr] lg:gap-20">
						<div className="min-w-0">
							<h2 className="section-title">{chapter.title()}</h2>
							<p className="mt-5 max-w-[38ch] text-lg leading-relaxed text-muted-foreground">{chapter.text()}</p>
						</div>
						<div className="min-w-0 rounded-[2rem] bg-muted px-4 py-10 sm:px-12 sm:py-16">{chapter.piece}</div>
					</div>
				))}
			</section>

			<section className="site-container mt-24 lg:mt-36">
				<h2 className="text-2xl font-semibold tracking-[-0.02em]">{m.moreTitle()}</h2>
				<dl className="mt-8 grid gap-x-12 sm:grid-cols-2 lg:grid-cols-3">
					{more.map((item) => (
						<div key={item.title()} className="border-t border-border py-6">
							<dt className="font-medium">{item.title()}</dt>
							<dd className="mt-1 max-w-[36ch] text-muted-foreground">{item.text()}</dd>
						</div>
					))}
				</dl>
			</section>

			<LanguageFinder />
			<Supporters onOpenKofi={onOpenKofi} />

			<section className="site-container mt-32 lg:mt-48">
				<h2 className="max-w-[14ch] text-[clamp(2.5rem,6.4vw,5rem)] font-semibold leading-none tracking-[-0.045em]">{m.closingTitle()}</h2>
				<Button size="lg" variant="brand" className="mt-10" onClick={requestDownload}>
					{m.download()}
				</Button>
			</section>
		</>
	)
}
