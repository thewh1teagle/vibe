import { m } from '~/paraglide/messages.js'
import type { AudioDevice, RecordingSourceChoice, ResolvedRecordingSources, StartRecordOutcome } from './audio'
import type { DictationSession } from './dictation-session'
import {
	finishSummary,
	processingWarning,
	sourcesWereKept,
	startedNotification,
	warningNotification,
	type FinishNotice,
	type RecordingMessage,
} from './recording-messages'
import {
	clampLevel,
	type InterruptedRecording,
	type RecorderListeners,
	type RecorderState,
	type RecorderSubscription,
	type RecordErrorEvent,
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
	/** Nothing is being recorded although the phase is `recording`. As the recorder last said it. */
	paused: boolean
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
		pause: () => Promise<RecorderState>
		resume: () => Promise<RecorderState>
		state: () => Promise<RecorderState>
		complete: (sessionId: string) => Promise<void>
		listInterrupted: () => Promise<InterruptedRecording[]>
		recover: (sessionId: string) => Promise<void>
		listen: (listeners: RecorderListeners) => RecorderSubscription
	}
	/** The devices a recording would use right now: the Record tab's saved choice, resolved. */
	loadSources: (choice?: RecordingSourceChoice) => Promise<ResolvedRecordingSources>
	ensureSystemAudioPermission: () => Promise<boolean>
	keepAwake: { hold: () => void; release: () => void }
	/** Dictation shares the recorder; the sessions it owns are not recordings and are left to it. */
	dictation: DictationSession
	/**
	 * Sessions whose raw captures were left in their folder on purpose (a failed merge). They are
	 * saved as projects already, so the launch recovery must not pick them up again. Persisted.
	 */
	keptSessions: { list: () => string[]; set: (sessionIds: string[]) => void }
	/** Whether the user can see a toast in the main window right now. */
	isWindowVisible: () => Promise<boolean>
	notify: (title: string, body: string) => void
	toast: {
		success: (title: string, options?: ToastOptions) => void
		info: (title: string, options?: ToastOptions) => void
		warning: (title: string, options?: ToastOptions) => void
		error: (title: string, options?: ToastOptions) => void
	}
	deviceFallback: (name: string, fallback: string | null) => void
	/** Warns about every device the recorder itself replaced while starting. */
	startFallbacks: (outcome: StartRecordOutcome | null | undefined) => void
	/** A failure worth a bug report (the error modal). */
	reportError: (message: string) => void
	saveProject: (finish: RecordFinishEvent) => Promise<SavedRecordingFiles | null>
	/** Where an interrupted session's files are, to name in the message when recovery fails. */
	sessionFolder: (sessionId: string) => Promise<string>
	now?: () => number
}

/** How often the recorder is asked whether it is still working on the recording being saved. */
export const SAVING_WATCHDOG_MS = 3000

const IDLE: Omit<RecordingSnapshot, 'panelVisible'> = { phase: 'idle', sessionId: null, origin: null, sources: [], paused: false }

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
	/** Sessions whose `record_finish` is being (or was) saved: a second one must not save it twice. */
	const handled = new Set<string>()
	let watchdog: ReturnType<typeof setInterval> | null = null
	let idleLooks = 0
	/** How the live recording ended, for `stopAndSave`: true only once its project is on disk. */
	let liveOutcome: boolean | null = null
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
		syncWatchdog()
		for (const listener of listeners) listener()
		settle()
	}

	/**
	 * Whether an event belongs to a dictation capture. A session dictation claimed is its own for
	 * good. Before it knows its id (between its key-down and its start), an id nobody here knows is
	 * taken for it only while nothing of ours is live: a recording in progress keeps its events.
	 */
	function isDictation(sessionId: string | null | undefined) {
		if (sessionId) {
			if (deps.dictation.owns(sessionId)) return true
			if (sessionId === snapshot.sessionId || recovering.has(sessionId)) return false
		}
		const unclaimed = sessionId ? deps.dictation.isPending() : deps.dictation.isActive()
		return unclaimed && snapshot.phase === 'idle'
	}

	/** Whether an event is about the recording this controller shows, not some other session. */
	function isCurrent(sessionId: string | null | undefined) {
		return snapshot.phase !== 'idle' && (!sessionId || !snapshot.sessionId || sessionId === snapshot.sessionId)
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
		if (deps.dictation.isActive()) {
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
			// Unplugged between reading the list and starting, or a default microphone that did not open.
			deps.startFallbacks(outcome)
			if (origin === 'shortcut') {
				const used = (role: SourceRole) => outcome?.deviceFallbacks.find((fallback) => fallback.isInput === (role === 'mic'))?.used
				const started = startedNotification(planned.map((source) => ({ ...source, name: used(source.role) ?? source.name })))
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

	/** The answer and every status say whether it is paused; nothing is assumed in between. */
	async function setPaused(paused: boolean): Promise<void> {
		if (snapshot.phase !== 'recording') return
		const sessionId = snapshot.sessionId
		try {
			const state = await (paused ? deps.recorder.pause() : deps.recorder.resume())
			if (phase() !== 'recording' || state.state !== 'recording') return
			if (sessionId !== snapshot.sessionId || (sessionId && state.sessionId !== sessionId)) return
			if (state.elapsedMs !== undefined) setLevels({ elapsedMs: state.elapsedMs, at: now(), levels: {} })
			set({ paused: state.paused === true })
		} catch (error) {
			console.error('recording failed to pause or resume:', error)
			deps.toast.error(paused ? m.recordingPauseFailed() : m.recordingResumeFailed(), { description: errorText(error) })
		}
	}

	/**
	 * For quitting: stop, then wait until the project is on disk. False when there is nothing to stop,
	 * the stop failed, or the project could not be saved: the app must stay open then.
	 */
	async function stopAndSave(): Promise<boolean> {
		if (phase() !== 'recording' && phase() !== 'saving') return false
		liveOutcome = null
		await stop()
		if (phase() === 'recording') return false
		if (phase() !== 'idle' || savesInFlight > 0) await new Promise<void>((resolve) => settleWaiters.push(resolve))
		return liveOutcome === true
	}

	function syncWatchdog() {
		if (snapshot.phase === 'saving') {
			if (watchdog !== null) return
			idleLooks = 0
			watchdog = setInterval(() => void checkSaving(), SAVING_WATCHDOG_MS)
		} else if (watchdog !== null) {
			clearInterval(watchdog)
			watchdog = null
		}
	}

	/** "Saving…" must end: if the recorder went idle and its last event never arrived, stop waiting. */
	async function checkSaving() {
		const sessionId = snapshot.sessionId
		let state: RecorderState
		try {
			state = await deps.recorder.state()
		} catch {
			return
		}
		if (phase() !== 'saving' || snapshot.sessionId !== sessionId) return
		const gone = state.state === 'idle' || (sessionId !== null && state.sessionId != null && state.sessionId !== sessionId)
		if (!gone) {
			idleLooks = 0
			return
		}
		// The recorder is idle just before its last event goes out: a second look gives it time to land.
		idleLooks += 1
		if (idleLooks < 2) return
		console.error('the recorder went idle without record_finish for', sessionId)
		liveOutcome = false
		if (sessionId) finished.add(sessionId)
		reset()
		const path = sessionId ? await deps.sessionFolder(sessionId).catch(() => sessionId) : null
		deps.toast.error(m.recordingSaveFailed(), { description: path ? m.recordingSaveFailedInfo({ path }) : undefined, duration: 30_000 })
		// The audio is safe on disk; finishing it again is what the launch recovery would do.
		if (sessionId && !handled.has(sessionId)) void recoverSession(sessionId)
	}

	function onStatus(event: RecordStatusEvent) {
		if (isDictation(event.sessionId) || recovering.has(event.sessionId) || finished.has(event.sessionId)) return
		if (snapshot.phase === 'saving') return
		const sources = mergeSources(event.sources)
		const paused = event.paused === true
		if (snapshot.phase === 'idle') {
			// Already running when this webview loaded: adopt it, so Stop and the hold exist again.
			hold()
			set({ phase: 'recording', origin: 'external', sessionId: event.sessionId, sources, paused })
		} else if (
			snapshot.sessionId !== event.sessionId ||
			snapshot.phase === 'starting' ||
			snapshot.paused !== paused ||
			!sameSources(snapshot.sources, sources)
		) {
			set({ phase: 'recording', sessionId: event.sessionId, sources, paused })
		}
		const next: RecordingLevels['levels'] = {}
		for (const source of event.sources) next[source.role] = clampLevel(source.level)
		setLevels({ elapsedMs: Math.max(0, event.elapsedMs), at: now(), levels: next })
	}

	function onWarning(event: RecordWarningEvent) {
		if (isDictation(event.sessionId) || recovering.has(event.sessionId) || finished.has(event.sessionId)) return
		const key = `${event.sessionId}:${event.role}:${event.kind}`
		if (notified.has(key)) return
		// Only a source with nothing wrong is "still recording": not a failed one, not a silent microphone,
		// and none while paused.
		const others = (snapshot.paused ? [] : snapshot.sources)
			.filter((source) => source.role !== event.role && source.problem === null && source.state !== 'failed')
			.map((source) => source.role)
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
		if (isDictation(event.sessionId) || recovering.has(event.sessionId) || finished.has(event.sessionId) || !isCurrent(event.sessionId)) return
		// Stopped from somewhere else (the floating indicator): this window follows.
		if (snapshot.phase === 'recording' || snapshot.phase === 'starting') set({ phase: 'saving' })
	}

	function showNotices(notices: FinishNotice[]) {
		for (const notice of notices) {
			if (notice.level === 'info') deps.toast.info(notice.title, { description: notice.body, duration: 5000 })
			else deps.toast.warning(notice.title, { description: notice.body, duration: 15_000 })
		}
	}

	async function onFinish(event: RecordFinishEvent) {
		const recovered = event.recovered === true
		const sessionId = event.sessionId || null
		// A recovered recording is never a dictation, whatever dictation is doing right now.
		if (!recovered && isDictation(sessionId)) {
			if (sessionId) finished.add(sessionId)
			return
		}
		if (sessionId) {
			if (handled.has(sessionId)) return
			handled.add(sessionId)
			finished.add(sessionId)
		}
		const live = !recovered && isCurrent(sessionId)
		savesInFlight += 1
		if (live) reset()
		let ok = false
		try {
			// The raw captures are the only copy of the source that is not in the file: keep them.
			const kept = sourcesWereKept(event)
			const warning = processingWarning(event.warning)
			if (warning) deps.toast.warning(m.recordingRecoveredWarning(), { description: warning, ...(kept ? { duration: 60_000 } : {}) })
			const files = await deps.saveProject(event)
			if (!files) {
				// Nothing is deleted and `complete_recording` is not called: the audio stays where it is.
				if (sessionId) handled.delete(sessionId)
				deps.toast.error(m.recordingSaveFailed(), { description: m.recordingSaveFailedInfo({ path: event.path }), duration: 30_000 })
				return
			}
			ok = true
			if (files.usedDefaultFolder)
				deps.toast.warning(m.recordingSavedToDefaultFolder(), { description: m.recordingSavedToDefaultFolderInfo(), duration: 10_000 })
			if (sessionId && kept) {
				// `complete_recording` removes the whole folder. The session stays unsaved for the recorder,
				// so it is remembered here, or every launch would recover it into one more project.
				deps.keptSessions.set([...new Set([...deps.keptSessions.list(), sessionId])])
			} else if (sessionId) {
				await deps.recorder.complete(sessionId).catch((error) => console.error('complete_recording failed:', error))
			}
			const open = !recovered || !openedRecovered
			if (recovered) openedRecovered = true
			const summary = finishSummary(event.durationMs, event.sources)
			if (!recovered) {
				// A silent recording gets its one message instead of a cheerful "saved".
				if (!summary.allSilent) deps.toast.success(summary.saved.title, { description: summary.saved.body })
				showNotices(summary.notices)
			} else {
				if (!open) deps.toast.success(m.recordingRecoveredOther(), { description: files.record.name })
				if (summary.allSilent) showNotices(summary.notices)
			}
			const saved: SavedRecording = { ...files, recovered, open, startedAt: event.startedAt ?? null, durationMs: event.durationMs ?? 0 }
			if (handler) handler(saved)
			else undelivered.push(saved)
		} catch (error) {
			console.error('saving the finished recording failed:', error)
			if (sessionId && !ok) handled.delete(sessionId)
			deps.toast.error(m.recordingSaveFailed(), { description: m.recordingSaveFailedInfo({ path: event.path }), duration: 30_000 })
		} finally {
			savesInFlight -= 1
			if (live) liveOutcome = ok
			if (sessionId) recovering.get(sessionId)?.(ok)
			settle()
		}
	}

	function onError(event: RecordErrorEvent) {
		const { sessionId } = event
		if (isDictation(sessionId)) return
		// A recovery that fails reports like any capture failure; its files are kept, so say where.
		// It ends that recovery only: a recording that is live meanwhile is not touched.
		const [oldest] = recovering.keys()
		const recovery = sessionId ? (recovering.has(sessionId) ? sessionId : null) : snapshot.phase === 'idle' ? (oldest ?? null) : null
		if (recovery) {
			void recoveryFailed(recovery)
			recovering.get(recovery)?.(false)
			return
		}
		const text = event.message || m.error()
		if (snapshot.phase !== 'idle' && !isCurrent(sessionId)) {
			// Some other session's failure: say it, and leave the recording on screen alone.
			deps.toast.error(m.error(), { description: text })
			return
		}
		if (sessionId) finished.add(sessionId)
		liveOutcome = false
		reset()
		// A finish that failed with the captures still on disk (a full disk, a broken ffmpeg) is
		// not a bug to report: say that the audio is safe and where. It is recovered at next launch.
		if (sessionId && /captured audio is kept in/i.test(text)) {
			void keptAfterFailure(sessionId, /No space left on device|os error (28|112)\b/.test(text))
			return
		}
		deps.toast.error(m.error(), { description: text })
		deps.reportError(text)
	}

	async function keptAfterFailure(sessionId: string, diskFull: boolean) {
		const path = await deps.sessionFolder(sessionId).catch(() => sessionId)
		deps.toast.error(diskFull ? m.recordingWarnDiskFullTitle() : m.recordingSaveFailed(), {
			description: m.recordingSaveFailedInfo({ path }),
			duration: 60_000,
		})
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
		// Kept on purpose after a failed merge and saved already: never again. Forget the ones whose
		// folder is gone, so the list cannot grow for ever.
		const kept = deps.keptSessions.list()
		const stillKept = kept.filter((id) => interrupted.some((recording) => recording.sessionId === id))
		if (stillKept.length !== kept.length) deps.keptSessions.set(stillKept)
		const pending = interrupted.filter((recording) => !stillKept.includes(recording.sessionId))
		const newestFirst = [...pending].sort((a, b) => b.startedAt.localeCompare(a.startedAt))
		for (const recording of newestFirst) await recoverSession(recording.sessionId)
		return pending.length
	}

	/** Finish one session an earlier run (or a lost `record_finish`) left behind. Resolves when it is saved or has failed. */
	async function recoverSession(sessionId: string): Promise<boolean> {
		const done = new Promise<boolean>((resolve) => recovering.set(sessionId, resolve))
		try {
			await deps.recorder.recover(sessionId)
			return await done
		} catch (error) {
			console.error('recovering a recording failed:', sessionId, error)
			await recoveryFailed(sessionId)
			return false
		} finally {
			recovering.delete(sessionId)
		}
	}

	function adopt(state: RecorderState) {
		if (snapshot.phase !== 'idle' || state.state === 'idle' || isDictation(state.sessionId)) return
		if (state.sessionId && finished.has(state.sessionId)) return
		hold()
		const startedAt = state.startedAt ? new Date(state.startedAt).getTime() : Number.NaN
		const sinceStart = Number.isNaN(startedAt) ? 0 : Math.max(0, now() - startedAt)
		setLevels({ elapsedMs: state.elapsedMs ?? sinceStart, at: now(), levels: {} })
		set({
			phase: state.state === 'recording' ? 'recording' : 'saving',
			origin: 'external',
			sessionId: state.sessionId ?? null,
			sources: mergeSources(state.sources ?? []),
			paused: state.paused === true,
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
			const subscription = deps.recorder.listen({ onStatus, onWarning, onProcessing, onFinish: (event) => void onFinish(event), onError })
			unlisten = subscription
			// Only once the listeners exist: a `record_finish` between the read and the registration
			// would otherwise be lost, and the adopted recording would be "saving" with nothing to end it.
			void (subscription.ready ?? Promise.resolve())
				.then(() => deps.recorder.state())
				.then((state) => {
					if (unlisten === subscription) adopt(state)
				})
				.catch(() => undefined)
		},
		dispose() {
			unlisten?.()
			unlisten = null
			if (watchdog !== null) clearInterval(watchdog)
			watchdog = null
			release()
		},
		start,
		stop,
		setPaused,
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
