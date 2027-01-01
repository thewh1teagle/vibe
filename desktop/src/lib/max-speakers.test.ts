import { expect, it } from 'vitest'

import { engineOptions, jobOptions } from '~/pages/main/hooks/queue-engine'
import type { Preference } from '~/providers/preference'
import { m } from '~/paraglide/messages.js'
import { diarizeMaxSpeakers } from './config'
import { maxSpeakersChoices, validMaxSpeakers } from './max-speakers'

it('offers every limit up to what the model can tell apart, and the note names the same number', () => {
	expect(maxSpeakersChoices).toEqual([1, 2, 3, 4, 5, 6, 7, 8])
	expect(m.diarizeMaxSpeakersNote()).toContain(String(diarizeMaxSpeakers))
})

it('reads anything else in the settings file as automatic', () => {
	expect(validMaxSpeakers(3)).toBe(3)
	for (const value of [null, undefined, 0, -1, 2.5, 9, '3', {}]) expect(validMaxSpeakers(value)).toBeNull()
})

it('sends the limit only with speaker recognition on, and not at all when automatic', () => {
	const options = (diarizeEnabled: boolean, maxSpeakers: number | null) =>
		engineOptions(jobOptions({ diarizeEnabled, maxSpeakers, stableTimestampsEnabled: false } as Preference), undefined, '/models')
	expect(options(true, 2)).toMatchObject({ diarize_model: '/models/nemotron-3-diarization-Q8_0.gguf', max_speakers: 2 })
	expect(options(true, null)).not.toHaveProperty('max_speakers')
	expect(options(false, 2)).not.toHaveProperty('max_speakers')
})
