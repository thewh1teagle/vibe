import { Dialog, DialogOverlay, DialogPortal } from '~/components/ui/dialog'
import { ModifyState } from '~/lib/types'
import SettingsPage from '~/pages/settings/page'

interface SettingsModalProps {
	visible: boolean
	setVisible: ModifyState<boolean>
	scrollTo?: string
}

export default function SettingsModal({ visible, setVisible, scrollTo }: SettingsModalProps) {
	return (
		<Dialog open={visible} onOpenChange={setVisible}>
			<DialogPortal>
				{/* The page is the dialog's content, inside the overlay so a short window can scroll it. */}
				<DialogOverlay className="overflow-y-auto overscroll-contain bg-black/45 backdrop-blur-md dark:bg-black/45">
					<SettingsPage scrollTo={scrollTo} />
				</DialogOverlay>
			</DialogPortal>
		</Dialog>
	)
}
