import { useSyncExternalStore } from 'react'
import type { Scene } from '~/components/hero-scenes'

/** While the hero's background is being chosen: the development panel switches between the candidates. */
const KEY = 'dev-hero'
const CHANGED = 'dev-hero-changed'
export const heroes: Scene[] = ['silk', 'field', 'dawn']

const read = (): Scene => (import.meta.env.DEV && heroes.find((hero) => hero === localStorage.getItem(KEY))) || heroes[0]

export function setHero(hero: string) {
	localStorage.setItem(KEY, hero)
	dispatchEvent(new Event(CHANGED))
}

export const useHero = () =>
	useSyncExternalStore((notify) => {
		addEventListener(CHANGED, notify)
		return () => removeEventListener(CHANGED, notify)
	}, read)
