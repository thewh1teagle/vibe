import { createElement } from 'react'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'
import type { Segment } from '~/lib/transcript'
import { includesSummary, includesTranscript, segmentMetadata, type TranscriptExportOptions } from '~/lib/transcript-export'
import boldUrl from '~/assets/fonts/Rubik-Bold.ttf?url'
import regularUrl from '~/assets/fonts/Rubik-Regular.ttf?url'
import { fontsToInstall, PDF_FONT, resolvePdfFonts, type PdfFonts } from './pdf-fonts'

export interface TranscriptPdfLabels {
	transcript: string
	summary: string
}

/**
 * Build the transcript as a real PDF: text stays selectable, right-to-left runs are reordered by
 * the Unicode bidi algorithm, and pages break on their own.
 *
 * The renderer and the embedded font weigh about a megabyte between them, so both the library and
 * the document that uses it are imported on the first export rather than at startup.
 */
export async function transcriptToPdf(segments: Segment[], summary: string, options: TranscriptExportOptions, labels: TranscriptPdfLabels) {
	const [{ Font, pdf }, { TranscriptDocument }] = await Promise.all([import('@react-pdf/renderer'), import('./transcript-document')])
	// Rubik carries Latin and Hebrew in one family; `resolvePdfFonts` finds the rest. Registering it
	// again is harmless.
	Font.register({
		family: PDF_FONT,
		fonts: [
			{ src: regularUrl, fontWeight: 400 },
			{ src: boldUrl, fontWeight: 700 },
		],
	})
	// Bold and regular are separate files, and a bold CJK font is only worth loading for bold CJK text.
	const headings = [options.title, labels.transcript, labels.summary, ...new Set(segments.map((segment) => segmentMetadata(segment, options)))].join('')
	const text = [...(includesTranscript(options.content) ? segments.map((segment) => segment.text) : []), includesSummary(options.content) ? summary : '']
	const body = await resolvePdfFonts(Font, text.join(''), false)
	let bold: PdfFonts | undefined
	try {
		bold = await resolvePdfFonts(Font, headings, true)
		// `pdf()` is typed for a <Document> element; ours renders one, which the types cannot see.
		const document = createElement(TranscriptDocument, { segments, summary, options, labels, fonts: { body, bold } }) as Parameters<typeof pdf>[0]
		const blob = await pdf(document).toBlob()
		const unreadable = body.unreadable + bold.unreadable
		if (unreadable) {
			// One notice for a whole batch of automatic exports.
			toast.warning(m.exportPdfMissingLetters({ fonts: fontsToInstall(unreadable, text.join('') + headings) }), { id: 'pdf-fonts', duration: 60_000 })
		}
		return new Uint8Array(await blob.arrayBuffer())
	} finally {
		body.release()
		bold?.release()
	}
}
