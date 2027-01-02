import microphone from '~/assets/microphone.webp'

/** The logo's microphone as an object, resting above the title. */
export default function Microphone() {
	return (
		<div aria-hidden className="microphone mx-auto">
			<img src={microphone} alt="" width={506} height={760} fetchPriority="high" className="h-full w-auto" />
		</div>
	)
}
