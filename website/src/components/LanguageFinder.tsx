import { useMemo, useState } from 'react'
import { Link } from 'react-router-dom'
import LanguageCombobox, { matchesQuery } from '~/components/LanguageCombobox'
import { languageName, languageOptions, supportedLanguages } from '~/lib/languages'
import { defaultLanguage, formatSize, ANY_LANGUAGE, modelsFor } from '~/lib/models'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'

/** The choices in large type; every other language is in the list under them. */
const offered = ['en', 'es', 'zh', 'hi', 'pt', 'fr', 'de', 'ja', 'ko', 'it', 'tr', 'pl', 'nl', 'vi', 'he', 'ar', 'ru', 'uk']

const speech = { natural: m.speechNatural, mixed: m.speechMixed, phone: m.speechPhone, read: m.speechRead }

function name(code: string, locale: string) {
	const text = languageName(locale, code)
	return text.charAt(0).toLocaleUpperCase(locale) + text.slice(1)
}

export default function LanguageFinder() {
	const locale = getLocale()
	const [language, setLanguage] = useState(() => {
		const own = defaultLanguage(locale)
		return own === ANY_LANGUAGE ? 'en' : own
	})
	const [query, setQuery] = useState('')
	// A language from the long list joins the short one, so the choice stays in sight.
	const choices = offered.includes(language) ? offered : [...offered, language]
	const options = useMemo(() => languageOptions(supportedLanguages, locale), [locale])
	const needle = query.trim().toLowerCase()
	const { top } = modelsFor(language)
	const [result, ...others] = top?.accuracy?.filter((entry) => language in entry.errors) ?? []
	const correct = (value: number) => new Intl.NumberFormat(locale, { style: 'percent', maximumFractionDigits: 0 }).format(Math.min(99, 100 - value) / 100)

	return (
		<section className="site-container section">
			<h2 className="section-title text-center">{m.languageTitle()}</h2>
			<p className="mx-auto mt-4 max-w-[46ch] text-balance text-center text-lg text-muted-foreground">{m.languageText()}</p>

			<div className="mt-14 grid items-center lg:items-start gap-12 lg:grid-cols-[1.25fr_1fr] lg:gap-20">
				<div>
					<div role="group" aria-label={m.modelsLanguageLabel()} className="flex flex-wrap content-start gap-x-5 gap-y-1.5 sm:gap-x-7 sm:gap-y-2">
						{choices.map((code) => (
							<button
								key={code}
								type="button"
								lang={code}
								aria-pressed={code === language}
								title={name(code, locale)}
								onClick={() => setLanguage(code)}
								className={`cursor-pointer text-[1.5rem] font-medium leading-snug tracking-[-0.02em] transition-colors sm:text-[1.75rem] ${
									code === language ? 'text-brand-text' : 'text-foreground/55 hover:text-foreground'
								}`}>
								{name(code, code)}
							</button>
						))}
					</div>
					<LanguageCombobox
						value={language}
						onSelect={setLanguage}
						groups={[{ label: null, items: options.filter((option) => matchesQuery(option, needle)) }]}
						query={query}
						onQueryChange={setQuery}
						triggerLabel={m.languageMore()}
						searchLabel={m.modelsSearchLanguage()}
						ariaLabel={m.modelsLanguageLabel()}
						emptyLabel={m.modelsNoLanguage()}
						className="mt-6 h-12 max-w-xs text-base"
					/>
				</div>

				{top && (
					<div aria-live="polite" className="flex flex-col rounded-[2rem] bg-muted p-7 sm:p-9">
						{result ? (
							<>
								<p className="text-[clamp(4rem,8vw,5.5rem)] font-semibold leading-[0.9] tracking-[-0.05em]">
									{correct(result.errors[language])}
								</p>
								<p className="mt-4 text-lg font-medium">{result.unit === 'words' ? m.languageRightWords() : m.languageRightCharacters()}</p>
								<p className="mt-1 text-sm text-muted-foreground">
									{speech[result.speech]()}
									<a href={result.source.url} target="_blank" rel="noreferrer" className="text-link mt-1 block w-fit">
										<bdi>{result.source.name}</bdi>
									</a>
								</p>
								{others.map((other, index) => (
									<p key={index} className="mt-4 text-sm text-muted-foreground">
										<span className="text-base font-medium text-foreground">{correct(other.errors[language])}</span> · {speech[other.speech]()}
									</p>
								))}
							</>
						) : (
							<p className="max-w-[22ch] text-xl font-medium leading-snug">{m.languageNoErrors()}</p>
						)}
						<div className="pt-7">
							<p className="font-medium">
								<bdi>{top.name}</bdi>
							</p>
							<p className="text-sm text-muted-foreground">
								<bdi>{formatSize(top.size, locale)}</bdi>
							</p>
							<Link to={`/models?lang=${language}`} className="text-link mt-4 inline-block text-sm font-medium">
								{m.languageSeeModels({ language: name(language, locale) })}
							</Link>
						</div>
					</div>
				)}
			</div>
		</section>
	)
}
