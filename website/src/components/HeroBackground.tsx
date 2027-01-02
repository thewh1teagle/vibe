import { useEffect, useRef } from 'react'
import { scenes, type Scene } from './hero-scenes'

const FRAME = 1000 / 30

const vertex = 'attribute vec2 at; void main() { gl_Position = vec4(at, 0., 1.); }'

function compile(gl: WebGLRenderingContext, fragment: string) {
	const program = gl.createProgram()
	for (const [type, source] of [
		[gl.VERTEX_SHADER, vertex],
		[gl.FRAGMENT_SHADER, fragment],
	] as const) {
		const shader = gl.createShader(type)
		if (!shader) return null
		gl.shaderSource(shader, source)
		gl.compileShader(shader)
		if (import.meta.env.DEV && !gl.getShaderParameter(shader, gl.COMPILE_STATUS)) console.error(gl.getShaderInfoLog(shader))
		gl.attachShader(program, shader)
	}
	gl.linkProgram(program)
	return gl.getProgramParameter(program, gl.LINK_STATUS) ? program : null
}

/**
 * The moving light behind the hero. Drawn on the graphics card at a modest resolution and 30 frames a
 * second, only while it is on screen; one still frame for people who ask for less motion, and plain
 * background where there is no WebGL.
 */
export default function HeroBackground({ scene }: { scene: Scene }) {
	const ref = useRef<HTMLCanvasElement>(null)

	useEffect(() => {
		const canvas = ref.current
		const gl = canvas?.getContext('webgl', { antialias: false, powerPreference: 'low-power', premultipliedAlpha: true })
		if (!canvas || !gl) return
		const { fragment, sharp } = scenes[scene]
		const program = compile(gl, fragment)
		if (!program) return

		gl.useProgram(program)
		const buffer = gl.createBuffer()
		gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
		gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW)
		gl.enableVertexAttribArray(0)
		gl.vertexAttribPointer(gl.getAttribLocation(program, 'at'), 2, gl.FLOAT, false, 0, 0)
		const uniform = (name: string) => gl.getUniformLocation(program, name)
		const [size, time, dark, scale] = [uniform('size'), uniform('time'), uniform('dark'), uniform('scale')]

		const still = matchMedia('(prefers-reduced-motion: reduce)')
		let frame = 0
		let last = -Infinity
		let visible = true

		function draw(now: number) {
			gl!.uniform2f(size, canvas!.width, canvas!.height)
			gl!.uniform1f(time, still.matches ? 12 : 12 + now / 1000)
			gl!.uniform1f(dark, document.documentElement.classList.contains('dark') ? 1 : 0)
			gl!.uniform1f(scale, canvas!.width / canvas!.clientWidth)
			gl!.drawArrays(gl!.TRIANGLES, 0, 3)
		}
		function loop(now: number) {
			frame = requestAnimationFrame(loop)
			if (now - last < FRAME - 2) return
			last = now
			draw(now)
		}
		function play() {
			cancelAnimationFrame(frame)
			if (still.matches) draw(0)
			else if (visible) frame = requestAnimationFrame(loop)
		}

		const sizes = new ResizeObserver(() => {
			const ratio = sharp ? Math.min(devicePixelRatio, 2) : 0.75
			canvas.width = Math.max(1, Math.round(canvas.clientWidth * ratio))
			canvas.height = Math.max(1, Math.round(canvas.clientHeight * ratio))
			gl.viewport(0, 0, canvas.width, canvas.height)
			draw(still.matches ? 0 : performance.now())
		})
		const views = new IntersectionObserver(([entry]) => {
			visible = entry.isIntersecting
			play()
		})
		const themes = new MutationObserver(() => still.matches && draw(0))
		sizes.observe(canvas)
		views.observe(canvas)
		themes.observe(document.documentElement, { attributeFilter: ['class'] })
		still.addEventListener('change', play)

		return () => {
			cancelAnimationFrame(frame)
			sizes.disconnect()
			views.disconnect()
			themes.disconnect()
			still.removeEventListener('change', play)
			gl.deleteProgram(program)
			gl.deleteBuffer(buffer)
		}
	}, [scene])

	return <canvas key={scene} ref={ref} aria-hidden className="hero-background pointer-events-none absolute inset-0 -z-10 size-full" />
}
