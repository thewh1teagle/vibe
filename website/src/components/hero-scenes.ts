/** Shared by every scene: the uniforms, soft noise, and the colours, a warm voice against a cool room. */
const common = `
precision highp float;
uniform vec2 size; uniform float time; uniform float dark; uniform float scale;
float hash(vec2 p) { p = fract(p * vec2(123.34, 456.21)); p += dot(p, p + 45.32); return fract(p.x * p.y); }
float noise(vec2 p) {
	vec2 i = floor(p), f = fract(p); f = f * f * (3. - 2. * f);
	return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x), mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), f.x), f.y);
}
float fbm(vec2 p) { float v = 0., a = .5; for (int i = 0; i < 4; i++) { v += a * noise(p); p = p * 2.03 + 17.; a *= .5; } return v; }
const vec3 blue = vec3(.20, .36, 1.), coral = vec3(1., .38, .26), gold = vec3(1., .74, .36), ice = vec3(.55, .82, 1.);
/* Quiet where the words are. */
float clearing(vec2 uv) { vec2 d = (uv - vec2(.5, .5)) / vec2(.46, .46); return smoothstep(.5, 1.25, length(d)); }
/* Light is added on a dark page and laid as tint on a white one. */
void show(vec3 c, float a) {
	a = clamp(a, 0., 1.);
	float grain = (hash(gl_FragCoord.xy + fract(time)) - .5) * .025;
	gl_FragColor = vec4(clamp(c + grain, 0., 1.) * a, a);
}
`

const silk = `${common}
void main() {
	vec2 uv = gl_FragCoord.xy / size;
	vec2 p = (gl_FragCoord.xy * 2. - size) / size.y;
	float t = time * .11;
	vec2 q = vec2(p.x * .62, p.y * 1.15 + .25 * sin(p.x * .7 + t));
	for (int i = 1; i < 6; i++) {
		float k = float(i);
		q.x += .52 / k * cos(k * 1.9 * q.y + t * 1.3 + k);
		q.y += .46 / k * cos(k * 1.4 * q.x - t + k * 1.7);
	}
	float fold = sin(q.x * 1.6 + q.y * 2.4);
	float sheen = pow(1. - abs(fold), 5.);
	float body = .5 + .5 * sin(q.y * 1.7 - q.x + 1.);
	float warm = smoothstep(.25, .85, uv.x + .25 * sin(q.y + t));
	vec3 c = mix(blue, coral, warm);
	c = mix(c, mix(ice, gold, warm), sheen * .8);
	float a = (body * body * .55 + sheen * .75) * mix(.07, 1., clearing(uv));
	show(mix(c, c * 1.1, dark), a * mix(.62, .85, dark));
}`

const field = `${common}
void main() {
	vec2 css = gl_FragCoord.xy / scale;
	float cell = 15.;
	vec2 id = floor(css / cell), inside = fract(css / cell) - .5;
	vec2 screen = size / scale;
	vec2 uv = (id + .5) * cell / screen;
	vec2 p = ((id + .5) * cell * 2. - screen) / screen.y;
	float t = time * .35;
	float far = length((p - vec2(0., .1)) * vec2(.8, 1.));
	float drift = fbm(p * 1.1 + vec2(t * .25, -t * .15));
	float ripple = .5 + .5 * sin(far * 7. - t * 3.2 + drift * 7.);
	float lift = ripple * smoothstep(.2, .75, drift + .12);
	float r = .05 + .36 * lift * mix(.15, 1., clearing(uv));
	float dot_ = smoothstep(r + .07, r - .03, length(inside));
	vec3 c = mix(blue, coral, smoothstep(.3, .75, uv.x * .7 + drift * .5));
	c = mix(c, mix(ice, gold, uv.x), lift * lift * .6 * dark);
	show(c, dot_ * mix(.16, 1., lift) * mix(.85, 1., dark) * mix(.4, 1., clearing(uv)));
}`

const dawn = `${common}
void main() {
	vec2 uv = gl_FragCoord.xy / size;
	vec2 p = (gl_FragCoord.xy * 2. - size) / size.y;
	float t = time * .12;
	float wide = max(size.x / size.y, 1.);
	float radius = 1.9 * wide;
	vec2 heart = vec2(0., -radius - .62);
	float d = length(p - heart) - radius;
	float along = atan(p.x - heart.x, p.y - heart.y) * radius;
	float breath = fbm(vec2(along * 1.3 + t, t * 1.5));
	float rays = fbm(vec2(along * 3.2 - t * .8, d * .7 - t * 1.6));
	float rim = exp(-abs(d) * 55.) * (.55 + .8 * breath);
	float air = exp(-max(d, 0.) * mix(2.1, 3.4, breath)) * step(0., d) * (.25 + 1.1 * breath * rays * 1.7);
	float under = exp(min(d, 0.) * 7.) * step(d, 0.) * .32;
	float fall = exp(-pow(abs(p.x) / (wide * .78), 2.6));
	float warm = smoothstep(-.9, .9, p.x / wide + (breath - .5) * 1.6);
	vec3 c = mix(blue, coral, warm);
	c = mix(c, mix(ice, gold, warm), clamp(rim * .9 + air * .25, 0., 1.));
	show(c, (rim * 1.1 + air + under) * fall * mix(.75, 1., dark) * mix(.35, 1., smoothstep(.62, .2, uv.y)));
}`

/** `sharp` scenes have fine detail and need the screen's own resolution. */
export const scenes = {
	silk: { fragment: silk, sharp: false },
	field: { fragment: field, sharp: true },
	dawn: { fragment: dawn, sharp: false },
}

export type Scene = keyof typeof scenes
