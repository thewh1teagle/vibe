import BrandMark, { type Brand } from '~/icons/brands'

/** An app's mark on a white tile, white in the dark theme too, since several marks are black. */
export function Tile({ brand, className }: { brand: Brand; className: string }) {
	return (
		<span className={`flex shrink-0 items-center justify-center rounded-[28%] bg-white shadow-[0_1px_2px_rgb(20_24_40/0.12),0_6px_16px_-6px_rgb(20_24_40/0.25)] ring-1 ring-black/5 ${className}`}>
			<BrandMark name={brand} className="size-[56%]" />
		</span>
	)
}

/** A sheet with a folded corner, in the format's colour. */
export function Sheet({ color, label, className }: { color: string; label: string; className: string }) {
	return (
		<svg viewBox="0 0 44 56" aria-hidden className={`w-auto shrink-0 drop-shadow-sm ${className}`}>
			<path d="M6 0h23l15 15v35a6 6 0 0 1-6 6H6a6 6 0 0 1-6-6V6a6 6 0 0 1 6-6Z" fill={color} />
			<path d="M29 0l15 15H33a4 4 0 0 1-4-4Z" fill="#fff" opacity=".45" />
			<text x="22" y={label.length > 1 ? 40 : 43} textAnchor="middle" fill="#fff" fontSize={label.length > 1 ? 14 : 24} fontWeight="700" fontFamily="Onest Variable, sans-serif">
				{label}
			</text>
		</svg>
	)
}
