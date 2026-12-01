import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const tauri = vi.hoisted(() => ({
	invokes: [] as [string, Record<string, unknown>][],
	failAtomic: false,
	failLoad: false,
	pluginSaves: 0,
	values: new Map<string, unknown>(),
}))

vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (command: string, args: Record<string, unknown>) => {
		tauri.invokes.push([command, args])
		if (tauri.failAtomic) throw new Error('command not found')
	}),
}))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/plugin-store', () => ({
	load: vi.fn(async (_file: string, options: { autoSave?: unknown }) => {
		if (tauri.failLoad) throw new Error('unreadable')
		// The plugin must not write the file itself any more.
		expect(options.autoSave).toBe(false)
		return {
			entries: async () => [...tauri.values.entries()],
			onChange: async () => () => undefined,
			set: async (key: string, value: unknown) => void tauri.values.set(key, value),
			delete: async (key: string) => tauri.values.delete(key),
			save: async () => void (tauri.pluginSaves += 1),
		}
	}),
}))

async function freshStore() {
	vi.resetModules()
	return import('./config-store')
}

const saved = () => tauri.invokes.filter(([command]) => command === 'save_app_config').map(([, args]) => JSON.parse(String(args.contents)))

describe('settings are saved atomically', () => {
	beforeEach(() => {
		vi.useFakeTimers()
		tauri.invokes.length = 0
		tauri.failAtomic = false
		tauri.failLoad = false
		tauri.pluginSaves = 0
		tauri.values = new Map<string, unknown>([['general.theme', 'dark']])
	})
	afterEach(() => vi.useRealTimers())

	it('writes the whole file through the Rust command, once per burst of changes', async () => {
		const store = await freshStore()
		await store.loadConfigStore()
		store.writeConfig('player.playbackRate', 1.25)
		store.writeConfig('player.playbackRate', 1.5)
		store.deleteConfig('general.theme')
		store.writeConfig('recording_indicator_enabled', false)
		await vi.advanceTimersByTimeAsync(299)
		expect(saved()).toEqual([])
		await vi.advanceTimersByTimeAsync(1)
		expect(saved()).toEqual([{ 'player.playbackRate': 1.5, recording_indicator_enabled: false }])
		expect(tauri.pluginSaves).toBe(0)
	})

	it('saves at once when Rust reads the value right after', async () => {
		const store = await freshStore()
		await store.loadConfigStore()
		store.writeConfig('a', 1)
		await store.writeConfigNow('b', 2)
		expect(saved()).toEqual([{ 'general.theme': 'dark', a: 1, b: 2 }])
		// The pending debounce was folded into that save.
		await vi.advanceTimersByTimeAsync(1000)
		expect(saved()).toHaveLength(1)
	})

	it('falls back to the plugin save when the atomic command fails', async () => {
		tauri.failAtomic = true
		const store = await freshStore()
		await store.loadConfigStore()
		store.writeConfig('a', 1)
		await vi.advanceTimersByTimeAsync(300)
		expect(tauri.pluginSaves).toBe(1)
	})

	it('never writes over the file when it could not be loaded', async () => {
		tauri.failLoad = true
		const error = vi.spyOn(console, 'error').mockImplementation(() => undefined)
		const store = await freshStore()
		await store.loadConfigStore()
		store.writeConfig('a', 1)
		await store.writeConfigNow('b', 2)
		await vi.advanceTimersByTimeAsync(1000)
		expect(tauri.invokes).toEqual([])
		expect(tauri.pluginSaves).toBe(0)
		// The values still work for this session.
		expect(store.readConfig('a', 0)).toBe(1)
		error.mockRestore()
	})
})
