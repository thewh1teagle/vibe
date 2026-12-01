import { m } from '~/paraglide/messages.js'
import type { AudioDevice, RecordingSourceChoice, ResolvedRecordingSources, StartRecordOutcome } from './audio'
import { finishSummary, startedNotification, warningNotification, type RecordingMessage } from './recording-messages'
import {
	clampLevel,
	type InterruptedRecording,
	type RecorderListeners,
	type RecorderState,
	type RecordFinishEvent,
	type RecordProcessingEvent,
	type RecordStatusEvent,
	type RecordWarningEvent,
	type SourceRole,
	type SourceState,
	type SourceStatus,
} from './recorder'
import type { SavedRecordingFiles } from './recording-save'

/**
 * The recording state of the whole app, outside React so it outlives every page: a recording
 * started from the shortcut on the setup page, or finished after the user opened another
 * transcript, is still stopped, saved and handed over in one place.
 */

export type RecordingPhase = 'idle' | 'starting' | 'recording' | 'saving'
/** Who started it. `external` is a recording this webview found already running (after a reload). */
export type RecordingOrigin = 'button' | 'shortcut' | 'meeting' | 'external'
/** A certain failure of one source; a merely quiet source never gets one. */
export type SourceProblem = 'no_signal' | 'failed'

export interface RecordingSource {
	role: SourceRole
	name: string
	state: SourceState
	problem: SourceProblem | null
}

export interface RecordingSnapshot {
	phase: RecordingPhase
	sessionId: string | null
	origin: RecordingOrigin | null
	sources: RecordingSource[]
	/** The Record panel is on screen, so the compact bar would only repeat it. */
	panelVisible: boolean
}

/** Changes ten times a second, so it has its own subscription and never re-renders a whole page. */
export interface RecordingLevels {
	elapsedMs: number
	/** `Date.now()` when `elapsedMs` was true, so a clock can run between two statuses. */
	at: number
	levels: Partial<Record<SourceRole, number>>
}

/** A finished recording that is now a project on disk, for whoever shows projects. */
export interface SavedRecording extends SavedRecordingFiles {
	recovered: boolean
	/** Bring it in front of the user; false for the second and later recovered recordings. */
	open: boolean
	startedAt: string | null
	durationMs: number
}

export interface StartOptions {
	name?: string | null
	choice?: RecordingSourceChoice
}

interface ToastOptions {
	description?: string
	duration?: number
}

export interface RecordingDeps {
	recorder: {
		start: (devices: AudioDevice[], recordingName: string | null) => Promise<StartRecordOutcome | null>
		stop: () => Promise<void>
		state: () => Promise<RecorderState>
		complete: (sessionId: string) => Promise<void>
		listInterrupted: () => Promise<InterruptedRecording[]>
		recover: (sessionId: string) => Promise<void>
		listen: (listeners: RecorderListeners) => () => void
	}
	/** The devices a recording would use right now: the Record tab's saved choice, resolved. */
	loadSources: (choice?: RecordingSourceChoice) => Promise<ResolvedRecordingSources>
	ensureSystemAudioPermission: () => Promise<boolean>
	keepAwake: { hold: () => void; release: () => void }
	/** Dictation shares the recorder; its sessions are not recordings and are left to it. */
	isDictationActive: () => boolean
	/** Whether the user can see a toast in the main window right now. */
	isWindowVisible: () => Promise<boolean>
	notify: (title: string, body: string) => void
	toast: {
		success: (title: string, options?: ToastOptions) => void
		warning: (title: string, options?: ToastOptions) => void
		error: (title: string, options?: ToastOptions) => void
	}
	deviceFallback: (name: string, fallback: string | null) => void
	/** A failure worth a bug report (the error modal). */
	reportError: (message: string) => void
	saveProject: (finish: RecordFinishEvent) => Promise<SavedRecordingFiles | null>
	/** Where an interrupted session's files are, to name in the message when recovery fails. */
	sessionFolder: (sessionId: string) => Promise<string>
	now?: () => number
}

const IDLE: Omit<RecordingSnapshot, 'panelVisible'> = { phase: 'idle', sessionId: null, origin: null, sources: [] }

function errorText(error: unknown) {
	if (error instanceof Error) return error.message
	if (typeof error === 'object' && error !== null && typeof (error as { message?: unknown }).message === 'string')
		return (error as { message: string }).message
	return String(error)
}

function sameSources(a: RecordingSource[], b: RecordingSource[]) {
	return (
		a.length === b.length &&
		a.every((source, at) => source.role === b[at].role && source.name === b[at].name && source.state === b[at].state && source.problem === b[at].problem)
	)
}

export function createRecordingController(deps: RecordingDeps) {
	const now = deps.now ?? (() => Date.now())
	let snapshot: RecordingSnapshot = { ...IDLE, panelVisible: false }
	let levels: RecordingLevels = { elapsedMs: 0, at: now(), levels: {} }
	const listeners = new Set<() => void>()
	const levelListeners = new Set<() => void>()
	let unlisten: (() => void) | null = null
	let keepAwakeHeld = false
	/** Sessions that already finished: a late status of one must not start the clock again. */
	const finished = new Set<string>()
	const notified = new Set<string>()
	/** Recoveries this controller asked for, each waiting for its `record_finish`. */
	const recovering = new Map<string, (ok: boolean) => void>()
	let recoveryRan = false
	let openedRecovered = false
	let savesInFlight = 0
	let settleWaiters: (() => void)[] = []
	let handler: ((saved: SavedRecording) => void) | null = null
	const undelivered: SavedRecording[] = []

	/** Read through a call: awaits sit between the checks, and the phase moves under them. */
	const phase = (): RecordingPhase => snapshot.phase

	function set(next: Partial<RecordingSnapshot>) {
		snapshot = { ...snapshot, ...next }
		for (const listener of listeners) listener()
		settle()
	}

	function setLevels(next: RecordingLevels) {
		levels = next
		for (const listener of levelListeners) listener()
	}

	function settle() {
		if (snapshot.phase !== 'idle' || savesInFlight > 0 || settleWaiters.length === 0) return
		const waiters = settleWaiters
		settleWaiters = []
		for (const resolve of waiters) resolve()
	}

	function hold() {
		if (keepAwakeHeld) return
		keepAwakeHeld = true
		deps.keepAwake.hold()
	}

	function release() {
		if (!keepAwakeHeld) return
		keepAwakeHeld = false
		deps.keepAwake.release()
	}

	/** Every way a recording ends comes through here, so the keep-awake hold cannot outlive one. */
	function reset() {
		release()
		notified.clear()
		setLevels({ elapsedMs: 0, at: now(), levels: {} })
		set({ ...IDLE })
	}

	function mergeSources(statuses: SourceStatus[]): RecordingSource[] {
		return statuses.map((status) => {
			const known = snapshot.sources.find((source) => source.role === status.role)
			const problem: SourceProblem | null = status.state === 'failed' ? 'failed' : (known?.problem ?? null)
			return { role: status.role, name: status.name || known?.name || '', state: status.state, problem }
		})
	}

	function alert(message: RecordingMessage) {
		deps.notify(message.title, message.body)
		deps.toast.warning(message.title, { description: message.body, duration: 10_000 })
	}

	async function reportStartFailure(origin: RecordingOrigin, message: string) {
		if (origin === 'button') {
			deps.reportError(message)
			return
		}
		deps.toast.error(m.recordingShortcutStartFailed(), { description: message })
		// A toast in a window nobody is looking at says nothing: the shortcut is pressed from other apps.
		const visible = await deps.isWindowVisible().catch(() => false)
		if (!visible) deps.notify(m.recordingShortcutStartFailed(), message)
	}

	async function start(origin: Exclude<RecordingOrigin, 'external'>, options: StartOptions = {}): Promise<boolean> {
		if (snapshot.phase !== 'idle') return false
		if (deps.isDictationActive()) {
			await reportStartFailure(origin, m.recordingAlreadyInProgress())
			return false
		}
		set({ phase: 'starting', origin, sessionId: null, sources: [] })
		try {
			const sources = await deps.loadSources(options.choice)
			if (sources.devices.length === 0) {
				const wantsMic = options.choice?.microphone ?? true
				const wantsSystem = options.choice?.systemAudio ?? true
				if (wantsSystem && !wantsMic && !sources.systemAudioAvailable) throw new Error(m.recordingNoSystemAudio())
				throw new Error(wantsMic && !wantsSystem ? m.noDefaultMicrophone() : m.recordingNoSources())
			}
			if (sources.systemAudio && !(await deps.ensureSystemAudioPermission())) {
				reset()
				return false
			}
			hold()
			const planned: RecordingSource[] = [
				...(sources.microphone ? [{ role: 'mic' as const, name: sources.microphone.name, state: 'no_data' as const, problem: null }] : []),
				...(sources.systemAudio ? [{ role: 'system' as const, name: sources.systemAudio.name, state: 'no_data' as const, problem: null }] : []),
			]
			const outcome = await deps.recorder.start(sources.devices, options.name?.trim() || null)
			// The first status can beat the command's own answer; never step back from what it set.
			if (phase() === 'starting') {
				setLevels({ elapsedMs: 0, at: now(), levels: {} })
				set({ phase: 'recording', sources: snapshot.sources.length > 0 ? snapshot.sources : planned })
			}
			for (const device of sources.missing) deps.deviceFallback(device.name, device.fallback)
			// Unplugged between reading the list and starting: the recorder used the default instead.
			for (const fallback of outcome?.deviceFallbacks ?? []) deps.deviceFallback(fallback.requested, fallback.used)
			if (origin === 'shortcut') {
				const started = startedNotification(planned)
				deps.notify(started.title, started.body)
			}
			void deps.recorder
				.state()
				.then((state) => {
					if (state.state === 'recording' && state.sessionId && phase() === 'recording' && !snapshot.sessionId) set({ sessionId: state.sessionId })
				})
				.catch(() => undefined)
			return true
		} catch (error) {
			console.error('recording failed to start:', error)
			reset()
			await reportStartFailure(origin, errorText(error))
			return false
		}
	}

	/** Safe to call twice, and from the button and the shortcut together: only the first one stops. */
	async function stop(): Promise<void> {
		if (snapshot.phase !== 'recording') return
		set({ phase: 'saving' })
		try {
			await deps.recorder.stop()
		} catch (error) {
			console.error('recording failed to stop:', error)
			// Still recording, so the hold stays and Stop works again.
			if (phase() === 'saving') set({ phase: 'recording' })
			deps.toast.error(m.recordingShortcutStopFailed(), { description: errorText(error) })
		}
	}

	/** For quitting: stop, then wait until the project is on disk. False when the stop failed. */
	async function stopAndSave(): Promise<boolean> {
		await stop()
		if (phase() === 'recording') return false
		if (phase() === 'idle' && savesInFlight === 0) return true
		await new Promise<void>((resolve) => settleWaiters.push(resolve))
		return true
	}

	function onStatus(event: RecordStatusEvent) {
		if (deps.isDictationActive() || recovering.has(event.sessionId) || finished.has(event.sessionId)) return
		if (snapshot.phase === 'saving') return
		const sources = mergeSources(event.sources)
		if (snapshot.phase === 'idle') {
			// Already running when this webview loaded: adopt it, so Stop and the hold exist again.
			hold()
			set({ phase: 'recording', origin: 'external', sessionId: event.sessionId, sources })
		} else if (snapshot.sessionId !== event.sessionId || snapshot.phase === 'starting' || !sameSources(snapshot.sources, sources)) {
			set({ phase: 'recording', sessionId: event.sessionId, sources })
		}
		const next: RecordingLevels['levels'] = {}
		for (const source of event.sources) next[source.role] = clampLevel(source.level)
		setLevels({ elapsedMs: Math.max(0, event.elapsedMs), at: now(), levels: next })
	}

	function onWarning(event: RecordWarningEvent) {
		if (deps.isDictationActive() || recovering.has(event.sessionId) || finished.has(event.sessionId)) return
		const key = `${event.sessionId}:${event.role}:${event.kind}`
		if (notified.has(key)) return
		const others = snapshot.sources.filter((source) => source.role !== event.role && source.problem !== 'failed').map((source) => source.role)
		const message = warningNotification(event, others)
		if (!message) return
		notified.add(key)
		if (event.role && event.kind !== 'disk_full') {
			const problem: SourceProblem = event.kind === 'no_signal' ? 'no_signal' : 'failed'
			set({ sources: snapshot.sources.map((source) => (source.role === event.role ? { ...source, problem } : source)) })
		}
		alert(message)
	}

	function onProcessing(event: RecordProcessingEvent) {
		if (deps.isDictationActive() || recovering.has(event.sessionId)) return
		// Stopped from somewhere else (the floating indicator): this window follows.
		if (snapshot.phase === 'recording' || snapshot.phase === 'starting') set({ phase: 'saving' })
	}

	async function onFinish(event: RecordFinishEvent) {
		if (event.sessionId) finished.add(event.sessionId)
		if (deps.isDictationActive()) return
		const recovered = event.recovered === true
		savesInFlight += 1
		if (!recovered) reset()
		let ok = false
		try {
			if (event.warning) deps.toast.warning(m.recordingRecoveredWarning(), { description: event.warning })
			const files = await deps.saveProject(event)
			if (!files) {
				// Nothing is deleted and `complete_recording` is not called: the audio stays where it is.
				deps.toast.error(m.recordingSaveFailed(), { description: m.recordingSaveFailedInfo({ path: event.path }), duration: 30_000 })
				return
			}
			ok = true
			if (files.usedDefaultFolder)
				deps.toast.warning(m.recordingSavedToDefaultFolder(), { description: m.recordingSavedToDefaultFolderInfo(), duration: 10_000 })
			if (event.sessionId) await deps.recorder.complete(event.sessionId).catch((error) => console.error('complete_recording failed:', error))
			const open = !recovered || !openedRecovered
			if (recovered) openedRecovered = true
			if (!recovered) {
				const summary = finishSummary(event.durationMs, event.sources)
				deps.toast.success(summary.saved.title, { description: summary.saved.body })
				for (const silent of summary.silent) deps.toast.warning(silent.title, { description: silent.body, duration: 15_000 })
			} else if (!open) {
				deps.toast.success(m.recordingRecoveredOther(), { description: files.record.name })
			}
			const saved: SavedRecording = { ...files, recovered, open, startedAt: event.startedAt ?? null, durationMs: event.durationMs ?? 0 }
			if (handler) handler(saved)
			else undelivered.push(saved)
		} catch (error) {
			console.error('saving the finished recording failed:', error)
			deps.toast.error(m.recordingSaveFailed(), { description: m.recordingSaveFailedInfo({ path: event.path }), duration: 30_000 })
		} finally {
			savesInFlight -= 1
			if (event.sessionId) recovering.get(event.sessionId)?.(ok)
			settle()
		}
	}

	function onError(message: string | null) {
		if (deps.isDictationActive()) return
		// A recovery that fails reports like any capture failure; its files are kept, so say where.
		const [pendingRecovery] = recovering.keys()
		if (snapshot.phase === 'idle' && pendingRecovery) {
			void recoveryFailed(pendingRecovery)
			recovering.get(pendingRecovery)?.(false)
			return
		}
		const text = message || m.error()
		reset()
		deps.toast.error(m.error(), { description: text })
		deps.reportError(text)
	}

	async function recoveryFailed(sessionId: string) {
		const path = await deps.sessionFolder(sessionId).catch(() => sessionId)
		deps.toast.error(m.recordingRecoverFailed(), { description: m.recordingRecoverFailedInfo({ path }), duration: 60_000 })
	}

	/**
	 * Once per launch: finish every recording a crash or a forced quit left behind, newest first, so
	 * that one is what the user sees. Nothing is asked and nothing is ever deleted here.
	 */
	async function recoverInterrupted(): Promise<number> {
		if (recoveryRan) return 0
		recoveryRan = true
		let interrupted: InterruptedRecording[]
		try {
			interrupted = await deps.recorder.listInterrupted()
		} catch (error) {
			console.error('could not list interrupted recordings:', error)
			return 0
		}
		const newestFirst = [...interrupted].sort((a, b) => b.startedAt.localeCompare(a.startedAt))
		for (const recording of newestFirst) {
			const done = new Promise<boolean>((resolve) => recovering.set(recording.sessionId, resolve))
			try {
				await deps.recorder.recover(recording.sessionId)
				await done
			} catch (error) {
				console.error('recovering a recording failed:', recording.sessionId, error)
				await recoveryFailed(recording.sessionId)
			} finally {
				recovering.delete(recording.sessionId)
			}
		}
		return interrupted.length
	}

	function adopt(state: RecorderState) {
		if (deps.isDictationActive() || snapshot.phase !== 'idle' || state.state === 'idle') return
		if (state.sessionId && finished.has(state.sessionId)) return
		hold()
		const startedAt = state.startedAt ? new Date(state.startedAt).getTime() : Number.NaN
		setLevels({ elapsedMs: Number.isNaN(startedAt) ? 0 : Math.max(0, now() - startedAt), at: now(), levels: {} })
		set({
			phase: state.state === 'recording' ? 'recording' : 'saving',
			origin: 'external',
			sessionId: state.sessionId ?? null,
			sources: mergeSources(state.sources ?? []),
		})
	}

	return {
		getSnapshot: () => snapshot,
		getLevels: () => levels,
		subscribe(listener: () => void) {
			listeners.add(listener)
			return () => void listeners.delete(listener)
		},
		subscribeLevels(listener: () => void) {
			levelListeners.add(listener)
			return () => void levelListeners.delete(listener)
		},
		/** Start listening and pick up a recording that is already running. Pairs with `dispose`. */
		init() {
			if (unlisten) return
			unlisten = deps.recorder.listen({ onStatus, onWarning, onProcessing, onFinish: (event) => void onFinish(event), onError })
			void deps.recorder
				.state()
				.then(adopt)
				.catch(() => undefined)
		},
		dispose() {
			unlisten?.()
			unlisten = null
			release()
		},
		start,
		stop,
		stopAndSave,
		recoverInterrupted,
		setPanelVisible(visible: boolean) {
			if (snapshot.panelVisible !== visible) set({ panelVisible: visible })
		},
		/** Whoever shows projects takes the saved recordings; ones saved before it existed come first. */
		setSavedHandler(next: ((saved: SavedRecording) => void) | null) {
			handler = next
			if (!next) return
			for (const saved of undelivered.splice(0)) next(saved)
		},
	}
}

export type RecordingController = ReturnType<typeof createRecordingController>

export function isLive(phase: RecordingPhase) {
	return phase === 'recording' || phase === 'saving' || phase === 'starting'
}
