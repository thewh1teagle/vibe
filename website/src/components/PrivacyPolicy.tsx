import { lazy, Suspense } from 'react'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '~/components/ui/dialog'
import { m } from '~/paraglide/messages.js'
import source from '../../public/privacy_policy.md?raw'

const DocViewer = lazy(() => import('~/components/DocViewer'))

// The window shows the title and the date itself, and space separates the parts better than lines do.
const updated = source.match(/^_(.+)_$/m)?.[1]
const policy = source
	.replace(/^## .+$/m, '')
	.replace(/^_.+_$/m, '')
	.replace(/^---$/gm, '')
	.trim()

interface PrivacyPolicyProps {
	open: boolean
	onOpenChange: (open: boolean) => void
}

/** The policy is written in English only, so it reads left to right in every language. */
export default function PrivacyPolicy({ open, onOpenChange }: PrivacyPolicyProps) {
	return (
		<Dialog open={open} onOpenChange={onOpenChange}>
			<DialogContent className="flex max-h-[85svh] flex-col gap-0 overflow-hidden rounded-3xl p-0 sm:max-w-[680px]">
				<header className="shrink-0 border-b border-border px-[21px] py-[21px] pe-14 sm:px-[34px]">
					<DialogTitle className="text-2xl leading-tight">{m['privacy-policy']()}</DialogTitle>
					<DialogDescription lang="en" className="mt-1">
						<bdi dir="ltr">{updated}</bdi>
					</DialogDescription>
				</header>
				<div lang="en" dir="ltr" tabIndex={0} className="min-h-0 overflow-y-auto overscroll-contain px-[21px] pb-[34px] pt-[21px] outline-none sm:px-[34px]">
					<Suspense>
						<DocViewer content={policy} />
					</Suspense>
				</div>
			</DialogContent>
		</Dialog>
	)
}
