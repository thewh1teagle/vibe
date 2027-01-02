import { useEffect, useState, type ReactNode } from 'react'
import { Check, TriangleAlert } from 'lucide-react'
import { useLocation } from 'react-router-dom'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '~/components/ui/dialog'

/** What pages.ts writes into the head of each page. */
interface Page {
	path: string
	title: string
	description: string
	image: string
	imageAlt: string
	url: string
}

const base = import.meta.env.BASE_URL
const views = ['Shared link', 'Google', 'Tab and icons', 'Phone', 'Checks'] as const
type View = (typeof views)[number]

function Example({ name, dark, children }: { name: string; dark?: boolean; children: ReactNode }) {
	return (
		<figure className="min-w-0">
			<figcaption className="mb-2 text-xs font-medium text-muted-foreground">{name}</figcaption>
			<div className={`rounded-2xl p-4 ${dark ? 'bg-[#1b1d22]' : 'bg-[#eceef1]'}`}>{children}</div>
		</figure>
	)
}

function SharedLink({ page }: { page: Page }) {
	const { host } = new URL(page.url)
	const image = <img src={`${base}og/${page.image}`} alt={page.imageAlt} className="aspect-[1200/630] w-full object-cover" />
	const whatsapp = (dark: boolean) => (
		<div className={`ms-auto max-w-[330px] overflow-hidden rounded-xl p-1 ${dark ? 'bg-[#144d37] text-[#e9edef]' : 'bg-[#d9fdd3] text-[#111b21]'}`}>
			<div className={`overflow-hidden rounded-lg ${dark ? 'bg-black/20' : 'bg-black/5'}`}>
				{image}
				<div className="p-2.5 text-[13px] leading-snug">
					<p className="line-clamp-2 font-semibold">{page.title}</p>
					<p className="mt-0.5 line-clamp-2 opacity-70">{page.description}</p>
					<p className="mt-1 text-xs opacity-60">{host}</p>
				</div>
			</div>
			<p className={`break-all px-1.5 py-1.5 text-[13px] underline ${dark ? 'text-[#53bdeb]' : 'text-[#027eb5]'}`}>{page.url}</p>
		</div>
	)
	return (
		<div className="grid gap-5 md:grid-cols-2">
			<Example name="WhatsApp, light">{whatsapp(false)}</Example>
			<Example name="WhatsApp, dark" dark>
				{whatsapp(true)}
			</Example>
			<Example name="Discord and Slack" dark>
				<div className="max-w-[400px] rounded border-s-4 border-[#4e5058] bg-[#2b2d31] p-3 text-[#dbdee1]">
					<p className="text-xs">Vibe</p>
					<p className="mt-1 font-semibold text-[#00a8fc]">{page.title}</p>
					<p className="mt-1 text-sm leading-snug">{page.description}</p>
					<div className="mt-3 overflow-hidden rounded">{image}</div>
				</div>
			</Example>
			<Example name="X">
				<div className="relative max-w-[400px] overflow-hidden rounded-2xl border border-black/10">
					{image}
					<p className="absolute bottom-2.5 left-2.5 max-w-[92%] truncate rounded bg-black/75 px-1.5 text-[13px] leading-5 text-white">{page.title}</p>
				</div>
				<p className="mt-1 text-[13px] text-[#536471]">From {host}</p>
			</Example>
		</div>
	)
}

function Google({ page }: { page: Page }) {
	const crumbs = ['https://' + new URL(page.url).host, ...new URL(page.url).pathname.split('/').filter(Boolean)].join(' › ')
	const result = (dark: boolean) => (
		<div className={`max-w-[600px] rounded-2xl p-5 font-[Arial,sans-serif] ${dark ? 'bg-[#202124] text-[#bdc1c6]' : 'bg-white text-[#4d5156]'}`}>
			<div className="flex items-center gap-3">
				<span className="flex size-7 items-center justify-center rounded-full bg-[#f1f3f4]">
					<img src={`${base}favicon.svg`} alt="" className="size-[18px]" />
				</span>
				<div className="min-w-0 text-xs leading-snug">
					<p className={`text-sm ${dark ? 'text-[#dadce0]' : 'text-[#202124]'}`}>Vibe</p>
					<p className="truncate">{crumbs}</p>
				</div>
			</div>
			<p className={`mt-2 truncate text-xl leading-relaxed ${dark ? 'text-[#8ab4f8]' : 'text-[#1a0dab]'}`}>{page.title}</p>
			<p className="line-clamp-2 text-sm leading-relaxed">{page.description}</p>
		</div>
	)
	return (
		<div className="grid gap-5">
			<Example name="Search result, light">{result(false)}</Example>
			<Example name="Search result, dark" dark>
				{result(true)}
			</Example>
		</div>
	)
}

function TabAndIcons({ page }: { page: Page }) {
	const tab = (dark: boolean) => (
		<div className={`flex h-10 max-w-[250px] items-center gap-2 rounded-t-xl px-3 text-xs ${dark ? 'bg-[#35363a] text-white' : 'bg-white text-black'}`}>
			<img src={`${base}favicon.svg`} alt="" className="size-4 shrink-0" />
			<span className="truncate">{page.title}</span>
		</div>
	)
	const colors = [...document.querySelectorAll<HTMLMetaElement>('meta[name=theme-color]')].map((meta) => ({ name: meta.media.includes('dark') ? 'dark' : 'light', color: meta.content }))
	return (
		<div className="grid gap-5 md:grid-cols-2">
			<Example name="Browser tab, light">{tab(false)}</Example>
			<Example name="Browser tab, dark" dark>
				{tab(true)}
			</Example>
			<Example name="Icon on a phone's home screen">
				<div className="w-fit text-center text-xs text-black">
					<img src={`${base}favicon-180x180.png`} alt="" className="size-16 rounded-[14px] bg-white shadow" />
					<p className="mt-1.5">Vibe</p>
				</div>
			</Example>
			<Example name="Colour of the browser's bar on a phone">
				<div className="flex gap-3 text-xs text-black">
					{colors.map(({ name, color }) => (
						<div key={name}>
							<div className="h-14 w-24 rounded-lg border border-black/10" style={{ background: color }} />
							<p className="mt-1.5">
								{name} {color}
							</p>
						</div>
					))}
				</div>
			</Example>
		</div>
	)
}

function Phone({ page }: { page: Page }) {
	return (
		<div className="mx-auto h-[720px] w-[398px] max-w-full overflow-hidden rounded-[44px] bg-foreground/80 p-1">
			<iframe key={page.path} src={base + page.path} title={`${page.title} on a phone`} className="h-full w-full rounded-[40px]" />
		</div>
	)
}

function Checks({ page }: { page: Page }) {
	const [image, setImage] = useState<{ width: number; height: number; kilobytes: number } | null>(null)
	useEffect(() => {
		let live = true
		setImage(null)
		fetch(`${base}og/${page.image}`)
			.then((response) => response.blob())
			.then(async (blob) => {
				const { width, height } = await createImageBitmap(blob)
				if (live) setImage({ width, height, kilobytes: Math.round(blob.size / 1024) })
			})
			.catch(() => live && setImage({ width: 0, height: 0, kilobytes: 0 }))
		return () => {
			live = false
		}
	}, [page.image])

	const checks = [
		{ name: 'Title', value: `${page.title.length} characters`, good: page.title.length <= 60, hint: 'Google cuts it after about 60' },
		{ name: 'Description', value: `${page.description.length} characters`, good: page.description.length <= 160, hint: 'Google cuts it after about 160' },
		...(image
			? [
					{ name: 'Picture size', value: `${image.width} × ${image.height}`, good: image.width === 1200 && image.height === 630, hint: 'Should be 1200 × 630' },
					{ name: 'Picture weight', value: `${image.kilobytes} KB`, good: image.kilobytes > 0 && image.kilobytes < 300, hint: 'WhatsApp may skip pictures over about 300 KB' },
				]
			: []),
	]
	return (
		<dl className="divide-y divide-border">
			{checks.map(({ name, value, good, hint }) => (
				<div key={name} className="flex items-center gap-3 py-3">
					{good ? <Check className="size-5 text-success" aria-label="Good" /> : <TriangleAlert className="size-5 text-amber-500" aria-label="Look at this" />}
					<dt className="w-36 font-medium">{name}</dt>
					<dd className="text-muted-foreground">
						{value}
						{!good && `. ${hint}.`}
					</dd>
				</div>
			))}
			{[
				['Title', page.title],
				['Description', page.description],
				['Address', page.url],
				['Picture text', page.imageAlt],
			].map(([name, value]) => (
				<div key={value} className="py-3">
					<dt className="text-xs text-muted-foreground">{name}</dt>
					<dd className="break-words">{value}</dd>
				</div>
			))}
		</dl>
	)
}

/** Only in development: what surrounds each page and cannot be seen on it, such as the card a shared link becomes. */
export default function DevPreview({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
	const { pathname } = useLocation()
	const [pages, setPages] = useState<Page[]>([])
	const [path, setPath] = useState('')
	const [view, setView] = useState<View>('Shared link')
	const page = pages.find((entry) => entry.path === path) ?? pages[0]

	useEffect(() => {
		if (!open) return
		setPath(pathname.replace(/^\/|\/$/g, ''))
		fetch(`${base}__pages.json`)
			.then((response) => response.json())
			.then(setPages)
			.catch(console.error)
	}, [open, pathname])

	return (
		<Dialog open={open} onOpenChange={onOpenChange}>
			<DialogContent dir="ltr" lang="en" className="flex h-[min(88svh,55rem)] flex-col gap-0 overflow-hidden rounded-3xl p-0 sm:max-w-[960px]">
				<header className="shrink-0 border-b border-border px-6 pt-5">
					<DialogTitle className="text-xl">Around the page</DialogTitle>
					<DialogDescription className="sr-only">How this page looks when it is shared, found or saved.</DialogDescription>
					<div className="mt-4 flex flex-wrap items-end justify-between gap-3">
						<div className="flex flex-wrap gap-5 text-sm">
							{views.map((name) => (
								<button
									key={name}
									type="button"
									aria-pressed={view === name}
									onClick={() => setView(name)}
									className={`border-b-2 pb-3 ${view === name ? 'border-foreground font-medium' : 'border-transparent text-muted-foreground hover:text-foreground'}`}>
									{name}
								</button>
							))}
						</div>
						<select
							aria-label="Page to preview"
							value={page?.path ?? ''}
							onChange={(event) => setPath(event.target.value)}
							className="mb-2.5 h-9 rounded-full border border-border bg-background px-3 text-sm text-foreground">
							{pages.map((entry) => (
								<option key={entry.path} value={entry.path}>
									/{entry.path}
								</option>
							))}
						</select>
					</div>
				</header>
				<div className="min-h-0 flex-1 overflow-y-auto overscroll-contain p-6">
					{page && view === 'Shared link' && <SharedLink page={page} />}
					{page && view === 'Google' && <Google page={page} />}
					{page && view === 'Tab and icons' && <TabAndIcons page={page} />}
					{page && view === 'Phone' && <Phone page={page} />}
					{page && view === 'Checks' && <Checks page={page} />}
				</div>
			</DialogContent>
		</Dialog>
	)
}
