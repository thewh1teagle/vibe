import type { ReactNode } from 'react'

/**
 * Marks of apps people know, to say what Vibe works with. One-colour ones are from Simple Icons (CC0);
 * Meet, Teams and Zoom are the desktop app's. They live in one file because ad blockers stop
 * requests for files named after social networks.
 */
const marks: Record<string, { viewBox?: string; body: ReactNode }> = {
	youtube: { body: <path fill="#ff0033" d="M23.498 6.186a3.016 3.016 0 0 0-2.122-2.136C19.505 3.545 12 3.545 12 3.545s-7.505 0-9.377.505A3.017 3.017 0 0 0 .502 6.186C0 8.07 0 12 0 12s0 3.93.502 5.814a3.016 3.016 0 0 0 2.122 2.136c1.871.505 9.376.505 9.376.505s7.505 0 9.377-.505a3.015 3.015 0 0 0 2.122-2.136C24 15.93 24 12 24 12s0-3.93-.502-5.814zM9.545 15.568V8.432L15.818 12l-6.273 3.568z" /> },
	tiktok: { body: <path fill="#000000" d="M12.525.02c1.31-.02 2.61-.01 3.91-.02.08 1.53.63 3.09 1.75 4.17 1.12 1.11 2.7 1.62 4.24 1.79v4.03c-1.44-.05-2.89-.35-4.2-.97-.57-.26-1.1-.59-1.62-.93-.01 2.92.01 5.84-.02 8.75-.08 1.4-.54 2.79-1.35 3.94-1.31 1.92-3.58 3.17-5.91 3.21-1.43.08-2.86-.31-4.08-1.03-2.02-1.19-3.44-3.37-3.65-5.71-.02-.5-.03-1-.01-1.49.18-1.9 1.12-3.72 2.58-4.96 1.66-1.44 3.98-2.13 6.15-1.72.02 1.48-.04 2.96-.04 4.44-.99-.32-2.15-.23-3.02.37-.63.41-1.11 1.04-1.36 1.75-.21.51-.15 1.07-.14 1.61.24 1.64 1.82 3.02 3.5 2.87 1.12-.01 2.19-.66 2.77-1.61.19-.33.4-.67.41-1.06.1-1.79.06-3.57.07-5.36.01-4.03-.01-8.05.02-12.07z" /> },
	instagram: { body: <path fill="#e4405f" d="M7.0301.084c-1.2768.0602-2.1487.264-2.911.5634-.7888.3075-1.4575.72-2.1228 1.3877-.6652.6677-1.075 1.3368-1.3802 2.127-.2954.7638-.4956 1.6365-.552 2.914-.0564 1.2775-.0689 1.6882-.0626 4.947.0062 3.2586.0206 3.6671.0825 4.9473.061 1.2765.264 2.1482.5635 2.9107.308.7889.72 1.4573 1.388 2.1228.6679.6655 1.3365 1.0743 2.1285 1.38.7632.295 1.6361.4961 2.9134.552 1.2773.056 1.6884.069 4.9462.0627 3.2578-.0062 3.668-.0207 4.9478-.0814 1.28-.0607 2.147-.2652 2.9098-.5633.7889-.3086 1.4578-.72 2.1228-1.3881.665-.6682 1.0745-1.3378 1.3795-2.1284.2957-.7632.4966-1.636.552-2.9124.056-1.2809.0692-1.6898.063-4.948-.0063-3.2583-.021-3.6668-.0817-4.9465-.0607-1.2797-.264-2.1487-.5633-2.9117-.3084-.7889-.72-1.4568-1.3876-2.1228C21.2982 1.33 20.628.9208 19.8378.6165 19.074.321 18.2017.1197 16.9244.0645 15.6471.0093 15.236-.005 11.977.0014 8.718.0076 8.31.0215 7.0301.0839m.1402 21.6932c-1.17-.0509-1.8053-.2453-2.2287-.408-.5606-.216-.96-.4771-1.3819-.895-.422-.4178-.6811-.8186-.9-1.378-.1644-.4234-.3624-1.058-.4171-2.228-.0595-1.2645-.072-1.6442-.079-4.848-.007-3.2037.0053-3.583.0607-4.848.05-1.169.2456-1.805.408-2.2282.216-.5613.4762-.96.895-1.3816.4188-.4217.8184-.6814 1.3783-.9003.423-.1651 1.0575-.3614 2.227-.4171 1.2655-.06 1.6447-.072 4.848-.079 3.2033-.007 3.5835.005 4.8495.0608 1.169.0508 1.8053.2445 2.228.408.5608.216.96.4754 1.3816.895.4217.4194.6816.8176.9005 1.3787.1653.4217.3617 1.056.4169 2.2263.0602 1.2655.0739 1.645.0796 4.848.0058 3.203-.0055 3.5834-.061 4.848-.051 1.17-.245 1.8055-.408 2.2294-.216.5604-.4763.96-.8954 1.3814-.419.4215-.8181.6811-1.3783.9-.4224.1649-1.0577.3617-2.2262.4174-1.2656.0595-1.6448.072-4.8493.079-3.2045.007-3.5825-.006-4.848-.0608M16.953 5.5864A1.44 1.44 0 1 0 18.39 4.144a1.44 1.44 0 0 0-1.437 1.4424M5.8385 12.012c.0067 3.4032 2.7706 6.1557 6.173 6.1493 3.4026-.0065 6.157-2.7701 6.1506-6.1733-.0065-3.4032-2.771-6.1565-6.174-6.1498-3.403.0067-6.156 2.771-6.1496 6.1738M8 12.0077a4 4 0 1 1 4.008 3.9921A3.9996 3.9996 0 0 1 8 12.0077" /> },
	zoom: {
		viewBox: '0 0 24 24',
		body: (
			<g fill="#2D8CFF">
<path d="M5.033 14.649H.743a.74.74 0 0 1-.686-.458.74.74 0 0 1 .16-.808L3.19 10.41H1.06A1.06 1.06 0 0 1 0 9.35h3.957c.301 0 .57.18.686.458a.74.74 0 0 1-.161.808L1.51 13.59h2.464c.585 0 1.06.475 1.06 1.06zM24 11.338c0-1.14-.927-2.066-2.066-2.066-.61 0-1.158.265-1.537.686a2.061 2.061 0 0 0-1.536-.686c-1.14 0-2.066.926-2.066 2.066v3.311a1.06 1.06 0 0 0 1.06-1.06v-2.251a1.004 1.004 0 0 1 2.013 0v2.251c0 .586.474 1.06 1.06 1.06v-3.311a1.004 1.004 0 0 1 2.012 0v2.251c0 .586.475 1.06 1.06 1.06zM16.265 12a2.728 2.728 0 1 1-5.457 0 2.728 2.728 0 0 1 5.457 0zm-1.06 0a1.669 1.669 0 1 0-3.338 0 1.669 1.669 0 0 0 3.338 0zm-4.82 0a2.728 2.728 0 1 1-5.458 0 2.728 2.728 0 0 1 5.457 0zm-1.06 0a1.669 1.669 0 1 0-3.338 0 1.669 1.669 0 0 0 3.338 0z"/>
			</g>
		),
	},
	meet: {
		viewBox: '0 0 176 138',
		body: (
			<g fill="none">
<path fill="url(#meet-camera)" d="M102.015 81.88c-6.829-4.718-6.921-14.778-.179-19.62L157 22.643c7.94-5.701 19-.038 19 9.737v77.755c0 9.675-10.861 15.359-18.821 9.859z"/>
	<path fill="url(#meet-body)" d="M0 44C0 19.7 19.7 0 44 0h64c11.046 0 20 8.954 20 20v98c0 11.046-8.954 20-20 20H20c-11.046 0-20-8.954-20-20z"/>
	<mask id="meet-mask" width="129" height="138" x="0" y="0" maskUnits="userSpaceOnUse">
		<path fill="#fff" d="M0 44C0 19.7 19.7 0 44 0h64c11.046 0 20 8.954 20 20v98c0 11.046-8.954 20-20 20H20c-11.046 0-20-8.954-20-20z"/>
	</mask>
	<g filter="url(#meet-blur)" mask="url(#meet-mask)"><path fill="url(#meet-highlight)" d="M65.906 72.198 175.906 9v124z"/></g>
	<circle cx="30" cy="108" r="14" fill="#fff"/>
	<defs>
		<linearGradient id="meet-camera" x1="120.8" x2="219.2" y1="77.44" y2="77.44" gradientUnits="userSpaceOnUse"><stop stopColor="#F6A100"/><stop offset="1" stopColor="#FFBE00"/></linearGradient>
		<linearGradient id="meet-highlight" x1="128.22" x2="70.5" y1="64.32" y2="64.19" gradientUnits="userSpaceOnUse"><stop offset=".15" stopColor="#FFB5E8"/><stop offset="1" stopColor="#FFDBF5" stopOpacity="0"/></linearGradient>
		<radialGradient id="meet-body" cx="0" cy="0" r="1" gradientTransform="matrix(-159.725 0 0 -135.852 144.325 42)" gradientUnits="userSpaceOnUse"><stop offset=".15" stopColor="#FFE921"/><stop offset="1" stopColor="#FEC700"/></radialGradient>
		<filter id="meet-blur" width="166" height="180" x="37.91" y="-19" colorInterpolationFilters="sRGB" filterUnits="userSpaceOnUse"><feGaussianBlur stdDeviation="14"/></filter>
	</defs>
			</g>
		),
	},
	teams: {
		viewBox: '0 0 24 24',
		body: (
			<g fill="none">
<path d="M11 10h6.109A2.891 2.891 0 0 1 20 12.891V18a3 3 0 0 1-6 0v-5.109A2.891 2.891 0 0 0 11.109 10H11Z" fill="url(#teams-a)"/>
	<path d="M4 11.891A2.891 2.891 0 0 1 6.891 9h4.218A2.891 2.891 0 0 1 14 11.891V18a3 3 0 0 0 3 3H8.956A4.956 4.956 0 0 1 4 16.043v-4.152Z" fill="url(#teams-b)"/>
	<path d="M16.5 9a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5Z" fill="url(#teams-c)"/>
	<path d="M9 8a3 3 0 1 0 0-6 3 3 0 0 0 0 6Z" fill="url(#teams-d)"/>
	<rect x="2" y="10" width="9" height="9" rx="2" fill="url(#teams-e)"/>
	<path fill="#fff" d="M8.406 12.917H7.066V17H5.934v-4.083h-1.34V12h3.812v.917Z"/>
	<defs>
		<radialGradient id="teams-a" cx="0" cy="0" r="1" gradientTransform="translate(19.899 11.087) scale(6.739 16.635)" gradientUnits="userSpaceOnUse"><stop stopColor="#A98AFF"/><stop offset=".14" stopColor="#8C75FF"/><stop offset=".565" stopColor="#5F50E2"/><stop offset=".9" stopColor="#3C2CB8"/></radialGradient>
		<radialGradient id="teams-b" cx="0" cy="0" r="1" gradientTransform="rotate(68.154 -4.032 7.183) scale(16.376 16.562)" gradientUnits="userSpaceOnUse"><stop stopColor="#85C2FF"/><stop offset=".69" stopColor="#7588FF"/><stop offset="1" stopColor="#6459FE"/></radialGradient>
		<radialGradient id="teams-c" cx="0" cy="0" r="1" gradientTransform="matrix(0 -5 6.311 0 16.5 5.786)" gradientUnits="userSpaceOnUse"><stop offset=".268" stopColor="#6868F7"/><stop offset="1" stopColor="#3923B1"/></radialGradient>
		<radialGradient id="teams-d" cx="0" cy="0" r="1" gradientTransform="matrix(0 -6 7.573 0 9 4.143)" gradientUnits="userSpaceOnUse"><stop offset=".268" stopColor="#8282FF"/><stop offset="1" stopColor="#3923B1"/></radialGradient>
		<radialGradient id="teams-e" cx="0" cy="0" r="1" gradientTransform="rotate(45 -11.071 7.414) scale(12.728)" gradientUnits="userSpaceOnUse"><stop offset=".047" stopColor="#688EFF"/><stop offset=".947" stopColor="#230F94"/></radialGradient>
	</defs>
			</g>
		),
	},
}

export type Brand = 'youtube' | 'tiktok' | 'instagram' | 'zoom' | 'meet' | 'teams'

export default function BrandMark({ name, className }: { name: Brand; className?: string }) {
	const { viewBox = '0 0 24 24', body } = marks[name]
	return (
		<svg viewBox={viewBox} className={className} aria-hidden>
			{body}
		</svg>
	)
}
