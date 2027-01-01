// Runs inside the app frame, before the app: puts it in the state worth looking at, then keeps
// telling the board where the marked elements are. The board draws the arrows.
;(() => {
	const scene = window.__scene
	const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
	const problems = []
	let done = false

	localStorage.clear()
	if (scene.lang) localStorage.setItem('PARAGLIDE_LOCALE', scene.lang)
	for (const [key, value] of Object.entries(scene.storage ?? {})) localStorage.setItem(key, typeof value === 'string' ? value : JSON.stringify(value))

	// App settings by their key in app_config.json, e.g. {"general.theme": "dark"}.
	if (scene.settings) localStorage.setItem('mock-tauri-store:app_config.json', JSON.stringify(scene.settings))

	const visible = (element) => {
		const box = element.getBoundingClientRect()
		return box.width > 0 && box.height > 0
	}
	/** `text=Export` is the smallest visible element with that text, `label=Record` an icon by its accessible name; anything else is a CSS selector. */
	function find(target) {
		if (target.startsWith('label=')) return [...document.querySelectorAll('[aria-label],[title]')].find((element) => visible(element) && [element.ariaLabel, element.title].includes(target.slice(6)))
		if (!target.startsWith('text=')) return [...document.querySelectorAll(target)].find(visible)
		const text = target.slice(5)
		const matches = [...document.querySelectorAll('body *')].filter((element) => visible(element) && element.textContent.includes(text))
		return matches.find((element) => ![...element.children].some((child) => matches.includes(child)) && element.tagName !== 'SCRIPT')
	}
	async function until(target, ms) {
		for (let waited = 0; waited < ms; waited += 50) {
			const element = find(target)
			if (element) return element
			await sleep(50)
		}
	}
	function press(element) {
		const options = { bubbles: true, cancelable: true, composed: true, button: 0, pointerType: 'mouse', isPrimary: true }
		element.dispatchEvent(new PointerEvent('pointerdown', options))
		element.dispatchEvent(new MouseEvent('mousedown', options))
		element.focus?.()
		element.dispatchEvent(new PointerEvent('pointerup', options))
		element.dispatchEvent(new MouseEvent('mouseup', options))
		element.dispatchEvent(new MouseEvent('click', options))
	}
	async function step(line) {
		const [verb, ...rest] = line.split(' ')
		const argument = rest.join(' ')
		if (verb === 'wait') return sleep(Number(argument))
		if (verb === 'key') {
			const keys = argument.split('+')
			const key = keys.pop()
			const has = (name) => keys.includes(name)
			const init = { key, code: key.length === 1 ? `Key${key.toUpperCase()}` : key, metaKey: has('Meta'), ctrlKey: has('Control'), shiftKey: has('Shift'), altKey: has('Alt') }
			const target = document.activeElement ?? document.body
			target.dispatchEvent(new KeyboardEvent('keydown', { ...init, bubbles: true, cancelable: true }))
			target.dispatchEvent(new KeyboardEvent('keyup', { ...init, bubbles: true, cancelable: true }))
			return
		}
		const [target, value] = argument.split(' << ')
		// Before the change the element may not exist, and that is the point.
		const element = await until(target, scene.side === 'after' ? 6000 : 2500)
		if (!element) {
			if (scene.side === 'after') problems.push(`not found: ${line}`)
			return
		}
		if (verb === 'click') press(element)
		if (verb === 'type') {
			const proto = element instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement
			element.focus()
			Object.getOwnPropertyDescriptor(proto.prototype, 'value').set.call(element, value)
			element.dispatchEvent(new Event('input', { bubbles: true }))
		}
		await sleep(150)
	}

	const marks = (scene.marks ?? []).map((mark, index) => ({ ...mark, index })).filter((mark) => (mark.side ?? 'after') === scene.side)
	function report() {
		const rects = marks.map((mark) => {
			const box = find(mark.at)?.getBoundingClientRect()
			return box ? { index: mark.index, x: box.x, y: box.y, w: box.width, h: box.height } : { index: mark.index, missing: true }
		})
		parent.postMessage({ scene: scene.id, side: scene.side, done, rects, problems }, '*')
	}
	/** `"fake": {"transcribe": {"reject": {...}}}` decides what a Tauri command answers, to show failures. */
	function fake() {
		const tauri = window.__TAURI_INTERNALS__, real = tauri?.invoke
		if (!real) return problems.push('no Tauri mock to fake')
		tauri.invoke = (command, ...rest) => {
			const answer = scene.fake[command]
			if (!answer) return real.call(tauri, command, ...rest)
			return 'reject' in answer ? Promise.reject(answer.reject) : Promise.resolve(answer.resolve)
		}
	}
	addEventListener('load', async () => {
		if (scene.fake) { await sleep(700); fake() }
		for (const line of ['wait 700', ...(scene.steps ?? []), ...(scene[`${scene.side}Steps`] ?? [])]) await step(line)
		await sleep(250)
		for (const mark of marks) if (!(await until(mark.at, 5000))) problems.push(`arrow target not found (${scene.side}): ${mark.at}`)
		done = true
		report()
		setInterval(report, 250)
	})
})()
