import { useEffect } from 'react'
import { useLocation, useOutletContext } from 'react-router-dom'
import AppShot from '~/components/AppShot'
import Cta from '~/components/Cta'
import { ExportPicture, LinksPicture, RecordPicture } from '~/components/FeatureIcons'
import LanguageFinder from '~/components/LanguageFinder'
import Supporters from '~/components/Supporters'
import { useHero } from '~/lib/dev-hero'
import latestRelease from '~/lib/latest_release.json'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'

// Only what most people come for; the docs have the rest.
const features = [
	{ picture: RecordPicture, title: m.featureRecord },
	{ picture: LinksPicture, title: m.featureLinks },
	{ picture: ExportPicture, title: m.featureExport },
]

export default function Home() {
	const { onOpenKofi } = useOutletContext<{ onOpenKofi: () => void }>()
	const { hash } = useLocation()
	const hero = useHero()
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
			<section className="pt-12 text-center sm:pt-16">
				<div className="site-container flex flex-col items-center">
					<h1 className="text-[clamp(2.5rem,6.2vw,4.75rem)] font-semibold leading-[1.04] tracking-[-0.045em]">{m.homeTitle()}</h1>
					<p className="mb-9 mt-6 max-w-[46ch] text-lg leading-relaxed text-muted-foreground sm:text-xl sm:leading-relaxed">{m.homeLead()}</p>
					<Cta onOpenKofi={onOpenKofi} />
				</div>
				<ul className="site-container mt-6 flex flex-wrap justify-center gap-x-8 gap-y-2 text-muted-foreground">
					{proof.map((item) => (
						<li key={item.label}>
							<bdi className="font-semibold text-foreground">{item.value}</bdi> {item.label}
						</li>
					))}
				</ul>
				{hero === 'app' && <AppShot />}
			</section>

			<section id="features" className="site-container mt-16 lg:mt-20">
				<div className="text-center">
					<h2 className="section-title">{m.privateTitle()}</h2>
					<p className="mx-auto mt-4 max-w-[56ch] text-lg text-muted-foreground">{m.privateText()}</p>
				</div>
				<ul className="mx-auto mt-14 grid max-w-[1000px] gap-12 text-center md:grid-cols-3 md:gap-8">
					{features.map(({ picture: Picture, title }) => (
						<li key={title()}>
							<Picture />
							<p className="mt-5 text-xl font-semibold tracking-[-0.015em]">{title()}</p>
						</li>
					))}
				</ul>
			</section>

			<LanguageFinder />
			<Supporters onOpenKofi={onOpenKofi} />
		</>
	)
}
