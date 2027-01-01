import { diarizeMaxSpeakers } from '~/lib/config'

/** The limits offered, next to no limit at all. */
export const maxSpeakersChoices = Array.from({ length: diarizeMaxSpeakers }, (_, index) => index + 1)

/** A stored limit, or null (automatic) for anything the picker does not offer: the settings file can be edited by hand. */
export function validMaxSpeakers(value: unknown): number | null {
	return maxSpeakersChoices.find((choice) => choice === value) ?? null
}
