import { useEffect, useState } from 'react'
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

export default function Nav() {
	const navigate = useNavigate()
	const location = useLocation()
	// Clear at the top, so the hero runs behind it; on its own ground once the page moves under it.
	const [moved, setMoved] = useState(false)

	useEffect(() => {
		const check = () => setMoved(scrollY > 16)
		check()
		addEventListener('scroll', check, { passive: true })
		return () => removeEventListener('scroll', check)
	}, [])

	function download() {
		if (location.pathname !== '/') navigate('/')
		requestDownloadWhenReady()
	}

	return (
		<header className={`sticky top-0 z-40 transition-colors duration-300 ${moved ? 'bg-background/85 backdrop-blur-xl' : ''}`}>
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
								`transition-colors hover:text-foreground ${isActive ? 'text-foreground' : 'text-muted-foreground'} ${link.to !== '/models' ? 'max-sm:hidden' : ''}`
							}>
							{link.label()}
						</NavLink>
					))}
				</nav>
				<Button size="sm" variant="outline" className="ms-auto shrink-0 border-foreground/15 bg-background/60 hover:bg-background" onClick={download}>
					{m.download()}
				</Button>
			</div>
		</header>
	)
}
