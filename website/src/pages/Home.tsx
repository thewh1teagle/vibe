import { useEffect } from 'react'
import { useLocation, useOutletContext } from 'react-router-dom'
import Cta from '~/components/Cta'
import LanguageFinder from '~/components/LanguageFinder'
import Spoken from '~/components/Spoken'
import Supporters from '~/components/Supporters'
import latestRelease from '~/lib/latest_release.json'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'

const features = [
	{ title: m.recordTitle, text: m.recordText },
	{ title: m.editTitle, text: m.editText },
	{ title: m.dictateTitle, text: m.dictateText },
	{ title: m.moreQueueTitle, text: m.moreQueueText },
	{ title: m.moreSummaryTitle, text: m.moreSummaryText },
	{ title: m.morePhoneTitle, text: m.morePhoneText },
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
					<Spoken />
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
				<dl className="mx-auto mt-14 grid max-w-[980px] gap-x-14 gap-y-10 sm:grid-cols-2 lg:grid-cols-3">
					{features.map((feature) => (
						<div key={feature.title()}>
							<dt className="text-lg font-semibold tracking-[-0.01em]">{feature.title()}</dt>
							<dd className="mt-1.5 text-muted-foreground">{feature.text()}</dd>
						</div>
					))}
				</dl>
			</section>

			<LanguageFinder />
			<Supporters onOpenKofi={onOpenKofi} />
		</>
	)
}
