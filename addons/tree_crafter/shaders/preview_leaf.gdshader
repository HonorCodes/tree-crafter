shader_type spatial;
render_mode cull_disabled, diffuse_burley, specular_disabled;

#include "res://addons/tree_crafter/shaders/tree_wind.gdshaderinc"

uniform sampler2D leaf_tex : source_color, filter_linear_mipmap, repeat_disable;
uniform float alpha_cut = 0.32;
uniform float proxy_blend : hint_range(0.0, 1.0) = 0.5;
uniform vec3 shade_low : source_color = vec3(0.09, 0.33, 0.13);
uniform vec3 shade_high : source_color = vec3(0.66, 0.86, 0.22);
uniform vec3 backlight_colour : source_color = vec3(0.22, 0.30, 0.06);
uniform float cluster_scale = 1.0;
uniform float weeping_drag : hint_range(0.0, 2.0) = 0.0;
uniform float flutter_scale : hint_range(0.0, 2.0) = 1.0;

varying vec3 world_nrm;
varying float variation;

vec3 octahedral_normal(vec2 oct) {
	vec3 n = vec3(oct.x, 1.0 - abs(oct.x) - abs(oct.y), oct.y);
	float fold = max(-n.y, 0.0);
	n.x += n.x >= 0.0 ? -fold : fold;
	n.z += n.z >= 0.0 ? -fold : fold;
	return normalize(n);
}

void vertex() {
	float instanced = step(1e-4, dot(INSTANCE_CUSTOM.xy, INSTANCE_CUSTOM.xy));
	variation = mix(0.5, clamp(floor(INSTANCE_CUSTOM.w) / 31.0, 0.0, 1.0), instanced);
	float limb_weight = mix(COLOR.r, clamp(INSTANCE_CUSTOM.z, 0.0, 1.0), instanced);
	float limb_phase = mix(COLOR.g, clamp(fract(INSTANCE_CUSTOM.w) / 0.9375, 0.0, 1.0), instanced);

	VERTEX *= cluster_scale;
	NORMAL = normalize(mix(NORMAL, octahedral_normal(INSTANCE_CUSTOM.xy), proxy_blend * instanced));

	vec3 rest = (MODEL_MATRIX * vec4(VERTEX, 1.0)).xyz;
	vec3 anchor = mix(rest, MODEL_MATRIX[3].xyz, instanced);
	float gust = gust_at(anchor);
	vec3 sway = limb_sway(anchor, limb_weight, limb_phase, gust);

	float strength = wind_primary.z;
	vec2 dir = wind_primary.xy;
	vec2 side = vec2(-dir.y, dir.x);
	float card = mix(COLOR.b, COLOR.g, instanced) + variation * 1.7 + dot(rest, vec3(0.31, 0.23, 0.29));
	vec3 shake = soft_wave(vec3(
		wind_phase.w * (163.0 / 1024.0) + card,
		wind_phase.w * (299.0 / 1024.0) + card * 1.41,
		wind_phase.w * (197.0 / 1024.0) + card * 0.83 + 0.25
	)) * 2.0 - 1.0;
	float amount = (0.035 * strength + 0.16 * strength * strength) * gust * flutter_scale
		* (COLOR.a + COLOR.r * 0.35 * instanced) * max(limb_weight, 0.20);
	vec2 flutter_xz = dir * (shake.x * 0.65) + side * (shake.y * 0.55);
	vec3 flutter = vec3(flutter_xz.x, shake.z * 0.45, flutter_xz.y) * amount;
	vec2 drag = dir * (weeping_drag * strength * strength * gust * COLOR.a);
	flutter += vec3(drag.x, min(dot(drag, drag) * 0.18, 0.45), drag.y);

	world_nrm = normalize(normalize(MODEL_NORMAL_MATRIX * NORMAL) + vec3(sway.x, 0.0, sway.z) * 0.05 + flutter * 0.05);
	VERTEX += world_offset_to_local(MODEL_MATRIX, sway + flutter);
}

void fragment() {
	vec4 t = texture(leaf_tex, UV);
	float up = smoothstep(-0.7, 0.7, normalize(world_nrm).y);
	float jitter = 0.80 + 0.22 * variation + 0.12 * clamp(COLOR.b, 0.0, 1.0);
	vec3 shade = mix(shade_low, shade_high, up) * jitter;
	ALBEDO = t.rgb * shade;
	ALPHA = t.a;
	ALPHA_SCISSOR_THRESHOLD = alpha_cut;
	if (!FRONT_FACING) {
		NORMAL = -NORMAL;
	}
	ROUGHNESS = 1.0;
	BACKLIGHT = backlight_colour;
}
