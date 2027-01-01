import { useVirtualizer } from '@tanstack/react-virtual'
import { invoke } from '@tauri-apps/api/core'
import * as pathApi from '@tauri-apps/api/path'
import * as dialog from '@tauri-apps/plugin-dialog'
import * as fs from '@tauri-apps/plugin-fs'
import { Download, MoreHorizontal, Plus, Search, Settings, Smartphone } from 'lucide-react'
import { useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react'
import { m } from '~/paraglide/messages.js'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from '~/components/ui/dropdown-menu'
import { Tooltip, TooltipContent, TooltipTrigger } from '~/components/ui/tooltip'
import { ShortcutHint } from '~/components/shortcut-hint'
import { ariaShortcut } from '~/lib/app-shortcut'
import { cn } from '~/lib/style'
import {
	deleteTranscript,
	listTranscripts,
	readTranscript,
	resolveProjectAudio,
	TRANSCRIPTS_CHANGED_EVENT,
	type TranscriptEntry,
} from '~/lib/transcripts-store'

import { openSettingsSection } from '~/lib/app'
import { TOGGLE_SIDEBAR_EVENT } from '~/components/layout'
import { getLocale, getTextDirection } from '~/paraglide/runtime.js'
import { UpdaterContext } from '~/providers/updater'
import { Spinner } from '~/components/ui/spinner'
import { useSession } from '../session'
import { isPreparing, stageLabel } from './preparing-state'
import RetranscribeDialog from './retranscribe-dialog'
import { timeLeftLabel } from '../hooks/use-time-left'
import type { Job } from '../hooks/use-transcribe-queue'

/** Resize bounds: never narrower than the rows need, never much wider than the default. */
const DEFAULT_WIDTH = 288
const MIN_WIDTH = 248
const MAX_WIDTH = 380
/**
 * Closing is a separate gesture from resizing: the panel stops following the pointer at MIN_WIDTH,
 * and only collapses once the pointer is dragged this close to the window edge — far enough past
 * the minimum that it can't happen by accident.
 */
const CLOSE_EDGE = 56
/** A recent row is two lines of text plus its padding; the virtualizer measures the real height after mount. */
const ROW_HEIGHT = 52
const WIDTH_STORAGE_KEY = 'vibe_sidebar_width'

function clampWidth(width: number) {
	return Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, width))
}

/** Pointer-drag resize on the sidebar's trailing edge; the width survives a reload. */
function useResizableWidth() {
	const [width, setWidth] = useState(() => {
		try {
			const stored = Number(window.localStorage.getItem(WIDTH_STORAGE_KEY))
			return Number.isFinite(stored) && stored > 0 ? clampWidth(stored) : DEFAULT_WIDTH
		} catch {
			return DEFAULT_WIDTH
		}
	})
	const [dragging, setDragging] = useState(false)
	const start = useRef({ x: 0, width: DEFAULT_WIDTH })
	// Tracks the un-clamped width so we can tell "dragged well past the minimum" from "at the minimum".
	const raw = useRef(width)
	// The collapse fires mid-drag; this keeps a stray move event from toggling it straight back open.
	const collapsed = useRef(false)

	function persist(value: number) {
		try {
			window.localStorage.setItem(WIDTH_STORAGE_KEY, String(value))
		} catch {
			/* private mode — the width still holds for this session */
		}
	}

	function onPointerDown(event: React.PointerEvent<HTMLDivElement>) {
		if (event.button !== 0) return
		event.preventDefault()
		event.currentTarget.setPointerCapture(event.pointerId)
		start.current = { x: event.clientX, width }
		raw.current = width
		collapsed.current = false
		setDragging(true)
	}

	function onPointerMove(event: React.PointerEvent<HTMLDivElement>) {
		if (!dragging || collapsed.current) return
		// The panel is always docked to the window's left edge, so dragging right always widens it.
		raw.current = start.current.width + (event.clientX - start.current.x)
		// The panel stops moving at MIN_WIDTH; only a pointer dragged to the very window edge closes it.
		if (event.clientX < CLOSE_EDGE) {
			collapsed.current = true
			setDragging(false)
			if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId)
			// The width we reopen at stays untouched.
			window.dispatchEvent(new CustomEvent(TOGGLE_SIDEBAR_EVENT))
			return
		}
		setWidth(clampWidth(raw.current))
	}

	function endDrag(event: React.PointerEvent<HTMLDivElement>) {
		if (!dragging) return
		if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId)
		setDragging(false)
		persist(clampWidth(raw.current))
	}

	function onDoubleClick() {
		setWidth(DEFAULT_WIDTH)
		raw.current = DEFAULT_WIDTH
		persist(DEFAULT_WIDTH)
	}

	// While dragging, the whole window should show the resize cursor and stop selecting text.
	useEffect(() => {
		if (!dragging) return
		const previousCursor = document.body.style.cursor
		const previousSelect = document.body.style.userSelect
		document.body.style.cursor = 'col-resize'
		document.body.style.userSelect = 'none'
		return () => {
			document.body.style.cursor = previousCursor
			document.body.style.userSelect = previousSelect
		}
	}, [dragging])

	return { width, dragging, handleProps: { onPointerDown, onPointerMove, onPointerUp: endDrag, onPointerCancel: endDrag, onDoubleClick } }
}

/** "just now" / "14m ago" / "3h ago" / "2d ago" / "Aug 19" / "Aug 19, 2024" */
function relativeDate(date: Date) {
	const time = date.getTime()
	if (!time) return ''
	const minutes = Math.floor((Date.now() - time) / 60_000)
	if (minutes < 1) return m.justNow()
	if (minutes < 60) return m.minutesAgo({ minutes: String(minutes) })
	const hours = Math.floor(minutes / 60)
	if (hours < 24) return m.hoursAgo({ hours: String(hours) })
	const days = Math.floor(hours / 24)
	if (days < 7) return m.daysAgo({ days: String(days) })
	const sameYear = date.getFullYear() === new Date().getFullYear()
	return date.toLocaleDateString(getLocale(), { month: 'short', day: 'numeric', ...(sameYear ? {} : { year: 'numeric' }) })
}

interface RowMenuState {
	/** media to re-transcribe: the original file, else the project folder's copy; null when neither */
	sourcePath: string | null
	sourceExists: boolean
}

function RecentRow({
	entry,
	active,
	onOpen,
	onDeleted,
	onRenamed,
}: {
	entry: TranscriptEntry
	active: boolean
	onOpen: () => void
	onDeleted: () => void
	onRenamed: () => void
}) {
	const { queue } = useSession()
	const [menu, setMenu] = useState<RowMenuState>({ sourcePath: null, sourceExists: false })
	const [renaming, setRenaming] = useState(false)
	const [retranscribing, setRetranscribing] = useState(false)
	const [draftName, setDraftName] = useState(entry.name)

	// The list is built from names only, so the media is located lazily — the first time the row's
	// menu opens — to decide whether "Re-transcribe" can do anything. The original file wins; the
	// project folder's copy keeps re-transcribing possible once the original is gone.
	const loadSource = useCallback(async () => {
		const record = await readTranscript(entry.path)
		if (!record) {
			setMenu({ sourcePath: null, sourceExists: false })
			return
		}
		let sourceExists = false
		try {
			sourceExists = !!record.sourcePath && (await fs.exists(record.sourcePath))
		} catch (error) {
			console.warn('failed to check source file:', error)
		}
		if (sourceExists) {
			setMenu({ sourcePath: record.sourcePath, sourceExists: true })
			return
		}
		const copy = await resolveProjectAudio(entry.path, record)
		setMenu({ sourcePath: copy ?? (record.sourcePath || null), sourceExists: !!copy })
	}, [entry.path])

	async function reveal() {
		try {
			await invoke('open_path', { path: await pathApi.dirname(entry.path) })
		} catch (error) {
			console.warn('failed to reveal transcript:', error)
		}
	}

	async function remove() {
		const confirmed = await dialog.ask(m.deleteTranscriptBody({ name: entry.name }), {
			title: m.deleteTranscript(),
			kind: 'warning',
		})
		if (!confirmed) return
		await deleteTranscript(entry.path)
		onDeleted()
	}

	function retranscribe() {
		if (!menu.sourcePath || !menu.sourceExists) return
		queue.enqueue([{ name: entry.name, path: menu.sourcePath, projectName: entry.name }])
	}

	async function commitRename() {
		const next = draftName.trim()
		setRenaming(false)
		if (!next || next === entry.name) return
		// Through the queue: a project that is open or waiting there then follows the moved files.
		if (await queue.renameProject(entry.path, next)) onRenamed()
	}

	if (renaming) {
		return (
			<div className="flex items-center rounded-xl bg-muted px-2 py-1.5">
				<input
					autoFocus
					value={draftName}
					onChange={(event) => setDraftName(event.target.value)}
					onKeyDown={(event) => {
						if (event.key === 'Enter') void commitRename()
						if (event.key === 'Escape') setRenaming(false)
					}}
					onBlur={() => void commitRename()}
					aria-label={m.transcriptName()}
					className="h-7 w-full min-w-0 rounded-lg border border-ring/40 bg-background px-2 text-[13px] text-foreground outline-none"
				/>
			</div>
		)
	}

	return (
		<div className={cn('group relative flex items-center rounded-xl transition-colors duration-150', active ? 'bg-muted' : 'hover:bg-muted/60')}>
			<RetranscribeDialog open={retranscribing} onOpenChange={setRetranscribing} name={entry.name} onConfirm={retranscribe} />
			<button type="button" onClick={onOpen} title={entry.name} className="min-w-0 flex-1 cursor-pointer px-3 py-2 text-start">
				<p className="truncate text-[13px] font-medium text-foreground">{entry.name}</p>
				<p className="mt-0.5 truncate text-[11px] text-muted-foreground">{relativeDate(entry.createdAt)}</p>
			</button>

			<DropdownMenu
				onOpenChange={(open) => {
					if (open) void loadSource()
				}}>
				<DropdownMenuTrigger asChild>
					<button
						type="button"
						aria-label={m.transcriptActions()}
						className={cn(
							'me-1.5 flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded-full text-muted-foreground transition-opacity duration-150',
							'opacity-0 group-hover:opacity-100 focus-visible:opacity-100 data-[state=open]:opacity-100 hover:text-foreground',
						)}>
						<MoreHorizontal className="h-4 w-4" />
					</button>
				</DropdownMenuTrigger>
				<DropdownMenuContent align="end" className="w-48">
					<DropdownMenuItem disabled={!menu.sourceExists} onSelect={() => setRetranscribing(true)}>
						{m.reTranscribe()}
					</DropdownMenuItem>
					<DropdownMenuItem
						onSelect={() => {
							setDraftName(entry.name)
							setRenaming(true)
						}}>
						{m.rename()}
					</DropdownMenuItem>
					<DropdownMenuItem onSelect={() => void reveal()}>{m.showInFolder()}</DropdownMenuItem>
					<DropdownMenuSeparator />
					<DropdownMenuItem className="text-destructive focus:text-destructive" onSelect={() => void remove()}>
						{m.delete()}
					</DropdownMenuItem>
				</DropdownMenuContent>
			</DropdownMenu>
		</div>
	)
}

/** Whether a job has a row of its own above the recents. A saved project keeps its place among them. */
export function hasSessionRow(job: Job) {
	return !job.savedPath && !job.hydrated
}

/** One job from the running session — it shows up the moment it is queued, not when it is saved. */
function SessionRow({ job, active, onOpen }: { job: Job; active: boolean; onOpen: () => void }) {
	const { timeLeft } = useSession()
	const status =
		job.status === 'running'
			? isPreparing(job)
				? stageLabel(job)
				: timeLeft === null
					? `${m.transcribing()} ${Math.round(job.progress)}%`
					: // Both do not fit in every language, and the spinner says the first.
						`${Math.round(job.progress)}% · ${timeLeftLabel(timeLeft)}`
			: job.status === 'queued'
				? m.queued()
				: job.status === 'error'
					? m.error()
					: job.status === 'cancelled'
						? m.cancelled()
						: ''

	return (
		<div className={cn('group relative flex items-center rounded-xl transition-colors duration-150', active ? 'bg-muted' : 'hover:bg-muted/60')}>
			<button type="button" onClick={onOpen} title={job.name} className="min-w-0 flex-1 cursor-pointer px-3 py-2 text-start">
				<p className="truncate text-[13px] font-medium text-foreground">{job.name}</p>
				{status && (
					<p className="mt-0.5 flex items-center gap-1.5 text-[11px] text-muted-foreground">
						{job.status === 'running' && <Spinner className="h-3 w-3 shrink-0" />}
						<span className="truncate">{status}</span>
					</p>
				)}
			</button>
		</div>
	)
}

/**
 * The recents list, windowed: only the rows near the viewport are mounted, so a folder holding
 * hundreds of projects costs the same to render as one holding ten.
 */
function RecentsList({
	entries,
	activePath,
	activeName,
	onOpen,
	onChanged,
}: {
	entries: TranscriptEntry[]
	activePath: string | null
	activeName: string | null
	onOpen: (entry: TranscriptEntry) => void
	onChanged: () => void
}) {
	const scrollRef = useRef<HTMLDivElement>(null)
	const virtualizer = useVirtualizer({
		count: entries.length,
		getScrollElement: () => scrollRef.current,
		estimateSize: () => ROW_HEIGHT,
		getItemKey: (index) => entries[index]?.path ?? index,
		// A row grows when its name wraps, and shrinks while it is being renamed.
		measureElement: (element) => element.getBoundingClientRect().height,
		overscan: 8,
	})

	return (
		<div ref={scrollRef} className="min-h-0 flex-1 overflow-y-auto px-2 pb-3">
			<div className="relative w-full" style={{ height: virtualizer.getTotalSize() }}>
				{virtualizer.getVirtualItems().map((item) => {
					const entry = entries[item.index]
					if (!entry) return null
					const active = entry.path === activePath
					return (
						<div
							key={item.key}
							ref={virtualizer.measureElement}
							data-index={item.index}
							className="absolute inset-x-0 top-0"
							style={{ transform: `translateY(${item.start}px)` }}>
							<RecentRow
								entry={active && activeName ? { ...entry, name: activeName } : entry}
								active={active}
								onOpen={() => onOpen(entry)}
								onDeleted={onChanged}
								onRenamed={onChanged}
							/>
						</div>
					)
				})}
			</div>
		</div>
	)
}

export default function RecentsSidebar() {
	const { queue, startNew, preference } = useSession()
	const { updateApp, availableUpdate, state: updateState } = useContext(UpdaterContext)
	const downloadingUpdate = updateState.phase === 'downloading'
	const { width, dragging, handleProps } = useResizableWidth()
	const [entries, setEntries] = useState<TranscriptEntry[]>([])
	const [query, setQuery] = useState('')

	const refresh = useCallback(() => {
		void listTranscripts(preference.projectsPath).then(setEntries)
	}, [preference.projectsPath])

	useEffect(() => {
		refresh()
		// Saves happen inside the queue; deletes happen in other rows. Both announce themselves.
		window.addEventListener(TRANSCRIPTS_CHANGED_EVENT, refresh)
		return () => window.removeEventListener(TRANSCRIPTS_CHANGED_EVENT, refresh)
	}, [refresh])

	// Jobs of the open session that the store does not know about yet (still queued, running, or
	// finished with saving switched off) — without them a new transcription looks like it went nowhere.
	const liveJobs = useMemo(() => queue.jobs.filter(hasSessionRow), [queue.jobs])
	/** What a running file is written to for now is not a second transcript. */
	const partial = liveJobs.flatMap((job) => job.partial?.recordPath ?? []).join('\n')

	const filtered = useMemo(() => {
		const needle = query.trim().toLowerCase()
		const paths = new Set(partial.split('\n'))
		return entries.filter((entry) => !paths.has(entry.path) && (!needle || entry.name.toLowerCase().includes(needle)))
	}, [entries, partial, query])

	const activePath = queue.selectedJob?.savedPath ?? null

	async function open(entry: TranscriptEntry) {
		const record = await readTranscript(entry.path)
		if (!record) return
		// The folder entry is the canonical project title. Older records may still contain the
		// original media extension even though the sidebar and project folder do not.
		const projectRecord = record.name === entry.name ? record : { ...record, name: entry.name }
		// Resolved here rather than in the queue so `hydrate` stays synchronous.
		queue.hydrate(projectRecord, entry.path, await resolveProjectAudio(entry.path, record))
	}

	return (
		<aside className="relative flex h-full shrink-0 flex-col border-r border-border" style={{ width, direction: getTextDirection() }}>
			{/* Titlebar strip: hosts the toggle beside the macOS traffic lights (ChatGPT style). */}
			<div data-tauri-drag-region className="h-14 shrink-0" />
			{/* Codex-style: the wordmark gets its own row under the titlebar strip. */}
			<div className="px-4 pt-0.5 pb-2">
				<span className="select-none text-[17px] font-semibold tracking-[-0.03em] text-foreground">{m.appTitle()}</span>
			</div>
			<div className="px-2">
				<Tooltip>
					<TooltipTrigger asChild>
						<button
							type="button"
							onClick={startNew}
							aria-keyshortcuts={ariaShortcut('new')}
							className="flex w-full cursor-pointer items-center gap-2 rounded-xl px-3 py-2 text-[13px] font-medium text-foreground transition-colors duration-150 hover:bg-muted/60">
							<Plus className="h-4 w-4 text-muted-foreground" strokeWidth={1.75} />
							{m.newTranscription()}
						</button>
					</TooltipTrigger>
					<TooltipContent side="bottom">
						{m.newTranscription()}
						<ShortcutHint name="new" />
					</TooltipContent>
				</Tooltip>
			</div>

			{entries.length > 8 && (
				<div className="relative mt-2 px-3">
					<Search className="pointer-events-none absolute start-6 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
					<input
						autoComplete="off"
						autoCorrect="off"
						autoCapitalize="none"
						spellCheck={false}
						value={query}
						onChange={(event) => setQuery(event.target.value)}
						placeholder={m.searchRecents()}
						className="h-8 w-full rounded-full border border-border bg-transparent ps-7 pe-3 text-[13px] text-foreground outline-none placeholder:text-muted-foreground focus:border-ring/40"
					/>
				</div>
			)}

			{liveJobs.length > 0 && (
				<>
					<p className="px-4 pt-4 pb-2 text-[11px] font-medium tracking-[0.08em] text-muted-foreground uppercase">{m.inProgress()}</p>
					<div className="px-2">
						{liveJobs.map((job) => (
							<SessionRow key={job.id} job={job} active={job.id === queue.selectedId} onOpen={() => queue.selectJob(job.id)} />
						))}
					</div>
				</>
			)}

			<p className="px-4 pt-4 pb-2 text-[11px] font-medium tracking-[0.08em] text-muted-foreground uppercase">{m.recents()}</p>

			{filtered.length === 0 ? (
				<div className="min-h-0 flex-1 overflow-y-auto px-2 pb-3">
					<p className="px-3 py-2 text-[13px] text-muted-foreground">{entries.length === 0 ? m.noRecentTranscripts() : m.noMatches()}</p>
				</div>
			) : (
				<RecentsList
					entries={filtered}
					activePath={activePath}
					activeName={queue.selectedJob?.name ?? null}
					onOpen={(entry) => void open(entry)}
					onChanged={refresh}
				/>
			)}

			{/* Footer, ChatGPT-style: Settings row with a small update badge when one is waiting. */}
			<div className="mt-auto border-t border-border/60 p-2">
				<div className="flex items-center gap-1">
					<Tooltip>
						<TooltipTrigger asChild>
							<button
								type="button"
								onClick={() => openSettingsSection('')}
								aria-keyshortcuts={ariaShortcut('settings')}
								className="flex min-w-0 flex-1 cursor-pointer items-center gap-2.5 rounded-xl px-3 py-2 text-[13px] font-medium text-foreground transition-colors duration-150 hover:bg-muted/60">
								<Settings className="h-4 w-4 text-muted-foreground" strokeWidth={1.75} />
								{m.settings()}
							</button>
						</TooltipTrigger>
						<TooltipContent side="top">
							{m.settings()}
							<ShortcutHint name="settings" />
						</TooltipContent>
					</Tooltip>
					<Tooltip>
						<TooltipTrigger asChild>
							<button
								type="button"
								aria-label={m.phone()}
								onClick={() => openSettingsSection('phone')}
								className="flex h-8 w-8 shrink-0 cursor-pointer items-center justify-center rounded-xl transition-colors duration-150 hover:bg-muted/60">
								<Smartphone className="h-4 w-4 text-muted-foreground" strokeWidth={1.75} />
							</button>
						</TooltipTrigger>
						<TooltipContent side="top">{m.phone()}</TooltipContent>
					</Tooltip>
					{availableUpdate && (
						<Tooltip>
							<TooltipTrigger asChild>
								<button
									type="button"
									aria-label={m.updateVersion()}
									onClick={() => void updateApp('dot')}
									className="relative me-1 flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded-full bg-primary text-primary-foreground transition-opacity duration-150 hover:opacity-90">
									<Download className="h-3.5 w-3.5" />
									{downloadingUpdate && <UpdateDownloadRing percent={updateState.percent ?? 0} />}
								</button>
							</TooltipTrigger>
							<TooltipContent side="top">{m.updateVersion()}</TooltipContent>
						</Tooltip>
					)}
				</div>
			</div>

			{/* Drag edge: grab anywhere along the border to resize, double-click to reset. */}
			<div
				role="separator"
				aria-orientation="vertical"
				aria-label={m.resizeSidebar()}
				{...handleProps}
				className={cn(
					'absolute inset-y-0 right-0 z-20 w-1.5 translate-x-1/2 cursor-col-resize touch-none',
					'after:absolute after:inset-y-0 after:left-1/2 after:w-px after:-translate-x-1/2 after:bg-primary/60 after:opacity-0 after:transition-opacity after:duration-150 hover:after:opacity-100',
					dragging && 'after:opacity-100',
				)}
			/>
		</aside>
	)
}

/** A thin ring around the update button that fills while the new version downloads in the background. */
function UpdateDownloadRing({ percent }: { percent: number }) {
	const radius = 16
	const length = 2 * Math.PI * radius
	const filled = Math.max(0.06, Math.min(1, percent / 100))
	return (
		<svg aria-hidden viewBox="0 0 36 36" className="pointer-events-none absolute -inset-1 h-9 w-9 -rotate-90">
			<circle cx="18" cy="18" r={radius} fill="none" strokeWidth="2" className="stroke-primary/25" />
			<circle
				cx="18"
				cy="18"
				r={radius}
				fill="none"
				strokeWidth="2"
				strokeLinecap="round"
				strokeDasharray={length}
				strokeDashoffset={length * (1 - filled)}
				className="stroke-primary transition-[stroke-dashoffset] duration-300"
			/>
		</svg>
	)
}
