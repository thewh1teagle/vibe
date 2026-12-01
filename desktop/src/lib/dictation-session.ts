/**
 * Dictation and recordings share one recorder, and so one stream of `record_*` events. This is how
 * the two tell their sessions apart: dictation claims its own session id here, handles only events
 * that carry it, and the recording controller leaves exactly those alone. Outside React, because
 * both the hotkey provider and the recording controller read it inside event handlers.
 */

/** Ids are kept after a dictation ends, so a late event of one is still known to be dictation's. */
const MAX_REMEMBERED = 32

const owned = new Set<string>()
let active = false
let current: string | null = null

export const dictationSession = {
	/** The key went down and a capture is about to start; its session id is not known yet. */
	begin() {
		active = true
		current = null
	},
	/** The capture started: this is its session. */
	claim(sessionId: string) {
		current = sessionId
		owned.add(sessionId)
		for (const id of owned) {
			if (owned.size <= MAX_REMEMBERED) break
			owned.delete(id)
		}
	},
	/** The text is out, or the dictation failed: the recorder is free again. */
	end() {
		active = false
		current = null
	},
	/** From key-down until the text is out. */
	isActive: () => active,
	/** Started, but the session id is still unknown. */
	isPending: () => active && current === null,
	current: () => current,
	/** Whether this session is (or was) a dictation capture. */
	owns: (sessionId: string) => owned.has(sessionId),
	/** For tests. */
	reset() {
		active = false
		current = null
		owned.clear()
	},
}

export type DictationSession = Pick<typeof dictationSession, 'isActive' | 'isPending' | 'owns'>
