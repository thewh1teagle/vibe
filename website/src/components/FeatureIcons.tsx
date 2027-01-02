import type { ReactNode } from 'react'
import { AudioLines, Keyboard, Mic, Monitor, Smartphone } from 'lucide-react'

/** Small pictures that say what a feature is before its title is read. All share one height. */
function Picture({ children }: { children: ReactNode }) {
	return (
		<div aria-hidden dir="ltr" className="flex h-16 items-center justify-center">
			{children}
		</div>
	)
}

const tile = 'flex size-14 items-center justify-center rounded-2xl text-white shadow-sm ring-3 ring-background'

/** A sheet with a folded corner and the format's colour. */
function Sheet({ color, label, className = '' }: { color: string; label?: string; className?: string }) {
	return (
		<svg viewBox="0 0 44 56" className={`h-14 w-11 drop-shadow-sm ${className}`}>
			<path d="M6 0h23l15 15v35a6 6 0 0 1-6 6H6a6 6 0 0 1-6-6V6a6 6 0 0 1 6-6Z" fill={color} />
			<path d="M29 0l15 15H33a4 4 0 0 1-4-4Z" fill="#fff" opacity=".45" />
			{label ? (
				<text x="22" y="40" textAnchor="middle" fill="#fff" fontSize={label.length > 1 ? 14 : 23} fontWeight="700" fontFamily="Onest Variable, sans-serif">
					{label}
				</text>
			) : (
				<path d="M12 30v8M18 25v18M24 29v10M30 24v20" stroke="#fff" strokeWidth="3" strokeLinecap="round" />
			)}
		</svg>
	)
}

export const RecordPicture = () => (
	<Picture>
		<span className={`${tile} bg-[#e5484d]`}>
			<Mic className="size-7" />
		</span>
		<span className={`${tile} -ml-3 bg-[#3b4252]`}>
			<Monitor className="size-7" />
		</span>
	</Picture>
)

export const SpeakersPicture = () => (
	<Picture>
		<svg viewBox="0 0 92 56" className="h-14 drop-shadow-sm">
			<path d="M12 2h36a10 10 0 0 1 10 10v10a10 10 0 0 1-10 10H20L8 41V31A10 10 0 0 1 2 22V12A10 10 0 0 1 12 2Z" fill="var(--speaker-one)" />
			<path d="M44 20h36a10 10 0 0 1 10 10v10a10 10 0 0 1-6 9v6l-9-5H44a10 10 0 0 1-10-10V30a10 10 0 0 1 10-10Z" fill="var(--speaker-two)" stroke="var(--background)" strokeWidth="3" />
			<path d="M46 31h32M46 39h20" stroke="#fff" strokeWidth="4" strokeLinecap="round" />
			<path d="M13 13h32" stroke="#fff" strokeWidth="4" strokeLinecap="round" />
		</svg>
	</Picture>
)

export const ExportPicture = () => (
	<Picture>
		<Sheet color="#2b6cd4" label="W" className="-rotate-6" />
		<Sheet color="#dc3e35" label="PDF" className="z-10 -mx-1.5" />
		<Sheet color="#3f9d6b" label="SRT" className="rotate-6" />
	</Picture>
)

export const DictatePicture = () => (
	<Picture>
		<span className={`${tile} bg-brand`}>
			<AudioLines className="size-7" />
		</span>
		<span className={`${tile} -ml-3 bg-[#3b4252]`}>
			<Keyboard className="size-7" />
		</span>
	</Picture>
)

export const FilesPicture = () => (
	<Picture>
		<Sheet color="#f0a13a" className="-rotate-12" />
		<Sheet color="#e8833a" className="z-10 -mx-5 -translate-y-0.5" />
		<Sheet color="#d9663b" className="z-20 rotate-12" />
	</Picture>
)

export const YouTubePicture = () => (
	<Picture>
		<svg viewBox="0 0 76 54" className="h-[3.25rem] drop-shadow-sm">
			<rect width="76" height="54" rx="14" fill="#f03" />
			<path d="M31 16.5v21a1.5 1.5 0 0 0 2.3 1.3l17-10.5a1.5 1.5 0 0 0 0-2.6l-17-10.5a1.5 1.5 0 0 0-2.3 1.3Z" fill="#fff" />
		</svg>
	</Picture>
)

export const SummaryPicture = () => (
	<Picture>
		<svg viewBox="0 0 92 56" className="h-14 drop-shadow-sm">
			<path d="M2 8h30M2 18h24M2 28h30M2 38h20M2 48h28" stroke="var(--muted-foreground)" strokeOpacity=".45" strokeWidth="4" strokeLinecap="round" />
			<rect x="42" y="4" width="48" height="48" rx="13" fill="#8b5bd6" />
			<path d="M53 20h.01M53 28h.01M53 36h.01" stroke="#fff" strokeWidth="5" strokeLinecap="round" />
			<path d="M62 20h17M62 28h17M62 36h10" stroke="#fff" strokeWidth="4" strokeLinecap="round" />
		</svg>
	</Picture>
)

export const PhonePicture = () => (
	<Picture>
		<span className={`${tile} bg-[#1f9d8b]`}>
			<Smartphone className="size-7" />
		</span>
		<span className="mx-1.5 flex gap-1">
			<i className="size-1.5 rounded-full bg-muted-foreground/35" />
			<i className="size-1.5 rounded-full bg-muted-foreground/60" />
			<i className="size-1.5 rounded-full bg-muted-foreground/90" />
		</span>
		<span className={`${tile} bg-[#3b4252]`}>
			<Monitor className="size-7" />
		</span>
	</Picture>
)
