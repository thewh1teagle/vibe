import { useEffect } from 'react'
import { useLocation, useOutletContext } from 'react-router-dom'
import { DictationPiece, RecorderPiece, TranscriptPiece } from '~/components/AppPieces'
import AppWindow from '~/components/AppWindow'
import Cta from '~/components/Cta'
import LanguageFinder from '~/components/LanguageFinder'
import Supporters from '~/components/Supporters'
import latestRelease from '~/lib/latest_release.json'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'

const features = [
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
	]

	return (
		<>
			<section className="pt-14 text-center sm:pt-20">
				<div className="site-container flex flex-col items-center">
					<h1 className="text-[clamp(2.5rem,6.2vw,4.75rem)] font-semibold leading-[1.04] tracking-[-0.045em]">{m.homeTitle()}</h1>
					<p className="mb-9 mt-6 max-w-[46ch] text-lg leading-relaxed text-muted-foreground sm:text-xl sm:leading-relaxed">{m.homeLead()}</p>
					<Cta onOpenKofi={onOpenKofi} />
				</div>
				<div className="site-container mt-12 lg:mt-16">
					<AppWindow />
				</div>
				<ul className="site-container mt-10 flex flex-wrap justify-center gap-x-8 gap-y-2 text-muted-foreground">
					{proof.map((item) => (
						<li key={item.label}>
							<bdi className="font-semibold text-foreground">{item.value}</bdi> {item.label}
						</li>
					))}
				</ul>
			</section>

			<section id="features" className="site-container mt-24 lg:mt-28">
				<div className="text-center">
					<h2 className="section-title">{m.privateTitle()}</h2>
					<p className="mx-auto mt-4 max-w-[56ch] text-lg text-muted-foreground">{m.privateText()}</p>
				</div>
				<div className="mt-10 grid grid-cols-1 gap-4 lg:grid-cols-3">
					{features.map((feature, index) => (
						<article key={index} className="flex min-w-0 flex-col rounded-[2rem] bg-muted p-6">
							<div className="flex items-center lg:h-[17.5rem]">{feature.piece}</div>
							<h3 className="mt-7 text-xl font-semibold tracking-[-0.02em]">{feature.title()}</h3>
							<p className="mt-1.5 text-muted-foreground">{feature.text()}</p>
						</article>
					))}
				</div>
				<dl className="mt-8 grid grid-cols-2 gap-x-6 gap-y-5 px-2 sm:gap-x-10 lg:grid-cols-3">
					{more.map((item) => (
						<div key={item.title()}>
							<dt className="font-medium">{item.title()}</dt>
							<dd className="text-[15px] leading-6 text-muted-foreground">{item.text()}</dd>
						</div>
					))}
				</dl>
			</section>

			<LanguageFinder />
			<Supporters onOpenKofi={onOpenKofi} />
		</>
	)
}
