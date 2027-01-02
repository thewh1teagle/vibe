import { lazy, Suspense, useCallback, useEffect, useState } from 'react'
import { getLocale, getTextDirection, setLocale, type Locale } from '../paraglide/runtime.js'
import { supportedWebsiteLocales } from '~/lib/i18n'
import { Outlet } from 'react-router-dom'
import useScrollToTop from '~/lib/useScrollToTop'
import useUrlActions from '~/lib/useUrlActions'
import Footer from './Footer'
import KofiDialog from './KofiDialog'
import Nav from './Nav'
import PrivacyPolicy from './PrivacyPolicy'

// Left out of the real site: the build drops the import along with the branch.
const DevTools = import.meta.env.DEV ? lazy(() => import('./DevTools')) : null

export default function Layout() {
	const [kofiOpen, setKofiOpen] = useState(false)
	const [privacyOpen, setPrivacyOpen] = useState(false)
	const [locale, setCurrentLocale] = useState<Locale>(getLocale())
	const direction = getTextDirection(locale)
	const availableLocales = supportedWebsiteLocales as readonly Locale[]
	const onOpenKofi = useCallback(() => setKofiOpen(true), [])
	const onOpenPrivacyPolicy = useCallback(() => setPrivacyOpen(true), [])
	const onLocaleChange = useCallback((nextLocale: Locale) => {
		setLocale(nextLocale, { reload: false })
		setCurrentLocale(nextLocale)
	}, [])

	useEffect(() => {
		document.documentElement.setAttribute('dir', direction)
		document.body.setAttribute('dir', direction)
		document.documentElement.lang = locale
	}, [direction, locale])

	useScrollToTop()

	useUrlActions({
		'support-vibe': onOpenKofi,
		'open-privacy-policy': onOpenPrivacyPolicy,
	})

	return (
		<div dir={direction} className="flex min-h-dvh flex-col bg-background text-foreground">
			<Nav />
			<main className="flex-1 overflow-x-clip">
				<Suspense fallback={<div className="min-h-screen" />}>
					{/* A new page for a new language: the texts are read while drawing, and React would keep the old ones. */}
					<Outlet key={locale} context={{ onOpenKofi }} />
				</Suspense>
			</main>
			<Footer
				locale={locale}
				locales={availableLocales}
				onLocaleChange={onLocaleChange}
				onOpenKofi={onOpenKofi}
				onOpenPrivacyPolicy={onOpenPrivacyPolicy}
			/>
			<KofiDialog open={kofiOpen} onOpenChange={setKofiOpen} />
			{DevTools && (
				<Suspense>
					<DevTools locale={locale} onLocaleChange={onLocaleChange} />
				</Suspense>
			)}
			<PrivacyPolicy open={privacyOpen} onOpenChange={setPrivacyOpen} />
		</div>
	)
}
