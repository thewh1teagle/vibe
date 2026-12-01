import { load } from '@tauri-apps/plugin-store'
import { useEffect, useState } from 'react'
import * as config from '~/lib/config'
import { writeConfigNow } from '~/lib/config-store'

export function useStoreValue<T>(key: string) {
	const [value, setValue] = useState<T | null>(null)

	const setValueWrapper = async (newValue: T) => {
		// The atomic save (temp file + rename), never the plugin's in-place write.
		await writeConfigNow(key, newValue)
		// Optimistic
		setValue(newValue)
	}

	async function initValue() {
		const store = await load(config.storeFilename)

		store.get<T>(key).then((currentValue) => {
			setValue(currentValue ?? null)
		})
	}

	useEffect(() => {
		initValue()
	}, [value])

	return [value, setValueWrapper] as const
}
