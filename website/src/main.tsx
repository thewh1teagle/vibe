import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import './globals.css'
import App from './App'

const mediaQuery = window.matchMedia('(prefers-color-scheme: dark)')
function syncThemeWithSystem(isDark: boolean) {
	document.documentElement.classList.toggle('dark', isDark)
}

syncThemeWithSystem(mediaQuery.matches)
mediaQuery.addEventListener('change', (event) => syncThemeWithSystem(event.matches))

// After a new version is published, a page left open asks for files that are gone. Loading it again brings
// the new ones; once is enough, so a file that is blocked cannot make it go round in circles.
addEventListener('vite:preloadError', () => {
	const last = Number(sessionStorage.getItem('reloaded') ?? 0)
	if (Date.now() - last < 10_000) return
	sessionStorage.setItem('reloaded', String(Date.now()))
	location.reload()
})

createRoot(document.getElementById('root')!).render(
	<StrictMode>
		<App />
	</StrictMode>,
)
