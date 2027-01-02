import { useEffect } from 'react'
import { useLocation, useOutletContext } from 'react-router-dom'
import { Languages, Layers, ShieldCheck } from 'lucide-react'
import AppMock from '~/components/AppMock'
import Cta from '~/components/Cta'
import Supporters from '~/components/Supporters'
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
			<section className="site-container flex flex-col items-center pt-10 text-center sm:pt-14">
				<h1 className="text-[clamp(2.5rem,5.6vw,4.25rem)] font-semibold leading-[1.06] tracking-[-0.04em]">{m.title()}</h1>
				<p className="mb-7 mt-4 max-w-[50ch] text-balance text-lg text-muted-foreground">{m.description()}</p>
				<Cta onOpenKofi={onOpenKofi} />
			</section>

			<section className="site-container mt-10 sm:mt-12">
				<div className="aurora mx-auto max-w-[960px] rounded-[1.75rem] p-2.5 sm:p-5 lg:p-7">
					<AppMock />
				</div>
			</section>

			<section id="features" className="site-container mt-20 lg:mt-28">
				<ul className="grid gap-10 sm:grid-cols-3 sm:gap-8 lg:gap-14">
					{highlights.map(({ icon: Icon, title, description }) => (
						<li key={title()}>
							<Icon className="size-6" strokeWidth={1.6} aria-hidden />
							<h2 className="mt-4 text-lg font-semibold tracking-[-0.015em]">{title()}</h2>
							<p className="mt-1.5 text-muted-foreground">{description()}</p>
						</li>
					))}
				</ul>
			</section>

			<Supporters onOpenKofi={onOpenKofi} />
		</>
	)
}
