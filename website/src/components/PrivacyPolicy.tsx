import { useEffect, useRef, useState } from 'react'
import { Download, Printer } from 'lucide-react'
import { Button, buttonVariants } from '~/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '~/components/ui/dialog'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'
import printStyles from '~/policy-print.css?raw'
import source from '../../public/privacy_policy.md?raw'

// The window shows the title and the date itself, and space separates the parts better than lines do.
const title = source.match(/^## (.+)$/m)?.[1] ?? ''
const updated = source.match(/^_(.+)_$/m)?.[1] ?? ''
const day = updated.match(/\d{4}-\d{2}-\d{2}/)?.[0]
const policy = source
	.replace(/^## .+$/m, '')
	.replace(/^_.+_$/m, '')
	.replace(/^---$/gm, '')
	.trim()

const prose = [
	'text-[15px] leading-7 text-foreground/80',
	'[&_h3]:mb-1.5 [&_h3]:mt-[34px] [&_h3]:text-[17px] [&_h3]:font-semibold [&_h3]:tracking-[-0.02em] [&_h3]:text-foreground',
	'[&_p]:mb-3 [&_ul]:mb-3 [&_ul]:list-disc [&_ul]:ps-5 [&_li]:mb-1.5 [&_li]:marker:text-muted-foreground',
	'[&_:is(strong,code)]:font-medium [&_:is(strong,code)]:font-sans [&_:is(strong,code)]:text-foreground',
	'[&_a]:text-foreground [&_a]:underline [&_a]:decoration-foreground/30 [&_a]:underline-offset-4 [&_a]:transition-colors hover:[&_a]:decoration-foreground',
].join(' ')

/** Prints the policy alone, as a document, and not the page behind it. */
function print(body: string) {
	const frame = document.createElement('iframe')
	frame.setAttribute('aria-hidden', 'true')
	frame.tabIndex = -1
	frame.style.cssText = 'position:fixed;width:0;height:0;border:0;visibility:hidden'
	frame.srcdoc = `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Vibe ${title}</title><style>${printStyles}</style></head><body>
<header><div class="sender"><img src="${import.meta.env.BASE_URL}logo.svg" alt="">Vibe</div><h1>${title}</h1><p>${updated}</p></header>${body}</body></html>`
	frame.onload = () => {
		const page = frame.contentWindow
		if (!page) return frame.remove()
		page.onafterprint = () => setTimeout(() => frame.remove())
		page.print()
	}
	document.body.append(frame)
}

interface PrivacyPolicyProps {
	open: boolean
	onOpenChange: (open: boolean) => void
}

/** The policy is written in English only, so its text reads left to right in every language. */
export default function PrivacyPolicy({ open, onOpenChange }: PrivacyPolicyProps) {
	const [html, setHtml] = useState('')
	const text = useRef<HTMLDivElement>(null)

	// Ready before anyone opens the window, without holding up the page itself.
	useEffect(() => {
		let live = true
		import('marked').then(async ({ marked }) => {
			const rendered = await marked(policy)
			if (live) setHtml(rendered)
		})
		return () => {
			live = false
		}
	}, [])

	const date = day && new Intl.DateTimeFormat(getLocale(), { dateStyle: 'long', timeZone: 'UTC' }).format(new Date(day))

	return (
		<Dialog open={open} onOpenChange={onOpenChange}>
			{/* A set height, so the window never changes size once it is on the screen. */}
			<DialogContent
				onOpenAutoFocus={(event) => {
					// On the text, so the keyboard scrolls it right away.
					event.preventDefault()
					text.current?.focus()
				}}
				className="flex h-[min(85svh,55rem)] flex-col gap-0 overflow-hidden rounded-3xl p-0 dark:border-white/10 dark:bg-[#1e1e1e] dark:shadow-[0_34px_89px_rgb(0_0_0/0.6)] sm:max-w-[680px]">
				<header className="flex shrink-0 items-center gap-[13px] border-b border-border px-[21px] py-[21px] pe-14 dark:border-white/10 sm:px-[34px]">
					<img src={`${import.meta.env.BASE_URL}logo.svg`} alt="" className="size-11" />
					<div>
						<DialogTitle className="text-xl leading-tight">{m['privacy-policy']()}</DialogTitle>
						<DialogDescription className="mt-0.5">{date && m.privacyUpdated({ date })}</DialogDescription>
					</div>
				</header>

				<div ref={text} tabIndex={0} className="min-h-0 flex-1 overflow-y-auto overscroll-contain px-[21px] pb-[34px] pt-[21px] outline-none sm:px-[34px]">
					<div lang="en" dir="ltr" className={prose} dangerouslySetInnerHTML={{ __html: html }} />
				</div>

				<footer className="flex shrink-0 gap-2 border-t border-border px-[21px] py-[13px] dark:border-white/10 sm:justify-end sm:px-[34px]">
					{/* Phones have no dependable way to print one part of a page; the PDF serves there. */}
					<Button variant="outline" className="max-sm:hidden" disabled={!html} onClick={() => print(html)}>
						<Printer aria-hidden />
						{m.print()}
					</Button>
					<a href={`${import.meta.env.BASE_URL}privacy_policy.pdf`} download="Vibe Privacy Policy.pdf" className={buttonVariants({ className: 'max-sm:flex-1' })}>
						<Download aria-hidden />
						{m.downloadPdf()}
					</a>
				</footer>
			</DialogContent>
		</Dialog>
	)
}
