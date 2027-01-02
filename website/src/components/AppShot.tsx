import dark from '~/assets/app-dark.webp'
import light from '~/assets/app-light.webp'

/** The app, large, fading out above the next section. */
export default function AppShot() {
	return (
		<div aria-hidden className="app-shot site-container">
			<div className="overflow-hidden rounded-t-[1.25rem] border border-b-0 border-border">
				<img src={light} alt="" width={1358} height={699} className="w-full dark:hidden" />
				<img src={dark} alt="" width={1358} height={699} className="hidden w-full dark:block" />
			</div>
		</div>
	)
}
