import { useEffect } from 'react'
import { getTextDirection } from '~/paraglide/runtime.js'
import { useSettingsMenu } from '~/lib/settings-menu'
import { useTray } from '~/lib/tray'
import { Route, Routes, useLocation } from 'react-router-dom'
import UpdateProgress from '~/components/updater-progress'
import '~/globals.css'
import SetupPage from '~/pages/setup/page'
import MainPage from '~/pages/main/page'
import { ErrorModalProvider } from './providers/error-modal'
import { UpdaterProvider } from './providers/updater'
import { PreferenceProvider } from './providers/preference'
import { usePreferenceProvider } from './providers/preference'
import { ErrorBoundary } from 'react-error-boundary'
import { BoundaryFallback } from './components/boundary-fallback'
import ErrorModalWithContext from './components/error-modal-with-context'
import HandoffTranscriptSaver from './components/handoff-transcript-saver'
import { FilesProvider } from './providers/files-provider'
import { HotkeyProvider } from './providers/hotkey'
import { RecordingProvider } from './providers/recording'
import { RecordingShortcutProvider } from './providers/recording-shortcut'
import EngineMissingDialog from './components/engine-missing-dialog'
import LaunchNotices from './components/launch-notices'
import RecordingBar from './components/recording-bar'
import { ToastProvider } from './providers/toast'
import { Toaster } from '~/components/ui/sonner'
import { TooltipProvider } from '~/components/ui/tooltip'
import { DirectionProvider } from '~/components/ui/direction'
import { setMeetingDetectionEnabled } from '~/lib/meeting-prompt'

export default function App() {
	return (
		<PreferenceProvider>
			<AppContent />
		</PreferenceProvider>
	)
}

function AppContent() {
	const { displayLanguage, closeToTray, meetingDetectionEnabled } = usePreferenceProvider()
	const dir = getTextDirection(displayLanguage)
	useTray(closeToTray, displayLanguage)
	// Only the main page can show the settings; first-run setup cannot.
	useSettingsMenu(useLocation().pathname === '/', displayLanguage)

	useEffect(() => {
		document.body.dir = dir
		// Screen readers, hyphenation, CJK glyphs and letter case all follow this, not the text.
		document.documentElement.lang = displayLanguage
	}, [dir, displayLanguage])

	useEffect(() => {
		setMeetingDetectionEnabled(meetingDetectionEnabled).catch((error) => console.error('Failed to sync meeting detection:', error))
	}, [meetingDetectionEnabled])

	return (
		<DirectionProvider dir={dir}>
			<ErrorBoundary FallbackComponent={BoundaryFallback}>
				<ErrorModalProvider>
					<UpdaterProvider>
						<TooltipProvider>
							<ToastProvider>
								<HotkeyProvider>
									{/* Above the routes: a recording outlives the page it was started from. */}
									<RecordingProvider>
										<RecordingShortcutProvider>
											<ErrorModalWithContext />
											<EngineMissingDialog />
											<LaunchNotices />
											<UpdateProgress />
											{/* Phone transcriptions arrive while the user is elsewhere, so this must outlive any page. */}
											<HandoffTranscriptSaver />
											<FilesProvider>
												<Routes>
													<Route path="/" element={<MainPage />} />
													<Route path="/setup" element={<SetupPage />} />
												</Routes>
											</FilesProvider>
											<RecordingBar />
											<Toaster position="bottom-right" />
										</RecordingShortcutProvider>
									</RecordingProvider>
								</HotkeyProvider>
							</ToastProvider>
						</TooltipProvider>
					</UpdaterProvider>
				</ErrorModalProvider>
			</ErrorBoundary>
		</DirectionProvider>
	)
}
