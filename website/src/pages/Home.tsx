import { useEffect } from 'react'
import { useLocation, useOutletContext } from 'react-router-dom'
import Cta from '~/components/Cta'
import { ExportPicture, LinksPicture, RecordPicture } from '~/components/FeatureIcons'
import LanguageFinder from '~/components/LanguageFinder'
import Microphone from '~/components/Microphone'
import Supporters from '~/components/Supporters'
import { m } from '~/paraglide/messages.js'

// Only what most people come for; the docs have the rest.
const features = [
	{ picture: RecordPicture, title: m.featureRecord },
	{ picture: LinksPicture, title: m.featureLinks },
	{ picture: ExportPicture, title: m.featureExport },
]

export default function Home() {
	const { onOpenKofi } = useOutletContext<{ onOpenKofi: () => void }>()
	const { hash } = useLocation()

	// The old /features page lives here now, and its links arrive as /#features.
	useEffect(() => {
		if (hash === '#features') document.getElementById('features')?.scrollIntoView()
	}, [hash])

	return (
		<>
			<section className="hero flex flex-col justify-center text-center">
				<Microphone />
				<div className="site-container flex flex-col items-center">
					<h1 className="text-[clamp(2.75rem,7vw,5.5rem)] font-semibold leading-[1.04] tracking-[-0.045em]">{m.homeTitle()}</h1>
					<p className="mb-9 mt-6 max-w-[46ch] text-balance text-lg leading-relaxed sm:text-xl sm:leading-relaxed text-muted-foreground">{m.homeLead()}</p>
					<Cta onOpenKofi={onOpenKofi} />
				</div>
			</section>

			<section id="features" className="site-container section">
				<div className="text-center">
					<h2 className="section-title">{m.privateTitle()}</h2>
					<p className="mx-auto mt-4 max-w-[56ch] text-balance text-lg text-muted-foreground">{m.privateText()}</p>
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
