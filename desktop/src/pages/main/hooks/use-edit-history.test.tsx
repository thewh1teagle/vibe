// @vitest-environment jsdom

import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { useRef, useState } from 'react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import type { Segment } from '~/lib/transcript'
import type { Job } from './queue-types'
import { useEditHistory } from './use-edit-history'
import { useJobEdits } from './use-job-edits'

const mocks = vi.hoisted(() => ({ toast: Object.assign(vi.fn(), { dismiss: vi.fn() }), disk: {} as Record<string, unknown>, writes: [] as (() => void)[] }))
vi.mock('sonner', () => ({ toast: mocks.toast }))
vi.mock('~/lib/transcripts-store', () => {
	// Each write waits to be let through, so a test decides how slow the disk is.
	const write = (key: string) => (path: string, value: unknown) =>
		new Promise<boolean>((resolve) => mocks.writes.push(() => ((mocks.disk[`${path}:${key}`] = value), resolve(true))))
	const lines = write('segments')
	return {
		updateTranscriptSegments: (path: string, value: unknown, names?: unknown) =>
			lines(path, value).then((written) => {
				if (names) mocks.disk[`${path}:names`] = names
				return written
			}),
		updateTranscriptSpeakerNames: write('names'),
	}
})

const segments: Segment[] = [
	{ start: 0, stop: 100, text: 'One', speaker: 0, words: [{ start: 0, stop: 100, text: ' One' }] },
	{ start: 130, stop: 210, text: 'Two', speaker: 1, words: [{ start: 130, stop: 210, text: ' Two' }] },
	{ start: 250, stop: 300, text: 'Three', speaker: 0 },
]
const first = { id: 'a', name: 'Call', status: 'done', segments, savedPath: '/a' } as unknown as Job

let job: Job
let history: ReturnType<typeof useEditHistory>
let replace: (next: Job) => void
const onRestore = vi.fn()

function Harness({ enabled = true }: { enabled?: boolean }) {
	const [jobs, setJobs] = useState([first])
	const jobsRef = useRef(jobs)
	const tail = useRef<Promise<unknown>>(Promise.resolve())
	const commit = (next: Job[]) => {
		jobsRef.current = next
		setJobs(next)
	}
	const queue = useJobEdits({
		jobsRef,
		commit,
		patch: () => undefined,
		serializeProjectOperation: (_, operation) => {
			const current = tail.current.then(operation)
			tail.current = current
			return current
		},
	})
	job = jobs[0]
	replace = (next) => commit([next])
	history = useEditHistory({ job, queue, enabled, onRestore })
	return (
		<>
			<input />
			<textarea />
			<textarea data-untouched="" />
		</>
	)
}

const press = (init: KeyboardEventInit = {}, target: Element | Window = window) =>
	act(async () => fireEvent.keyDown(target, { key: 'z', code: 'KeyZ', metaKey: true, ...init }))
const edit = (next: Segment[], deleted = false) => act(async () => history.setSegments(next, { deleted }))
const reworded = (at: number, text: string) => job.segments.map((segment, index) => (index === at ? { ...segment, text } : segment))
const without = (at: number) => job.segments.filter((_, index) => index !== at)

beforeEach(() => {
	vi.clearAllMocks()
	mocks.disk = {}
	mocks.writes = []
})
afterEach(() => {
	cleanup()
	document.body.innerHTML = ''
})

it('returns a deleted line exactly as it was', async () => {
	render(<Harness />)
	await edit(without(1), true)
	expect(job.segments).toHaveLength(2)
	await press()
	expect(job.segments).toBe(segments)
	expect(onRestore).toHaveBeenLastCalledWith(1)
	await press({ shiftKey: true })
	expect(job.segments).toEqual([segments[0], segments[2]])
})

it('steps back and forth through edits, deletes and speakers in order', async () => {
	render(<Harness />)
	await edit(reworded(0, 'Uno'))
	await edit(without(1), true)
	await act(async () => history.renameSpeaker(0, ' Dana '))
	await edit(job.segments.map((segment) => ({ ...segment, speaker: 1 })))
	const final = job
	await press({ ctrlKey: true, metaKey: false })
	expect(job.segments.map((segment) => segment.speaker)).toEqual([0, 0])
	expect(job.speakerNames).toEqual({ 0: 'Dana' })
	await press()
	expect(job.speakerNames).toEqual({})
	await press()
	expect(job.segments.map((segment) => segment.text)).toEqual(['Uno', 'Two', 'Three'])
	await press()
	expect(job.segments).toBe(segments)
	expect((await press()) as unknown).toBe(true)
	for (let count = 0; count < 4; count++) await press({ shiftKey: true })
	expect(job).toEqual(final)
	await press()
	await edit(reworded(0, 'New'))
	const branched = job.segments
	await press({ shiftKey: true })
	expect(job.segments).toBe(branched)
})

it('undoes only its own line from the toast', async () => {
	render(<Harness />)
	await edit(without(1), true)
	const undo = mocks.toast.mock.lastCall?.[1].action.onClick as () => void
	await edit(reworded(0, 'Uno'))
	expect(mocks.toast.dismiss).toHaveBeenCalled()
	await act(async () => undo())
	expect(job.segments[0].text).toBe('Uno')
	await press()
	await act(async () => undo())
	expect(job.segments).toBe(segments)
})

it('leaves undo to a field being typed in, a dialog and a transcript that cannot be edited', async () => {
	const { rerender, container } = render(<Harness />)
	await edit(without(1), true)
	const [typed, untouched] = container.querySelectorAll('textarea')
	expect((await press({}, container.querySelector('input')!)) as unknown).toBe(true)
	await press({}, typed)
	rerender(<Harness enabled={false} />)
	await press()
	rerender(<Harness />)
	const dialog = document.createElement('div')
	dialog.setAttribute('role', 'dialog')
	document.body.append(dialog)
	await press()
	dialog.remove()
	await press({ key: 'w', code: 'KeyZ' })
	expect(job.segments).toHaveLength(2)
	// Nothing was typed in a line's editor that just opened, so the key reaches the last change.
	expect((await press({ key: 'ז' }, untouched)) as unknown).toBe(false)
	expect(job.segments).toBe(segments)
})

it('drops its changes once the transcript was replaced', async () => {
	render(<Harness />)
	await edit(without(1), true)
	const other = [{ start: 0, stop: 50, text: 'Again' }]
	await act(async () => replace({ ...job, segments: other }))
	await press()
	expect(job.segments).toBe(other)
})

it('saves every step in order, so the file ends on what is on screen', async () => {
	render(<Harness />)
	await edit(without(1), true)
	await press()
	expect(mocks.writes).toHaveLength(1)
	while (mocks.writes.length) await act(async () => mocks.writes.pop()?.())
	expect(mocks.disk['/a:segments']).toBe(segments)
})

it('never steps from the lines of a new run back into the changes of the old one', async () => {
	render(<Harness />)
	await edit(reworded(0, 'Old edit'))
	await act(async () => replace({ ...job, segments: [...segments], textRun: 1 }))
	await edit(reworded(0, 'New edit'))
	const edited = job.segments
	await press()
	await press()
	expect(job.segments[0].text).toBe('One')
	await press({ shiftKey: true })
	expect(job.segments).toBe(edited)
})

const merge = (from: number, into: number, name = '') => act(async () => history.mergeSpeakers(1, from, into, name))

it('merges two speakers and takes lines and names back in one step', async () => {
	render(<Harness />)
	await act(async () => history.renameSpeaker(0, 'Dana'))
	await merge(1, 0, ' Typed ')
	const merged = job
	expect(job.segments.map((segment) => segment.speaker)).toEqual([0, 0, 0])
	expect(job.speakerNames).toEqual({ 0: 'Dana' })
	await press()
	expect(job.segments).toBe(segments)
	expect(job.speakerNames).toEqual({ 0: 'Dana', 1: 'Typed' })
	expect(onRestore).toHaveBeenLastCalledWith(1)
	await press({ shiftKey: true })
	expect(job).toEqual(merged)
	while (mocks.writes.length) await act(async () => mocks.writes.shift()?.())
	expect(mocks.disk).toEqual({ '/a:segments': merged.segments, '/a:names': merged.speakerNames })
})

it('undoes only the merge from its toast, then the name typed for it', async () => {
	render(<Harness />)
	await merge(1, 0, ' Dana ')
	expect(job.speakerNames).toEqual({ 0: 'Dana' })
	await act(async () => mocks.toast.mock.lastCall?.[1].action.onClick())
	expect(job.segments).toBe(segments)
	expect(job.speakerNames).toEqual({ 1: 'Dana' })
	expect(mocks.toast.dismiss).toHaveBeenCalledTimes(1)
	await press()
	expect(job.speakerNames).toEqual({})
})

it('undoes chained merges one at a time', async () => {
	render(<Harness />)
	await edit(job.segments.map((segment, index) => ({ ...segment, speaker: index })))
	const three = job.segments
	await merge(2, 1)
	await merge(1, 0)
	expect(job.segments.map((segment) => segment.speaker)).toEqual([0, 0, 0])
	await press()
	expect(job.segments.map((segment) => segment.speaker)).toEqual([0, 1, 1])
	await press()
	expect(job.segments).toBe(three)
})

it('remembers merges of an unfinished file for the lines still to come, until they are undone', async () => {
	render(<Harness />)
	const resume = { state: 's', time: 3, progress: 10, settings: '', lines: 3 }
	await act(async () => replace({ ...job, status: 'cancelled', resume, segments: segments.map((segment, index) => ({ ...segment, speaker: index })) }))
	await merge(2, 1)
	await merge(1, 0)
	expect(job.resume).toEqual({ ...resume, merged: { 1: 0, 2: 0 } })
	await press()
	expect(job.resume).toEqual({ ...resume, merged: { 2: 1 } })
	await press()
	expect(job.resume?.merged).toBeUndefined()
})
