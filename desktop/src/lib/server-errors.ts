export const serverErrorCodes = {
	INVALID_REQUEST: 'invalid_request',
	INVALID_AUDIO: 'invalid_audio',
	BUSY: 'busy',
	NO_MODEL: 'no_model',
	/** The GPU could not allocate; reloading on the CPU is the one thing a client can do about it. */
	GPU_OUT_OF_MEMORY: 'gpu_out_of_memory',
	/** System memory ran out, so the CPU would fail the same way. */
	OUT_OF_MEMORY: 'out_of_memory',
	/** A GPU backend failure; the backend retries the run once on the CPU by itself. */
	GPU_ERROR: 'gpu_error',
	/** No space left: for the converted audio, where nothing queued behind it can run either, or for a download. */
	DISK_FULL: 'disk_full',
	/** The engine binary is not on disk (usually quarantined by antivirus software). */
	SERVER_BINARY_MISSING: 'server_binary_missing',
	/** A model download gave up after its own retries; the partial file is kept for the next try. */
	DOWNLOAD_INTERRUPTED: 'download_interrupted',
	INTERNAL_ERROR: 'internal_error',
} as const

type UserErrorCode = typeof serverErrorCodes.INVALID_AUDIO | typeof serverErrorCodes.INVALID_REQUEST

const userErrorCodes: Set<UserErrorCode> = new Set([serverErrorCodes.INVALID_AUDIO, serverErrorCodes.INVALID_REQUEST])

export function isUserError(code: string): code is UserErrorCode {
	return userErrorCodes.has(code as UserErrorCode)
}

/**
 * Prefix of the message the backend builds when the server sidecar died under a running
 * transcription; it carries the exit code or signal after it. There is no dedicated error code for
 * it — the backend reports `internal_error` — so the prose is the only marker, kept here rather
 * than at each call site (see `src-tauri/src/cmd/transcribe.rs`, `SERVER_DIED`).
 */
const SERVER_DIED_PREFIX = 'vibe-server process died'

export type FatalRunError = 'no_model' | 'engine_died' | 'disk_full' | 'busy'

/**
 * What Rust prints before aborting when it cannot allocate; the process dies without an error code.
 * Only system memory is allocated that way: a GPU buffer that does not fit is `gpu_out_of_memory`.
 */
const ALLOCATION_FAILED = /memory allocation of \d+ bytes failed/

/** Whether the engine process is gone, and has to be started again before the next file. */
export function engineDied(message: string): boolean {
	return message.includes(SERVER_DIED_PREFIX)
}

/**
 * Whether system memory ran out: server says so when it can answer at all; when the allocation
 * aborts the process instead, the only evidence is the stderr in the death report. The CPU would
 * fail the same way, so this is never a reason to leave the GPU.
 */
export function isOutOfMemory(code: string | undefined, message: string): boolean {
	return code === serverErrorCodes.OUT_OF_MEMORY || (engineDied(message) && ALLOCATION_FAILED.test(message))
}

/**
 * Why this error dooms every file still queued behind the one that hit it, or `null` when it only
 * concerns this file. A dead sidecar or an unloaded model fails the whole run, so the queue must
 * stop: 16 installs looping over their queue produced half of all failure events in a 30-day window.
 * A full disk and an engine that is still busy after its own 15 s wait are the same kind of
 * failure: the next file would hit them too.
 */
export function fatalRunError(code: string | undefined, message: string): FatalRunError | null {
	if (code === serverErrorCodes.DISK_FULL) return 'disk_full'
	if (code === serverErrorCodes.BUSY) return 'busy'
	if (code === serverErrorCodes.NO_MODEL || message.includes('no model loaded')) return 'no_model'
	if (engineDied(message)) return 'engine_died'
	return null
}

/** The `code` of an error a Tauri command rejected with, whether it arrived as an object or as text. */
export function errorCodeOf(error: unknown): string | undefined {
	if (typeof error === 'object' && error !== null && typeof (error as { code?: unknown }).code === 'string') return (error as { code: string }).code
	return undefined
}

/** A download that lost its connection for good. The partial file is kept, so a retry resumes. */
export function isDownloadInterrupted(error: unknown): boolean {
	if (errorCodeOf(error) === serverErrorCodes.DOWNLOAD_INTERRUPTED) return true
	const text = error instanceof Error ? error.message : typeof error === 'string' ? error : ''
	return text.includes(serverErrorCodes.DOWNLOAD_INTERRUPTED)
}

/** What `download_model` reports about a drive without room for the rest of the file. Sizes in bytes. */
export interface DownloadDiskFull {
	/** `null` when the server never said how large the file is. */
	needed: number | null
	available: number
	folder: string
}

/** The details of a download that stopped on a full disk. The partial file is kept, so a retry resumes. */
export function downloadDiskFull(error: unknown): DownloadDiskFull | null {
	return errorCodeOf(error) === serverErrorCodes.DISK_FULL && typeof (error as { folder?: unknown }).folder === 'string' ? (error as DownloadDiskFull) : null
}
