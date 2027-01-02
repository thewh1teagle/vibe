import { useEffect, useRef, useState } from 'react'
import { Eye, GripVertical, Monitor, Moon, Sun } from 'lucide-react'
import { useLocation, useNavigate } from 'react-router-dom'
import DevPreview from '~/components/DevPreview'
import { locales, type Locale } from '~/paraglide/runtime.js'

const THEME = 'dev-theme'
const PLACE = 'dev-tools-place'

const themes = [
	{ id: 'system', label: 'System', icon: Monitor },
	{ id: 'light', label: 'Light', icon: Sun },
	{ id: 'dark', label: 'Dark', icon: Moon },
] as const

const pages = ['/', '/models', '/docs', '/changelog']

const clamp = (value: number, most: number) => Math.min(Math.max(value, 8), Math.max(most - 8, 8))

/** Only in development: switch language, theme and page while looking at the site. Drag it by its handle. */
export default function DevTools({ locale, onLocaleChange }: { locale: Locale; onLocaleChange: (locale: Locale) => void }) {
	const panel = useRef<HTMLDivElement>(null)
	const grip = useRef<{ x: number; y: number } | null>(null)
	const { pathname } = useLocation()
	const navigate = useNavigate()
	const [preview, setPreview] = useState(false)
	const [theme, setTheme] = useState(() => localStorage.getItem(THEME) ?? 'system')
	// Distance from the bottom right corner, so it stays in reach when the window changes size.
	const [place, setPlace] = useState<{ right: number; bottom: number }>(() => JSON.parse(localStorage.getItem(PLACE) ?? '{"right":16,"bottom":16}'))

	useEffect(() => {
		localStorage.setItem(THEME, theme)
		const system = matchMedia('(prefers-color-scheme: dark)')
		const apply = () => document.documentElement.classList.toggle('dark', theme === 'system' ? system.matches : theme === 'dark')
		apply()
		system.addEventListener('change', apply)
		return () => system.removeEventListener('change', apply)
	}, [theme])

	useEffect(() => localStorage.setItem(PLACE, JSON.stringify(place)), [place])

	useEffect(() => {
		const keep = () => {
			const box = panel.current?.getBoundingClientRect()
			if (box) setPlace((old) => ({ right: clamp(old.right, innerWidth - box.width), bottom: clamp(old.bottom, innerHeight - box.height) }))
		}
		keep()
		addEventListener('resize', keep)
		return () => removeEventListener('resize', keep)
	}, [])

	// The phone in the preview shows this same site, which needs no tools of its own.
	if (window !== window.top) return null

	return (
		<div
			ref={panel}
			dir="ltr"
			lang="en"
			style={place}
			className="fixed z-[100] flex items-center gap-1.5 rounded-xl border border-white/15 bg-[#16181f] p-1.5 text-xs text-white shadow-xl">
			<span
				title="Drag"
				className="cursor-grab touch-none py-1 text-white/50 active:cursor-grabbing"
				onPointerDown={(event) => {
					event.currentTarget.setPointerCapture(event.pointerId)
					grip.current = { x: event.clientX + place.right, y: event.clientY + place.bottom }
				}}
				onPointerMove={(event) => {
					const box = panel.current?.getBoundingClientRect()
					if (!grip.current || !box) return
					setPlace({
						right: clamp(grip.current.x - event.clientX, innerWidth - box.width),
						bottom: clamp(grip.current.y - event.clientY, innerHeight - box.height),
					})
				}}
				onPointerUp={() => (grip.current = null)}
				onPointerCancel={() => (grip.current = null)}>
				<GripVertical className="size-4" />
			</span>
			<select aria-label="Language" value={locale} onChange={(event) => onLocaleChange(event.target.value as Locale)} className="h-7 cursor-pointer rounded-md bg-white/10 px-1.5">
				{locales.map((code) => (
					<option key={code} value={code} className="text-black">
						{code}
					</option>
				))}
			</select>
			<select
				aria-label="Page"
				value={pages.find((page) => page !== '/' && pathname.startsWith(page)) ?? '/'}
				onChange={(event) => navigate(event.target.value)}
				className="h-7 cursor-pointer rounded-md bg-white/10 px-1.5">
				{pages.map((page) => (
					<option key={page} value={page} className="text-black">
						{page}
					</option>
				))}
			</select>
			<div className="flex rounded-md bg-white/10">
				{themes.map(({ id, label, icon: Icon }) => (
					<button
						key={id}
						type="button"
						title={label}
						aria-label={label}
						aria-pressed={theme === id}
						onClick={() => setTheme(id)}
						className={`flex size-7 cursor-pointer items-center justify-center rounded-md ${theme === id ? 'bg-white text-black' : 'text-white/70 hover:text-white'}`}>
						<Icon className="size-3.5" />
					</button>
				))}
			</div>
			<button type="button" onClick={() => setPreview(true)} className="flex h-7 items-center gap-1.5 rounded-md bg-white/10 px-2 hover:bg-white/20">
				<Eye className="size-3.5" />
				Preview
			</button>
			<DevPreview open={preview} onOpenChange={setPreview} />
		</div>
	)
}
