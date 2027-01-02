/** Shared by every scene: the uniforms, soft noise, and the logo's own colours. */
const common = `
precision highp float;
uniform vec2 size; uniform float time; uniform float dark; uniform float scale;
float hash(vec2 p) { p = fract(p * vec2(123.34, 456.21)); p += dot(p, p + 45.32); return fract(p.x * p.y); }
float noise(vec2 p) {
	vec2 i = floor(p), f = fract(p); f = f * f * (3. - 2. * f);
	return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x), mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), f.x), f.y);
}
float fbm(vec2 p) { float v = 0., a = .5; for (int i = 0; i < 4; i++) { v += a * noise(p); p = p * 2.03 + 17.; a *= .5; } return v; }
const vec3 blue = vec3(.298, .553, .965), iris = vec3(.427, .486, .937), violet = vec3(.557, .424, .902), gold = vec3(1., .80, .34);
vec3 ink(float x) { x = clamp(x, 0., 1.); return x < .5 ? mix(blue, iris, x * 2.) : mix(iris, violet, x * 2. - 1.); }
/* Quiet where the words are. */
float clearing(vec2 uv) { vec2 d = (uv - vec2(.5, .5)) / vec2(.46, .46); return smoothstep(.5, 1.25, length(d)); }
/* Light is added on a dark page and laid as tint on a white one. */
void show(vec3 c, float a) {
	a = clamp(a, 0., 1.);
	float grain = (hash(gl_FragCoord.xy + fract(time)) - .5) * .025;
	gl_FragColor = vec4(clamp(c + grain, 0., 1.) * a, a);
}
`

/** The logo's circle, spreading outwards like a voice in a quiet room. */
const halo = `${common}
void main() {
	vec2 uv = gl_FragCoord.xy / size;
	vec2 p = (gl_FragCoord.xy * 2. - size) / size.y;
	float wide = max(size.x / size.y, 1.);
	float d = length(p - vec2(0., .06));
	float t = time * .045;
	float a = 0., edge = 0.;
	for (int i = 0; i < 5; i++) {
		float k = fract(t + float(i) / 5.);
		float r = .35 + k * (wide + .55);
		float life = smoothstep(0., .25, k) * (1. - smoothstep(.6, 1., k));
		a += (1. - smoothstep(r - .012, r + .012, d)) * smoothstep(r - .75, r, d) * life;
		edge += exp(-abs(d - r) * 110.) * life;
	}
	vec3 c = ink(uv.x * .75 + (1. - uv.y) * .35);
	c = mix(c, vec3(1.), edge * .35 * dark);
	show(c, (a * mix(.32, .46, dark) + edge * mix(.20, .42, dark)) * mix(.28, 1., clearing(uv)));
}`

/** Soft evening air in the logo's colours, with a few of its small golden lights. */
const sky = `${common}
float lights(vec2 css, float cell, float rate) {
	vec2 id = floor(css / cell);
	float h = hash(id);
	vec2 at = (vec2(hash(id + 3.1), hash(id + 7.7)) * .7 + .15) * cell;
	vec2 d = abs(css - id * cell - at);
	float blink = pow(max(0., sin(time * (.25 + h * .4) + h * 40.)), 6.);
	float star = exp(-length(d) * .9) + .55 * exp(-(d.x * .22 + d.y * 2.4)) + .55 * exp(-(d.y * .22 + d.x * 2.4));
	return step(1. - rate, hash(id + 11.3)) * blink * star;
}
void main() {
	vec2 uv = gl_FragCoord.xy / size;
	vec2 p = (gl_FragCoord.xy * 2. - size) / size.y;
	float t = time * .05;
	vec2 q = vec2(fbm(p * .55 + t), fbm(p * .55 - t + 9.));
	float air = fbm(p * .6 + q * 1.5 + vec2(t, -t * .6));
	float body = smoothstep(.28, .78, air);
	float side = length((uv - vec2(.5, .48)) * vec2(1., 1.15));
	float a = body * smoothstep(.12, .62, side) + .12 * smoothstep(.2, .7, side);
	vec3 c = ink(uv.x * .7 + q.x * .5);
	c = mix(c, mix(c, vec3(1.), .35), smoothstep(.55, .85, air) * dark);
	float s = lights(gl_FragCoord.xy / scale, 150., .5) * clearing(uv);
	a *= mix(.62, .72, dark);
	show(mix(c, gold, clamp(s * 1.6, 0., 1.)), max(a, s));
}`

/** A still field of small dots that lights up where a slow breath passes. */
const field = `${common}
void main() {
	vec2 css = gl_FragCoord.xy / scale;
	float cell = 18.;
	vec2 id = floor(css / cell), inside = fract(css / cell) - .5;
	vec2 screen = size / scale;
	vec2 uv = (id + .5) * cell / screen;
	vec2 p = ((id + .5) * cell * 2. - screen) / screen.y;
	float t = time * .10;
	float lift = smoothstep(.42, .78, fbm(p * .75 + vec2(t, -t * .5)) + .08 * sin(t * 3. + p.x));
	float quiet = mix(.0, 1., clearing(uv));
	float r = .05 + .20 * lift * quiet;
	float dot_ = smoothstep(r + .05, r - .04, length(inside));
	show(ink(uv.x * .8 + lift * .2), dot_ * mix(.22, .95, lift) * mix(.25, 1., quiet));
}`

/** `sharp` scenes have fine detail and need the screen's own resolution. */
export const scenes = {
	halo: { fragment: halo, sharp: true },
	sky: { fragment: sky, sharp: true },
	field: { fragment: field, sharp: true },
}

export type Scene = keyof typeof scenes
