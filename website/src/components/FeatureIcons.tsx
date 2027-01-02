import type { ReactNode } from 'react'
import type { Brand } from '~/icons/brands'
import { Sheet, Tile } from './Tiles'

/** Pictures made of things people already know, so a feature is clear before its title is read. */
const Picture = ({ children }: { children: ReactNode }) => (
	<div aria-hidden dir="ltr" className="flex h-20 items-center justify-center gap-3">
		{children}
	</div>
)

const Brands = ({ names }: { names: Brand[] }) => (
	<Picture>
		{names.map((name) => (
			<Tile key={name} brand={name} className="size-[4.25rem]" />
		))}
	</Picture>
)

export const RecordPicture = () => <Brands names={['zoom', 'meet', 'teams']} />
export const LinksPicture = () => <Brands names={['youtube', 'tiktok', 'instagram']} />

export const ExportPicture = () => (
	<Picture>
		<Sheet label="W" color="#2b6cd4" className="h-[4.5rem]" />
		<Sheet label="PDF" color="#dc3e35" className="h-[4.5rem]" />
		<Sheet label="SRT" color="#3f9d6b" className="h-[4.5rem]" />
	</Picture>
)
