import SupportButton from '~/components/SupportButton'
import { Link, NavLink, useLocation, useNavigate } from 'react-router-dom'
import { Button } from '~/components/ui/button'
import Logo from '~/icons/Logo'
import { requestDownloadWhenReady } from '~/lib/download-intent'
import { m } from '../paraglide/messages.js'

const links = [
	{ to: '/models', label: m.models },
	{ to: '/docs', label: m.documentation },
	{ to: '/changelog', label: m.changelog },
]

export default function Nav({ onOpenKofi }: { onOpenKofi: () => void }) {
	const navigate = useNavigate()
	const location = useLocation()

	function download() {
		if (location.pathname !== '/') navigate('/')
		requestDownloadWhenReady()
	}

	return (
		<header className="sticky top-0 z-40 bg-background/85 backdrop-blur-xl">
			<div className="site-container flex h-16 items-center gap-5 sm:gap-8">
				<Link to="/" className="flex items-center gap-2.5">
					<Logo className="size-7" />
					<span className="text-lg font-semibold tracking-[-0.03em]">Vibe</span>
				</Link>
				<nav className="flex items-center gap-4 text-sm sm:gap-6">
					{links.map((link) => (
						<NavLink
							key={link.to}
							to={link.to}
							className={({ isActive }) =>
								`transition-colors hover:text-foreground ${isActive ? 'text-foreground' : 'text-muted-foreground'} ${link.to === '/docs' ? 'max-sm:hidden' : ''}`
							}>
							{link.label()}
						</NavLink>
					))}
				</nav>
				<div className="ms-auto flex items-center gap-2">
					<div className="max-md:hidden">
						<SupportButton small onClick={onOpenKofi} />
					</div>
					<Button size="sm" onClick={download}>
						{m.download()}
					</Button>
				</div>
			</div>
		</header>
	)
}
