import { useMemo, useState } from 'react'
import { Link } from 'react-router-dom'
import { defaultLanguage, formatSize, ANY_LANGUAGE, modelsFor } from '~/lib/models'
import { m } from '~/paraglide/messages.js'
import { getLocale } from '~/paraglide/runtime.js'

/** The choices offered here; /models has every language. */
const offered = ['en', 'es', 'zh', 'hi', 'pt', 'fr', 'de', 'ja', 'ko', 'it', 'tr', 'pl', 'nl', 'vi', 'he', 'ar', 'ru', 'uk']

const speech = { natural: m.speechNatural, mixed: m.speechMixed, phone: m.speechPhone, read: m.speechRead }

function name(code: string, locale: string) {
	const text = new Intl.DisplayNames([locale], { type: 'language' }).of(code) ?? code
	return text.charAt(0).toLocaleUpperCase(locale) + text.slice(1)
}

export default function LanguageFinder() {
	const locale = getLocale()
	const [language, setLanguage] = useState(() => {
		const own = defaultLanguage(locale)
		return own === ANY_LANGUAGE ? 'en' : own
	})
	const choices = useMemo(() => (offered.includes(language) ? offered : [language, ...offered]), [])
	const { top } = modelsFor(language)
	const [result, ...others] = top?.accuracy?.filter((entry) => language in entry.errors) ?? []
	const whole = (value: number) => new Intl.NumberFormat(locale, { maximumFractionDigits: 0 }).format(Math.max(1, value))

	return (
		<section className="site-container mt-24 lg:mt-28">
			<h2 className="section-title text-center">{m.languageTitle()}</h2>
			<p className="mx-auto mt-4 max-w-[46ch] text-center text-lg text-muted-foreground">{m.languageText()}</p>

			<div className="mt-10 grid items-center gap-12 lg:grid-cols-[1.25fr_1fr] lg:gap-20">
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
								code === language ? 'text-brand-text' : 'text-foreground/35 hover:text-foreground'
							}`}>
							{name(code, code)}
						</button>
					))}
					<Link
						to="/models"
						className="text-[1.5rem] font-medium leading-snug tracking-[-0.02em] underline decoration-foreground/25 decoration-1 underline-offset-8 transition-colors hover:decoration-foreground sm:text-[1.75rem]">
						{m.languageMore()}
					</Link>
				</div>

				{top && (
					<div aria-live="polite" className="flex flex-col rounded-[2rem] bg-muted p-7 sm:p-9">
						{result ? (
							<>
								<p className="text-[clamp(4rem,8vw,5.5rem)] font-semibold leading-[0.9] tracking-[-0.05em]">
									{whole(result.errors[language])}
								</p>
								<p className="mt-4 text-lg font-medium">{result.unit === 'words' ? m.languageErrorsWords() : m.languageErrorsCharacters()}</p>
								<p className="mt-1 text-sm text-muted-foreground">
									{speech[result.speech]()} ·{' '}
									<a href={result.source.url} target="_blank" rel="noreferrer" className="text-link">
										<bdi>{result.source.name}</bdi>
									</a>
								</p>
								{others.map((other, index) => (
									<p key={index} className="mt-4 text-sm text-muted-foreground">
										<span className="text-base font-medium text-foreground">{whole(other.errors[language])}</span> · {speech[other.speech]()}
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
