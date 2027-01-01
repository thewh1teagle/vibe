import { APP_SHORTCUTS, type AppShortcut } from '~/lib/app-shortcut'
import { shortcutKeyLabels } from './shortcut-recorder'

/** The keys of a shortcut, for the end of a tooltip. Key combinations are read left-to-right in every locale. */
export function ShortcutHint({ name }: { name: AppShortcut }) {
	return (
		<>
			{' '}
			<span dir="ltr" className="whitespace-nowrap opacity-75">
				{shortcutKeyLabels(`CmdOrCtrl+${APP_SHORTCUTS[name].key.toUpperCase()}`).join(' ')}
			</span>
		</>
	)
}
