import { invoke } from '@tauri-apps/api/core'
import { platform } from '@tauri-apps/plugin-os'
import { type SetStateAction, useEffect, useState } from 'react'
import { isLegacyLinuxDeviceId, resolveRecordingSources, warnDeviceFallback, type AudioDevice } from '~/lib/audio'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { usePersisted } from '~/lib/config-store'
import { usePreferenceProvider } from '~/providers/preference'
import { useRecordingController, useRecordingState } from '~/providers/recording'

/**
 * The Record tab: which devices are picked, and the buttons. The recording itself belongs to the
 * app-level recording provider; the saved picks written here are what it (and so the shortcut and
 * the meeting prompt) resolves when a recording starts.
 */
export function useRecording(onBeforeStart: () => void) {
	const preference = usePreferenceProvider()
	const controller = useRecordingController()
	const state = useRecordingState()
	const [devices, setDevices] = useState<AudioDevice[]>([])
	const [savedInputDeviceId, setSavedInputDeviceId] = usePersisted<string | null>(CONFIG_KEYS.inputDeviceId, null)
	const [savedOutputDeviceId, setSavedOutputDeviceId] = usePersisted<string | null>(CONFIG_KEYS.outputDeviceId, null)
	const [savedInputDeviceName, setSavedInputDeviceName] = usePersisted<string | null>(CONFIG_KEYS.inputDeviceName, null)
	const [savedOutputDeviceName, setSavedOutputDeviceName] = usePersisted<string | null>(CONFIG_KEYS.outputDeviceName, null)
	const [inputDevice, setInputDevice] = useState<AudioDevice | null>(null)
	const [outputDevice, setOutputDevice] = useState<AudioDevice | null>(null)
	const [systemAudioAvailable, setSystemAudioAvailable] = useState(true)
	const [recordingName, setRecordingName] = useState('')

	function setInputDeviceAndSave(value: SetStateAction<AudioDevice | null>) {
		const device = typeof value === 'function' ? value(inputDevice) : value
		setSavedInputDeviceId(device?.id ?? '')
		setSavedInputDeviceName(device?.name ?? null)
		setInputDevice(device)
	}

	function setOutputDeviceAndSave(value: SetStateAction<AudioDevice | null>) {
		const device = typeof value === 'function' ? value(outputDevice) : value
		setSavedOutputDeviceId(device?.id ?? '')
		setSavedOutputDeviceName(device?.name ?? null)
		setOutputDevice(device)
	}

	async function loadAudioDevices() {
		const newDevices = await invoke<AudioDevice[]>('get_audio_devices')
		const os = platform()
		// A saved device that is not connected shows the default in its place, with a warning. The
		// saved choice itself is left alone, so the device comes back once it reconnects.
		const resolved = resolveRecordingSources(
			newDevices,
			{ inputId: savedInputDeviceId, outputId: savedOutputDeviceId, inputName: savedInputDeviceName, outputName: savedOutputDeviceName },
			{ platform: os },
		)
		for (const device of resolved.missing) warnDeviceFallback(device.name, device.fallback, `${device.isInput ? 'in' : 'out'}:${device.savedId}`)
		// An `alsa:` id from before 3.4 can never match again: forget it, so this is the last fallback.
		if (isLegacyLinuxDeviceId(savedInputDeviceId, os)) setSavedInputDeviceId(null)
		if (isLegacyLinuxDeviceId(savedOutputDeviceId, os)) setSavedOutputDeviceId(null)
		setInputDevice(resolved.microphone)
		setOutputDevice(resolved.systemAudio)
		setSystemAudioAvailable(resolved.systemAudioAvailable)
		setDevices(newDevices)
	}

	useEffect(() => {
		if (preference.homeTab === 'record') void loadAudioDevices().catch((error) => console.error('could not list audio devices:', error))
	}, [preference.homeTab])

	async function startRecord() {
		onBeforeStart()
		await controller.start('button', { name: recordingName })
	}

	return {
		devices,
		setDevices,
		inputDevice,
		outputDevice,
		/** Linux without PipeWire or PulseAudio lists no system-audio device at all. */
		systemAudioUnavailable: platform() === 'linux' && !systemAudioAvailable,
		isRecording: state.live,
		phase: state.phase,
		sources: state.sources,
		recordingName,
		setRecordingName,
		setInputDevice: setInputDeviceAndSave,
		setOutputDevice: setOutputDeviceAndSave,
		startRecord,
		stopRecord: controller.stop,
	}
}
