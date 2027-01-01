import { describe, expect, it, vi } from 'vitest'

vi.mock('sonner', () => ({ toast: { warning: vi.fn() } }))

import { isLegacyLinuxDeviceId, resolveRecordingSources, type AudioDevice, type SavedRecordingDevices } from './audio'

const builtIn: AudioDevice = { isDefault: true, isInput: true, id: 'coreaudio:BuiltInMic', name: 'MacBook Pro Microphone' }
const yeti: AudioDevice = { isDefault: false, isInput: true, id: 'coreaudio:USB-1', name: 'Yeti' }
const speakers: AudioDevice = { isDefault: true, isInput: false, id: 'coreaudio:Speakers', name: 'MacBook Pro Speakers' }
const airpods: AudioDevice = { isDefault: false, isInput: false, id: 'coreaudio:AirPods', name: 'AirPods Pro' }
const all = [builtIn, yeti, speakers, airpods]

/** The three ways a recording starts. Only the meeting prompt passes a choice. */
const button = (devices: AudioDevice[], saved: SavedRecordingDevices) => resolveRecordingSources(devices, saved, { platform: 'macos' })
const shortcut = (devices: AudioDevice[], saved: SavedRecordingDevices) => resolveRecordingSources(devices, saved, { platform: 'macos' })
const meeting = (devices: AudioDevice[], saved: SavedRecordingDevices) =>
	resolveRecordingSources(devices, saved, { platform: 'macos', choice: { microphone: true, systemAudio: true } })

describe('resolveRecordingSources', () => {
	it('gives the button, the shortcut and the meeting prompt the same devices', () => {
		const cases: SavedRecordingDevices[] = [
			{ inputId: null, outputId: null },
			{ inputId: yeti.id, outputId: airpods.id },
			{ inputId: yeti.id, outputId: '' },
			{ inputId: '', outputId: airpods.id },
			{ inputId: 'coreaudio:Gone', outputId: 'coreaudio:AlsoGone' },
		]
		for (const saved of cases) {
			expect(shortcut(all, saved).devices).toEqual(button(all, saved).devices)
			expect(meeting(all, saved).devices).toEqual(button(all, saved).devices)
		}
	})

	it('records the saved output device, not just the default one', () => {
		const resolved = shortcut(all, { inputId: yeti.id, outputId: airpods.id })
		expect(resolved.devices).toEqual([yeti, airpods])
		expect(resolved.missing).toEqual([])
	})

	it('uses the system default of each direction when nothing was saved', () => {
		expect(shortcut(all, { inputId: null, outputId: null }).devices).toEqual([{ ...builtIn, followsDefault: true }, speakers])
	})

	it('respects "None": the shortcut does not add a source the Record tab excludes', () => {
		expect(shortcut(all, { inputId: null, outputId: '' }).devices).toEqual([{ ...builtIn, followsDefault: true }])
		expect(shortcut(all, { inputId: '', outputId: null }).devices).toEqual([speakers])
		expect(shortcut(all, { inputId: '', outputId: '' }).devices).toEqual([])
	})

	it('lets the meeting prompt untick a source for one recording, never tick an excluded one', () => {
		const saved = { inputId: yeti.id, outputId: airpods.id }
		expect(resolveRecordingSources(all, saved, { choice: { microphone: true, systemAudio: false } }).devices).toEqual([yeti])
		expect(resolveRecordingSources(all, saved, { choice: { microphone: false, systemAudio: true } }).devices).toEqual([airpods])
		expect(resolveRecordingSources(all, { inputId: yeti.id, outputId: '' }, { choice: { microphone: true, systemAudio: true } }).devices).toEqual([yeti])
	})

	it('falls back to the default for a device that is not connected, and says which', () => {
		const resolved = shortcut([builtIn, speakers], { inputId: yeti.id, outputId: airpods.id, inputName: 'Yeti', outputName: 'AirPods Pro' })
		expect(resolved.devices).toEqual([builtIn, speakers])
		expect(resolved.missing).toEqual([
			{ isInput: true, savedId: yeti.id, name: 'Yeti', fallback: builtIn.name },
			{ isInput: false, savedId: airpods.id, name: 'AirPods Pro', fallback: speakers.name },
		])
	})

	it('does not report a missing device for a source that is left out', () => {
		const resolved = resolveRecordingSources(
			[builtIn, speakers],
			{ inputId: yeti.id, outputId: airpods.id },
			{ choice: { microphone: true, systemAudio: false } },
		)
		expect(resolved.missing.map((device) => device.isInput)).toEqual([true])
	})

	describe('Linux', () => {
		const pulseMic: AudioDevice = { isDefault: true, isInput: true, id: 'pulseaudio:alsa_input.pci.analog-stereo', name: 'Built-in Audio' }
		const pulseSink: AudioDevice = { isDefault: true, isInput: false, id: 'pulseaudio:alsa_output.pci.analog-stereo', name: 'Built-in Audio' }

		it('treats saved alsa: ids as legacy: the default, with no "device missing"', () => {
			const resolved = resolveRecordingSources(
				[pulseMic, pulseSink],
				{ inputId: 'alsa:default', outputId: 'alsa:hw:CARD=PCH,DEV=0' },
				{ platform: 'linux' },
			)
			expect(resolved.devices).toEqual([{ ...pulseMic, followsDefault: true }, pulseSink])
			expect(resolved.missing).toEqual([])
			expect(isLegacyLinuxDeviceId('alsa:default', 'linux')).toBe(true)
			expect(isLegacyLinuxDeviceId('pulseaudio:x', 'linux')).toBe(false)
		})

		it('keeps an alsa:-looking id a real missing device everywhere else', () => {
			expect(isLegacyLinuxDeviceId('alsa:default', 'macos')).toBe(false)
			expect(resolveRecordingSources([builtIn], { inputId: 'alsa:default', outputId: '' }, { platform: 'macos' }).missing).toHaveLength(1)
		})

		it('reports no system audio when the list has no output entries (no sound server)', () => {
			const resolved = resolveRecordingSources([pulseMic], { inputId: null, outputId: null }, { platform: 'linux' })
			expect(resolved.systemAudioAvailable).toBe(false)
			expect(resolved.devices).toEqual([{ ...pulseMic, followsDefault: true }])
			expect(resolved.missing).toEqual([])
			expect(resolveRecordingSources([pulseMic, pulseSink], { inputId: null, outputId: null }, { platform: 'linux' }).systemAudioAvailable).toBe(true)
		})
	})
})
