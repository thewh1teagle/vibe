import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'

export interface AudioDevice {
	isDefault: boolean
	isInput: boolean
	/**
	 * Stable identity from Rust: cpal's device id (`"<host>:<uid>"`), or `name:<in|out>:<name>` when
	 * the backend has none. Never a list position, so it survives devices connecting (#1676).
	 */
	id: string
	name: string
	/**
	 * Set on a microphone nobody picked: it is only the system default, so the recorder may use
	 * another one if it does not open. A microphone the user picked is never replaced that way.
	 */
	followsDefault?: boolean
}

/**
 * A requested device that is not being recorded, and the one recorded instead. With a `reason` it
 * was there but did not open; without one it was not connected.
 */
export interface DeviceFallback {
	requested: string
	used: string
	isInput: boolean
	reason?: string | null
}

/** What `start_record` returns. */
export interface StartRecordOutcome {
	deviceFallbacks: DeviceFallback[]
}

export interface SavedDeviceResolution {
	device: AudioDevice | null
	/** A real saved device is not connected; `device` is the system default standing in for it. */
	missing: boolean
}

/**
 * Ids saved before #1676 were list positions ("0", "3"). The list has likely moved since, so an
 * old id cannot be trusted: it means "no saved device", i.e. the system default.
 */
export function isLegacyDeviceId(id: string) {
	return /^\d+$/.test(id)
}

/**
 * Linux ids were `alsa:<name>` until 3.4 and are `pulseaudio:<name>` since, so an `alsa:` id can
 * never match again. It is not a disconnected device: no warning, just the default from now on.
 */
export function isLegacyLinuxDeviceId(id: string | null, platform: string) {
	return platform === 'linux' && typeof id === 'string' && id.startsWith('alsa:')
}

/**
 * The saved device of one direction, or the system default when there is none.
 *
 * `''` is the user's explicit "don't record" choice. A saved device that is not connected resolves
 * to the default with `missing` set, so the caller tells the user rather than switching silently,
 * and keeps the saved id so the device comes back when it reconnects.
 */
export function resolveSavedDevice(devices: AudioDevice[], isInput: boolean, savedId: string | null, platform = ''): SavedDeviceResolution {
	const candidates = devices.filter((device) => device.isInput === isInput)
	if (savedId === '') return { device: null, missing: false }
	const fallback = candidates.find((device) => device.isDefault) ?? null
	if (savedId === null || isLegacyDeviceId(savedId) || isLegacyLinuxDeviceId(savedId, platform)) {
		return { device: fallback && isInput ? { ...fallback, followsDefault: true } : fallback, missing: false }
	}
	const saved = candidates.find((device) => device.id === savedId)
	return saved ? { device: saved, missing: false } : { device: fallback, missing: true }
}

/** The microphone picked on the home page, or the system default when none was picked or it is gone. */
export function selectInputDevice(devices: AudioDevice[], savedId: string | null): AudioDevice | null {
	return resolveSavedDevice(devices, true, savedId).device
}

/** What the Record tab has saved: `null` = system default, `''` = "None", else a device id. */
export interface SavedRecordingDevices {
	inputId: string | null
	outputId: string | null
	inputName?: string | null
	outputName?: string | null
}

/** Which sources one recording may use. The meeting prompt unticks one; everything else takes both. */
export interface RecordingSourceChoice {
	microphone: boolean
	systemAudio: boolean
}

/** A saved device that is not connected, and the default standing in for it. */
export interface MissingRecordingDevice {
	isInput: boolean
	savedId: string
	/** The saved display name, or the id when no name was kept. */
	name: string
	fallback: string | null
}

export interface ResolvedRecordingSources {
	microphone: AudioDevice | null
	systemAudio: AudioDevice | null
	/** Exactly what goes to `start_record`, microphone first. */
	devices: AudioDevice[]
	/** Saved devices that are not connected, among the sources that will be recorded. */
	missing: MissingRecordingDevice[]
	/** False when the device list has no system-audio entry at all (Linux without a sound server). */
	systemAudioAvailable: boolean
}

/**
 * The devices a recording starts with. One resolver for the Record button, the global shortcut and
 * the meeting prompt, so all three record exactly what the Record tab shows: the saved device of
 * each direction, the system default when none was saved, nothing for an explicit "None".
 * `choice` can only remove a source for this one recording, never add one the tab excludes.
 */
export function resolveRecordingSources(
	devices: AudioDevice[],
	saved: SavedRecordingDevices,
	options: { platform?: string; choice?: RecordingSourceChoice } = {},
): ResolvedRecordingSources {
	const platform = options.platform ?? ''
	const choice = options.choice ?? { microphone: true, systemAudio: true }
	const input = choice.microphone ? resolveSavedDevice(devices, true, saved.inputId, platform) : { device: null, missing: false }
	const output = choice.systemAudio ? resolveSavedDevice(devices, false, saved.outputId, platform) : { device: null, missing: false }
	const missing: MissingRecordingDevice[] = []
	if (input.missing)
		missing.push({ isInput: true, savedId: String(saved.inputId), name: saved.inputName ?? String(saved.inputId), fallback: input.device?.name ?? null })
	if (output.missing) {
		missing.push({
			isInput: false,
			savedId: String(saved.outputId),
			name: saved.outputName ?? String(saved.outputId),
			fallback: output.device?.name ?? null,
		})
	}
	return {
		microphone: input.device,
		systemAudio: output.device,
		devices: [input.device, output.device].filter((device): device is AudioDevice => device !== null),
		missing,
		systemAudioAvailable: devices.some((device) => !device.isInput),
	}
}

/**
 * Tells the user that a chosen device is not connected and which default stands in for it, so a
 * recording never switches device silently. `onceKey` limits a repeat of the same warning (e.g.
 * every time the record tab opens) to one per session.
 */
const warnedMissingDevices = new Set<string>()
export function warnDeviceFallback(name: string, fallback: string | null, onceKey?: string) {
	if (onceKey !== undefined) {
		if (warnedMissingDevices.has(onceKey)) return
		warnedMissingDevices.add(onceKey)
	}
	toast.warning(m.recordingDeviceMissingTitle(), {
		description: fallback ? m.recordingDeviceMissing({ name, fallback }) : name,
		position: 'bottom-center',
		duration: 10000,
	})
}

/** Tells the user that the default microphone did not open, why, and which one records instead. */
export function warnDeviceNotOpened({ requested, used, reason }: DeviceFallback) {
	toast.warning(m.recordingDeviceNotOpenedTitle(), {
		description: m.recordingDeviceNotOpened({ name: requested, fallback: used, reason: reason ?? '' }),
		position: 'bottom-center',
		duration: 10000,
	})
}

/** One warning per device `start_record` replaced. */
export function warnStartFallbacks(outcome: StartRecordOutcome | null | undefined) {
	for (const fallback of outcome?.deviceFallbacks ?? []) {
		if (fallback.reason) warnDeviceNotOpened(fallback)
		else warnDeviceFallback(fallback.requested, fallback.used)
	}
}
