import { useEffect } from 'react'
import { useLocation, useOutletContext } from 'react-router-dom'
import Cta from '~/components/Cta'
import {
	DictatePicture,
	ExportPicture,
	FilesPicture,
	PhonePicture,
	RecordPicture,
	SpeakersPicture,
	SummaryPicture,
	YouTubePicture,
} from '~/components/FeatureIcons'
import LanguageFinder from '~/components/LanguageFinder'
import SoundToText from '~/components/SoundToText'
import Supporters from '~/components/Supporters'
import latestRelease from '~/lib/latest_release.json'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'

const features = [
	{ picture: RecordPicture, title: m.featureRecord },
	{ picture: SpeakersPicture, title: m.featureSpeakers },
	{ picture: ExportPicture, title: m.featureExport },
	{ picture: DictatePicture, title: m.featureDictate },
	{ picture: FilesPicture, title: m.featureFiles },
	{ picture: YouTubePicture, title: m.featureLinks },
	{ picture: SummaryPicture, title: m.featureSummary },
	{ picture: PhonePicture, title: m.featurePhone },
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
					<SoundToText />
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
				<ul className="mx-auto mt-12 grid max-w-[1040px] grid-cols-2 gap-x-6 gap-y-10 text-center lg:grid-cols-4">
					{features.map(({ picture: Picture, title }) => (
						<li key={title()}>
							<Picture />
							<p className="mx-auto mt-4 max-w-[20ch] text-balance font-medium leading-snug">{title()}</p>
						</li>
					))}
				</ul>
			</section>

			<LanguageFinder />
			<Supporters onOpenKofi={onOpenKofi} />
		</>
	)
}
