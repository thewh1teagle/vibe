import { useSyncExternalStore } from 'react'

/** While the hero is being chosen: the development panel switches between the candidates. */
export const heroes = ['app', 'text'] as const
export type Hero = (typeof heroes)[number]

const KEY = 'dev-hero'
const CHANGED = 'dev-hero-changed'

const read = (): Hero => (import.meta.env.DEV && localStorage.getItem(KEY) === 'text' ? 'text' : 'app')

export function setHero(hero: Hero) {
	localStorage.setItem(KEY, hero)
	dispatchEvent(new Event(CHANGED))
}

export const useHero = () =>
	useSyncExternalStore((notify) => {
		addEventListener(CHANGED, notify)
		return () => removeEventListener(CHANGED, notify)
	}, read)
