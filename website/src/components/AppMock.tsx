import { Copy, Download, Pause, Plus, Search, Settings, SlidersHorizontal } from 'lucide-react'

/* The app's own colours, in both themes, so the window reads as the app on the page. */
const app = {
	surface: 'var(--mock-surface)',
	sidebar: 'var(--mock-sidebar)',
	muted: 'var(--mock-muted)',
	line: 'var(--mock-line)',
	ink: 'var(--mock-ink)',
	inkMuted: 'var(--mock-ink-muted)',
	inkFaint: 'var(--mock-faint)',
	active: 'var(--mock-active)',
	accent: 'var(--mock-accent)',
	accentInk: 'var(--mock-accent-ink)',
}

/** One transcript line: the timestamp gutter plus the text. The spoken line carries a soft wash. */
function MockLine({ time, text, active }: { time: string; text: string; active?: boolean }) {
	return (
		<span className="relative flex gap-2.5 rounded-[0.625rem] px-2 py-1.5">
			{active && (
				<span
					className="pointer-events-none absolute inset-0 rounded-[0.625rem]"
					style={{ background: `linear-gradient(90deg, ${app.active} 0%, transparent 85%)` }}
				/>
			)}
			<span
				className="relative mt-[0.125rem] shrink-0 text-[0.5625rem] tabular-nums"
				style={{ fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace', color: active ? app.accent : app.inkMuted }}>
				{time}
			</span>
			<span className="relative text-[0.6875rem] leading-[1.6]" style={{ color: app.ink }}>
				{text}
			</span>
		</span>
	)
}

/**
 * Code-drawn mock of the app's transcript screen — no bitmap, so it stays crisp at any density and
 * follows the page theme through the `--mock-*` tokens.
 */
export default function AppMock() {
	return (
		<div
			dir="ltr"
			aria-hidden="true"
			className="pointer-events-none relative z-10 flex w-full min-w-0 select-none overflow-hidden rounded-2xl border shadow-xl sm:aspect-[16/10]"
			style={{ background: app.surface, borderColor: app.line, color: app.ink }}>
			{/* Recents sidebar */}
			<div className="hidden w-[11rem] shrink-0 flex-col border-e sm:flex" style={{ background: app.sidebar, borderColor: app.line }}>
				{/* Titlebar strip: traffic lights sit beside the wordmark, ChatGPT style. */}
				<div className="flex h-[2rem] items-center gap-[0.3125rem] px-3">
					<span className="size-[0.5rem] rounded-full" style={{ background: '#e0796d' }} />
					<span className="size-[0.5rem] rounded-full" style={{ background: '#dcb264' }} />
					<span className="size-[0.5rem] rounded-full" style={{ background: '#7cbc8b' }} />
				</div>
				<div className="px-3 pb-2">
					<span className="text-[0.8125rem] font-semibold tracking-[-0.03em]">Vibe</span>
				</div>

				<div className="px-2">
					<span className="flex items-center gap-2 rounded-[0.625rem] px-2.5 py-1.5 text-[0.6875rem] font-medium">
						<Plus className="size-[0.75rem]" strokeWidth={1.75} style={{ color: app.inkMuted }} />
						New transcription
					</span>
				</div>

				<div className="px-3 pt-1.5">
					<span
						className="flex items-center gap-1.5 rounded-full border px-2.5 py-[0.25rem] text-[0.5625rem]"
						style={{ borderColor: app.line, color: app.inkMuted }}>
						<Search className="size-[0.625rem]" strokeWidth={1.75} />
						Search recents
					</span>
				</div>

				<p className="px-3 pt-3 pb-1.5 text-[0.5625rem] font-medium tracking-[0.08em] uppercase" style={{ color: app.inkMuted }}>
					Recents
				</p>

				<div className="flex flex-col gap-1 px-2 pb-3">
					{[
						{ name: 'podcast-episode', time: 'just now', active: true },
						{ name: 'team-standup', time: '2h ago', active: false },
						{ name: 'interview', time: 'yesterday', active: false },
					].map((row) => (
						<span
							key={row.name}
							className="flex flex-col gap-[0.125rem] rounded-[0.625rem] px-2.5 py-1.5"
							style={row.active ? { background: app.active } : undefined}>
							<span className="text-[0.6875rem] font-medium" style={{ color: app.ink }}>
								{row.name}
							</span>
							<span className="text-[0.5625rem]" style={{ color: app.inkMuted }}>
								{row.time}
							</span>
						</span>
					))}
				</div>

				<div className="mt-auto border-t p-2" style={{ borderColor: app.line }}>
					<span className="flex items-center gap-2 rounded-[0.625rem] px-2.5 py-1.5 text-[0.6875rem] font-medium">
						<Settings className="size-[0.75rem]" strokeWidth={1.75} style={{ color: app.inkMuted }} />
						Settings
					</span>
				</div>
			</div>

			{/* Main pane — the transcript: toolbar, lines, player. */}
			<div className="flex min-w-0 flex-1 flex-col">
				<div className="flex h-[2.25rem] shrink-0 items-center gap-3 border-b px-3" style={{ borderColor: app.line }}>
					<span className="flex items-center gap-1.5 text-[0.625rem] font-medium">
						<Copy className="size-[0.6875rem]" strokeWidth={1.75} style={{ color: app.inkMuted }} />
						Copy
					</span>
					<span className="flex items-center gap-1.5 text-[0.625rem] font-medium">
						<Download className="size-[0.6875rem]" strokeWidth={1.75} style={{ color: app.inkMuted }} />
						Save
					</span>
					<Search className="size-[0.6875rem]" strokeWidth={1.75} style={{ color: app.inkMuted }} />
					<SlidersHorizontal className="size-[0.6875rem]" strokeWidth={1.75} style={{ color: app.inkMuted }} />
					<span className="ms-auto flex items-center gap-1.5 text-[0.625rem] font-medium">
						<Plus className="size-[0.6875rem]" strokeWidth={1.75} style={{ color: app.inkMuted }} />
						New
					</span>
				</div>

				<div className="flex min-h-0 flex-1 flex-col gap-1 px-4 py-4 sm:px-8 sm:py-6">
					<p className="pb-2 text-[0.5625rem] font-medium tracking-[0.08em] uppercase" style={{ color: app.inkMuted }}>
						podcast-episode
					</p>
					<MockLine time="00:00" text="Welcome back to the show — today we talk about local AI." />
					<MockLine time="00:12" text="Everything runs on your machine, so nothing leaves your laptop." active />
					<MockLine time="00:24" text="Drop in a whole folder and it works through the queue on its own." />
					<MockLine time="00:36" text="Transcripts, subtitles and summaries, all offline." />
					<MockLine time="00:48" text="Speaker labels come from the audio itself, no cloud round trip." />
					<MockLine time="01:02" text="Click any line to fix a word, or a timestamp to hear it again." />
					<MockLine time="01:15" text="Then export to SRT, VTT, PDF or plain text in one click." />
				</div>

				{/* Player bar */}
				<div className="flex h-[2.75rem] shrink-0 items-center gap-3 border-t px-3" style={{ borderColor: app.line }}>
					<span className="hidden min-w-0 flex-col sm:flex">
						<span className="truncate text-[0.625rem] font-medium">podcast-episode.mp3</span>
						<span className="truncate text-[0.5625rem]" style={{ color: app.inkMuted }}>
							Documents/Vibe
						</span>
					</span>
					<span className="flex size-[1.375rem] shrink-0 items-center justify-center rounded-full" style={{ background: app.accent }}>
						<Pause className="size-[0.625rem]" fill="currentColor" style={{ color: app.accentInk }} />
					</span>
					<span
						className="text-[0.5625rem] tabular-nums"
						style={{ fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace', color: app.inkMuted }}>
						0:14
					</span>
					<span className="h-[0.1875rem] min-w-0 flex-1 overflow-hidden rounded-full" style={{ background: app.muted }}>
						<span className="block h-full w-[22%] rounded-full" style={{ background: app.ink }} />
					</span>
					<span
						className="text-[0.5625rem] tabular-nums"
						style={{ fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace', color: app.inkMuted }}>
						2:38
					</span>
				</div>
			</div>
		</div>
	)
}
