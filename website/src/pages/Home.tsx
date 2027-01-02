import { useEffect } from 'react'
import { useLocation, useOutletContext } from 'react-router-dom'
import { Languages, Layers, ShieldCheck } from 'lucide-react'
import Cta from '~/components/Cta'
import Supporters from '~/components/Supporters'
import Transcript from '~/components/Transcript'
import { m } from '~/paraglide/messages.js'

const highlights = [
	{ icon: ShieldCheck, title: m['highlight-private-title'], description: m['highlight-private-description'] },
	{ icon: Languages, title: m['highlight-languages-title'], description: m['highlight-languages-description'] },
	{ icon: Layers, title: m['highlight-batch-title'], description: m['highlight-batch-description'] },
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
			<section className="hero site-container relative z-10 flex flex-col items-center text-center">
				<h1 className="text-[clamp(2.9375rem,5.6vw,4.75rem)] font-semibold leading-[1.04] shorter:text-[clamp(2.75rem,5.6vw,4rem)] tracking-[-0.04em]">{m.title()}</h1>
				<p className="mb-[34px] mt-[21px] max-w-[50ch] shorter:mb-[21px] shorter:mt-[13px] text-balance text-lg text-muted-foreground">{m.description()}</p>
				<Cta onOpenKofi={onOpenKofi} />
			</section>

			<Transcript />

			<section id="features" className="site-container mt-[55px] lg:mt-[89px]">
				<ul className="grid gap-[34px] sm:grid-cols-3 lg:gap-[55px]">
					{highlights.map(({ icon: Icon, title, description }) => (
						<li key={title()}>
							<span className="flex size-11 items-center justify-center rounded-full bg-muted">
								<Icon className="size-5" strokeWidth={1.75} aria-hidden />
							</span>
							<h2 className="mt-[13px] text-lg font-semibold tracking-[-0.015em]">{title()}</h2>
							<p className="mt-[8px] text-muted-foreground">{description()}</p>
						</li>
					))}
				</ul>
			</section>

			<Supporters onOpenKofi={onOpenKofi} />
		</>
	)
}
