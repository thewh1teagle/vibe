import { Plus, Trash2 } from 'lucide-react'
import { useRef, useState, type FormEvent } from 'react'
import { m } from '~/paraglide/messages.js'
import { Input } from '~/components/ui/input'
import { dictionaryKey, type DictionaryEntry } from '~/lib/dictionary'
import { IconAction, SettingsGroup, type SettingsViewModel } from './shared'

const rowClass = 'grid grid-cols-[1fr_1fr_2.25rem] items-center gap-2 px-3'
const fieldClass = 'h-9 rounded-lg px-2.5'

/** One side of a saved entry. Saves on Enter or when left; Esc, or leaving it empty, keeps the old text. */
function EntryField({ label, value, onSave }: { label: string; value: string; onSave: (value: string) => void }) {
	const [draft, setDraft] = useState<string | null>(null)

	function finish() {
		const next = draft?.trim()
		if (next && next !== value) onSave(next)
		setDraft(null)
	}

	return (
		<Input
			dir="auto"
			aria-label={label}
			value={draft ?? value}
			data-own-escape={draft === null ? undefined : ''}
			spellCheck={false}
			onChange={(event) => setDraft(event.target.value)}
			onBlur={finish}
			onKeyDown={(event) => {
				if (event.nativeEvent.isComposing) return
				if (event.key === 'Enter') finish()
				if (event.key === 'Escape') setDraft(null)
			}}
			className={`${fieldClass} border-transparent bg-transparent shadow-none hover:bg-muted/40`}
		/>
	)
}

/** The words to replace in new transcripts and dictation, the newest on top. */
export function DictionarySection({ vm }: { vm: SettingsViewModel }) {
	const { dictionary, setDictionary } = vm.preference
	const [from, setFrom] = useState('')
	const [to, setTo] = useState('')
	const fromRef = useRef<HTMLInputElement>(null)
	const key = dictionaryKey(from)
	const ready = key !== '' && to.trim() !== ''

	function add(event: FormEvent) {
		event.preventDefault()
		if (!ready) return
		// The same words again replace the earlier entry: only one of the two could ever apply.
		setDictionary([{ from: from.trim(), to: to.trim() }, ...dictionary.filter((entry) => dictionaryKey(entry.from) !== key)])
		setFrom('')
		setTo('')
		fromRef.current?.focus()
	}

	function save(index: number, entry: DictionaryEntry) {
		const words = dictionaryKey(entry.from)
		if (!words) return
		// As in `add`: an entry changed to the words of another one takes its place.
		setDictionary(dictionary.flatMap((other, at) => (at === index ? [entry] : dictionaryKey(other.from) === words ? [] : [other])))
	}

	// An empty field follows the app's direction, for its placeholder; text follows its own.
	return (
		<SettingsGroup description={m.dictionaryNote()}>
			<form onSubmit={add} className={`${rowClass} py-3`}>
				<Input
					ref={fromRef}
					dir={from ? 'auto' : undefined}
					aria-label={m.dictionaryFrom()}
					placeholder={m.dictionaryFrom()}
					value={from}
					spellCheck={false}
					onChange={(event) => setFrom(event.target.value)}
					className={fieldClass}
				/>
				<Input
					dir={to ? 'auto' : undefined}
					aria-label={m.dictionaryTo()}
					placeholder={m.dictionaryTo()}
					value={to}
					spellCheck={false}
					onChange={(event) => setTo(event.target.value)}
					className={fieldClass}
				/>
				<IconAction type="submit" label={m.dictionaryAdd()} icon={<Plus className="h-4 w-4" />} disabled={!ready} />
			</form>
			{dictionary.map((entry, index) => (
				<div key={index} className={`${rowClass} py-1.5`}>
					<EntryField label={m.dictionaryFrom()} value={entry.from} onSave={(value) => save(index, { ...entry, from: value })} />
					<EntryField label={m.dictionaryTo()} value={entry.to} onSave={(value) => save(index, { ...entry, to: value })} />
					<IconAction
						label={m.delete()}
						icon={<Trash2 className="h-4 w-4" />}
						onClick={() => setDictionary(dictionary.filter((_, at) => at !== index))}
					/>
				</div>
			))}
		</SettingsGroup>
	)
}
