import { beforeEach, describe, expect, it, vi } from 'vitest'

const CONFIG_PATH = '/home/me/.config/vibe/app_config.json'

const tauri = vi.hoisted(() => ({
	invokes: [] as [string, unknown][],
	failAtomic: false,
	failLoad: false,
	pluginSaves: 0,
	values: new Map<string, unknown>(),
}))

vi.mock('@tauri-apps/api/core', () => ({
	invoke: vi.fn(async (command: string, args?: unknown) => {
		if (command === 'get_config_path') return CONFIG_PATH
		tauri.invokes.push([command, args])
		if (tauri.failAtomic) throw new Error('command not found')
	}),
}))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/plugin-store', () => ({
	load: vi.fn(async (file: string, options: { autoSave?: unknown }) => {
		if (tauri.failLoad) throw new Error('unreadable')
		// Never the bare filename: on Linux the plugin would open another file (#1809).
		expect(file).toBe(CONFIG_PATH)
		// The plugin must not write the file in place; Rust saves it atomically on every change.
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

describe('settings are saved atomically', () => {
	beforeEach(() => {
		tauri.invokes.length = 0
		tauri.failAtomic = false
		tauri.failLoad = false
		tauri.pluginSaves = 0
		tauri.values = new Map<string, unknown>([['general.theme', 'dark']])
	})

	it('leaves ordinary writes to the backend, which saves on every change', async () => {
		const store = await freshStore()
		await store.loadConfigStore()
		store.writeConfig('player.playbackRate', 1.5)
		store.deleteConfig('general.theme')
		await Promise.resolve()
		expect(tauri.values.get('player.playbackRate')).toBe(1.5)
		expect(tauri.invokes).toEqual([])
		expect(tauri.pluginSaves).toBe(0)
	})

	it('asks for the atomic save, with no arguments, when Rust reads the value right after', async () => {
		const store = await freshStore()
		await store.loadConfigStore()
		await store.writeConfigNow('general.updateChannel', 'beta')
		expect(tauri.values.get('general.updateChannel')).toBe('beta')
		expect(tauri.invokes).toEqual([['save_app_config', undefined]])
		expect(tauri.pluginSaves).toBe(0)
	})

	it('falls back to the plugin save when the atomic command fails', async () => {
		tauri.failAtomic = true
		const error = vi.spyOn(console, 'error').mockImplementation(() => undefined)
		const store = await freshStore()
		await store.loadConfigStore()
		await store.writeConfigNow('a', 1)
		expect(tauri.pluginSaves).toBe(1)
		error.mockRestore()
	})

	it('never saves when the file could not be loaded', async () => {
		tauri.failLoad = true
		const error = vi.spyOn(console, 'error').mockImplementation(() => undefined)
		const store = await freshStore()
		await store.loadConfigStore()
		await store.writeConfigNow('b', 2)
		expect(tauri.invokes).toEqual([])
		expect(tauri.pluginSaves).toBe(0)
		// The value still works for this session.
		expect(store.readConfig('b', 0)).toBe(2)
		error.mockRestore()
	})
})
