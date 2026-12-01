import { BrowserRouter } from 'react-router-dom'
import App from './app'
import DictationIndicatorWindow from './windows/dictation-indicator-window'
import MeetingPromptWindow from './windows/meeting-prompt-window'
import RecordingIndicatorWindow from './windows/recording-indicator-window'

export default function Root() {
	const windowName = new URLSearchParams(window.location.search).get('window')

	if (windowName === 'dictation-indicator') return <DictationIndicatorWindow />
	if (windowName === 'meeting-prompt') return <MeetingPromptWindow />
	if (windowName === 'recording-indicator') return <RecordingIndicatorWindow />

	return (
		<BrowserRouter>
			<App />
		</BrowserRouter>
	)
}
