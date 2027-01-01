import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import { audioExtensions, videoExtensions } from './config'
import { validPath } from './media'

describe('validPath', () => {
	it('accepts a media extension whatever its case', () => {
		expect(validPath('/tmp/interview.mp3')).toBe(true)
		expect(validPath('/tmp/interview.MP3')).toBe(true)
		expect(validPath('C:\\Users\\me\\call 17.8.2026.MOV')).toBe(true)
	})

	it('rejects anything else, including a name that merely ends with an extension', () => {
		expect(validPath('/tmp/notes.pdf')).toBe(false)
		expect(validPath('/tmp/notesmp3')).toBe(false)
		expect(validPath('/tmp/recording')).toBe(false)
	})

	it('shares its list with the backend, which decides whether an argument opens the app', () => {
		const rust = readFileSync(new URL('../../src-tauri/src/opened.rs', import.meta.url), 'utf8')
		const list = rust.slice(rust.indexOf('MEDIA_EXTENSIONS: '), rust.indexOf('];'))
		expect([...list.matchAll(/"(\w+)"/g)].map((match) => match[1])).toEqual([...videoExtensions, ...audioExtensions])
	})
})
