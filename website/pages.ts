/**
 * What a link to each page shows in a chat, a search result or a browser tab.
 *
 * GitHub Pages serves files, and the site is one app: without a file of its own, every inner page
 * was answered with "404" and the home page's preview. The build writes one small HTML file per page
 * here, the same app with its own title, description, picture and address.
 */
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'fs'
import path from 'path'
import type { Plugin } from 'vite'

const SITE = 'https://thewh1teagle.github.io/vibe/'
const text = JSON.parse(readFileSync(path.resolve(__dirname, '../i18n/website/en-US.json'), 'utf8')) as Record<string, string>

const CHANGELOG = 'What is new in Vibe, release by release.'

interface Page {
	/** Relative to the site, '' for home. */
	path: string
	title: string
	description: string
	/** A file in public/og. */
	image: string
	imageAlt: string
}

const home: Page = {
	path: '',
	title: 'Vibe: free, private transcription on your own computer',
	description: text.description,
	image: 'home.png',
	imageAlt: `Vibe. ${text.title}`,
}

function releases(): Page[] {
	const folder = path.resolve(__dirname, '../i18n/changelog')
	return readdirSync(folder)
		.filter((file) => /^\d+\.\d+\.\d+\.md$/.test(file))
		.map((file) => {
			const raw = readFileSync(path.join(folder, file), 'utf8')
			const version = file.replace(/\.md$/, '')
			const title = raw.match(/^title:\s*"?(.*?)"?\s*$/m)?.[1] ?? ''
			const names = [...raw.matchAll(/^- .*?\*\*(.+?)\*\*/gm)].map((match) => match[1])
			return {
				path: `changelog/${version}`,
				title: `Vibe ${version}: ${title}`,
				description: names.length ? `${names.slice(0, 6).join(', ')}.` : CHANGELOG,
				image: 'changelog.png',
				imageAlt: "What's new in Vibe",
			}
		})
}

const pages = (): Page[] => [
	home,
	{ path: 'models', title: 'Speech models for every language | Vibe', description: 'Find the speech model that fits your language. Every one runs on your own computer.', image: 'models.png', imageAlt: text.modelsTitle },
	{ path: 'docs', title: 'Install and use Vibe', description: 'How to install Vibe and choose a model.', image: home.image, imageAlt: home.imageAlt },
	{ path: 'changelog', title: "What's new in Vibe", description: CHANGELOG, image: 'changelog.png', imageAlt: "What's new in Vibe" },
	...releases(),
]

const escape = (value: string) => value.replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;')
const addressOf = (page: Page) => SITE + (page.path && `${page.path}/`)

function head(page: Page, version: string) {
	const url = addressOf(page)
	const image = `${SITE}og/${page.image}`
	const meta = (key: 'name' | 'property', name: string, content: string) => `<meta ${key}="${name}" content="${escape(content)}" />`
	const tags = [
		`<title>${escape(page.title)}</title>`,
		meta('name', 'description', page.description),
		`<link rel="canonical" href="${url}" />`,
		meta('property', 'og:type', page.path.startsWith('changelog/') ? 'article' : 'website'),
		meta('property', 'og:site_name', 'Vibe'),
		meta('property', 'og:title', page.title),
		meta('property', 'og:description', page.description),
		meta('property', 'og:url', url),
		meta('property', 'og:image', image),
		meta('property', 'og:image:width', '1200'),
		meta('property', 'og:image:height', '630'),
		meta('property', 'og:image:alt', page.imageAlt),
		meta('name', 'twitter:card', 'summary_large_image'),
	]
	if (!page.path) {
		const app = {
			'@context': 'https://schema.org',
			'@type': 'SoftwareApplication',
			name: 'Vibe',
			url,
			description: page.description,
			image,
			applicationCategory: 'MultimediaApplication',
			operatingSystem: 'macOS, Windows, Linux',
			softwareVersion: version.replace(/^v/, ''),
			license: 'https://opensource.org/licenses/MIT',
			offers: { '@type': 'Offer', price: '0', priceCurrency: 'USD' },
			sameAs: ['https://github.com/thewh1teagle/vibe', 'https://discord.gg/EcxWSstQN8'],
		}
		tags.push(`<script type="application/ld+json">${JSON.stringify(app).replace(/</g, '\\u003c')}</script>`)
	}
	return tags.join('\n\t\t')
}

const SLOT = '<!-- page -->'

export function pageHeads(): Plugin {
	const version = () => (JSON.parse(readFileSync(path.resolve(__dirname, 'src/lib/latest_release.json'), 'utf8')) as { version: string }).version
	let out = ''
	let building = false
	return {
		name: 'page-heads',
		configResolved(config) {
			out = path.resolve(config.root, config.build.outDir)
			building = config.command === 'build'
		},
		// The build keeps the slot, so every page below starts from the finished HTML.
		transformIndexHtml: (html) => (building ? html : html.replace(SLOT, head(home, version()))),
		// For the developer tools, which show how a link to each page will look.
		configureServer(server) {
			server.middlewares.use((request, response, next) => {
				if (!request.url?.endsWith('/__pages.json')) return next()
				response.setHeader('Content-Type', 'application/json')
				response.end(JSON.stringify(pages().map((page) => ({ ...page, url: addressOf(page) }))))
			})
		},
		closeBundle() {
			if (!building) return
			const shell = readFileSync(path.join(out, 'index.html'), 'utf8')
			if (!shell.includes(SLOT)) throw new Error(`index.html has no ${SLOT}`)
			const all = pages()
			for (const page of all) {
				const folder = path.join(out, page.path)
				mkdirSync(folder, { recursive: true })
				writeFileSync(path.join(folder, 'index.html'), shell.replace(SLOT, () => head(page, version())))
			}
			// An address nobody has: the app opens and shows the home page, and search engines skip it.
			writeFileSync(path.join(out, '404.html'), shell.replace(SLOT, '<title>Vibe</title>\n\t\t<meta name="robots" content="noindex" />'))
			// Kept for links to /features from before it became part of the home page.
			mkdirSync(path.join(out, 'features'), { recursive: true })
			writeFileSync(path.join(out, 'features/index.html'), shell.replace(SLOT, () => head(home, version())))
			const urls = all.map((page) => `\t<url><loc>${addressOf(page)}</loc></url>`).join('\n')
			writeFileSync(
				path.join(out, 'sitemap.xml'),
				`<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${urls}\n</urlset>\n`,
			)
		},
	}
}
