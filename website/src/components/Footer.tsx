import { ChevronDown } from 'lucide-react'
import { Link } from 'react-router-dom'
import type { Locale } from '../paraglide/runtime.js'
import { m } from '../paraglide/messages.js'

interface FooterProps {
	locale: Locale
	locales: readonly Locale[]
	onLocaleChange: (locale: Locale) => void
	onOpenKofi: () => void
	onOpenPrivacyPolicy: () => void
}

const link = 'cursor-pointer text-start text-muted-foreground transition-colors hover:text-foreground'

/** The language in its own words, with the region only where two of ours share a language. */
function ownName(locale: string) {
	const code = locale.startsWith('zh') ? locale : locale.split('-')[0]
	const name = new Intl.DisplayNames([locale], { type: 'language' }).of(code) ?? locale
	return name.charAt(0).toLocaleUpperCase(locale) + name.slice(1)
}

export default function Footer({ locale, locales, onLocaleChange, onOpenKofi, onOpenPrivacyPolicy }: FooterProps) {
	return (
		<footer className="mt-[55px] lg:mt-[89px]">
			<div className="site-container">
				<div className="flex flex-col gap-8 border-t border-border py-[34px] text-sm md:flex-row md:items-center md:justify-between">
					<nav className="flex flex-wrap gap-x-6 gap-y-3">
						<Link className={link} to="/models">
							{m.models()}
						</Link>
						<Link className={link} to="/docs">
							{m.documentation()}
						</Link>
						<Link className={link} to="/changelog">
							{m.changelog()}
						</Link>
						<a className={link} href="https://github.com/thewh1teagle/vibe">
							{m.navSource()}
						</a>
						<a className={link} href="https://discord.gg/EcxWSstQN8">
							{m.footerDiscord()}
						</a>
						<button type="button" className={link} onClick={onOpenKofi}>
							{m['support-vibe']()}
						</button>
						<button type="button" className={link} onClick={onOpenPrivacyPolicy}>
							{m['privacy-policy']()}
						</button>
					</nav>
					<div className="relative w-fit">
						<select
							aria-label={m.footerLanguage()}
							value={locale}
							onChange={(event) => onLocaleChange(event.target.value as Locale)}
							className="h-10 cursor-pointer appearance-none rounded-full border border-border bg-background pe-10 ps-4 text-foreground">
							{locales.map((code) => (
								<option key={code} value={code}>
									{ownName(code)}
								</option>
							))}
						</select>
						<ChevronDown className="pointer-events-none absolute end-3.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" aria-hidden />
					</div>
				</div>
			</div>
		</footer>
	)
}
