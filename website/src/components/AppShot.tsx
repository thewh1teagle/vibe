import dark from '~/assets/app-dark.webp'
import light from '~/assets/app-light.webp'

/** The app, rising from the edge of the next section. It takes the height the first screen has left, so nobody scrolls to see it. */
export default function AppShot() {
	return (
		<div aria-hidden className="site-container mt-7 flex justify-center">
			<div className="h-[clamp(12rem,100svh-27rem,27rem)] max-h-[calc((100vw-2.5rem)*0.51)] w-full max-w-[clamp(40rem,(100svh-27rem)*2.1,54rem)] overflow-hidden rounded-t-2xl border border-b-0 border-border shadow-[0_-12px_48px_-16px_rgb(20_24_40/0.18)]">
				<img src={light} alt="" width={1358} height={699} className="w-full dark:hidden" />
				<img src={dark} alt="" width={1358} height={699} className="hidden w-full dark:block" />
			</div>
		</div>
	)
}
