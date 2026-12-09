shader_type spatial;

#include "res://addons/tree_crafter/shaders/tree_wind.gdshaderinc"

uniform vec4 bark_tint : source_color = vec4(0.39, 0.31, 0.24, 1.0);
uniform sampler2D bark_albedo : source_color, hint_default_white, filter_linear_mipmap, repeat_enable;
uniform sampler2D bark_normal : hint_normal, filter_linear_mipmap, repeat_enable;
uniform float bark_scale = 1.0;
uniform float macro_scale = 0.25;
uniform float bark_normal_strength : hint_range(0.0, 4.0) = 1.0;
uniform float macro_normal_strength : hint_range(0.0, 4.0) = 0.6;
uniform float macro_albedo_contrast : hint_range(0.0, 1.0) = 0.25;
uniform float junction_tile_m = 2.0;
uniform float junction_sharpness : hint_range(0.5, 4.0) = 1.0;
uniform float roughness_value : hint_range(0.0, 1.0) = 0.92;
uniform float ridge_contrast : hint_range(0.0, 1.0) = 0.0;
uniform float moss_amount : hint_range(0.0, 1.0) = 0.0;
uniform vec3 moss_colour : source_color = vec3(0.14, 0.24, 0.09);

varying vec3 world_pos;
varying vec3 world_nrm;
varying vec3 rest_pos;
varying vec3 rest_nrm;
varying float junction;

void vertex() {
	rest_pos = (MODEL_MATRIX * vec4(VERTEX, 1.0)).xyz;
	rest_nrm = normalize(MODEL_NORMAL_MATRIX * NORMAL);
	vec3 sway = limb_sway(rest_pos, COLOR.r, COLOR.g, gust_at(rest_pos));
	vec2 tilt = sway.xz * (0.08 * COLOR.r);
	world_pos = rest_pos + sway;
	world_nrm = normalize(rest_nrm + vec3(tilt.x * rest_nrm.y, -dot(rest_nrm.xz, tilt), tilt.y * rest_nrm.y));
	VERTEX += world_offset_to_local(MODEL_MATRIX, sway);
	junction = COLOR.b;
}

mat3 uv_basis(vec3 n, vec3 pos, vec2 uv) {
	vec3 pos_x = dFdx(pos);
	vec3 pos_y = dFdy(pos);
	vec2 uv_x = dFdx(uv);
	vec2 uv_y = dFdy(uv);
	float winding = uv_x.x * uv_y.y - uv_x.y * uv_y.x < 0.0 ? -1.0 : 1.0;
	vec3 along_u = (pos_x * uv_y.y - pos_y * uv_x.y) * winding;
	vec3 along_v = (pos_y * uv_x.x - pos_x * uv_y.x) * winding;
	vec3 tangent = along_u - n * dot(n, along_u);
	tangent *= inversesqrt(max(dot(tangent, tangent), 1e-16));
	vec3 bitangent = cross(n, tangent);
	return mat3(tangent, dot(bitangent, along_v) < 0.0 ? -bitangent : bitangent, n);
}

vec3 unpack_normal(vec4 texel, float strength) {
	vec2 xy = texel.xy * 2.0 - 1.0;
	float z = sqrt(max(1.0 - dot(xy, xy), 0.0));
	return normalize(vec3(xy * strength, z));
}

vec3 blend_detail(vec3 base, vec3 detail) {
	return normalize(vec3(base.xy + detail.xy, base.z * detail.z));
}

vec3 bark_tangent_normal(vec2 uv) {
	vec3 fine = unpack_normal(texture(bark_normal, uv * bark_scale), bark_normal_strength);
	vec3 macro = unpack_normal(texture(bark_normal, uv * macro_scale), macro_normal_strength);
	return blend_detail(macro, fine);
}

vec3 bark_albedo_at(vec2 uv) {
	vec3 fine = texture(bark_albedo, uv * bark_scale).rgb;
	vec3 macro = texture(bark_albedo, uv * macro_scale).rgb;
	return mix(fine, fine * (0.5 + macro), macro_albedo_contrast);
}

vec3 triplanar_weights(vec3 n) {
	vec3 w = pow(abs(n), vec3(4.0));
	return w / max(w.x + w.y + w.z, 1e-5);
}

vec3 world_bark_normal(vec3 p, vec3 n) {
	vec3 w = triplanar_weights(n);
	vec3 tx = bark_tangent_normal(p.zy / junction_tile_m);
	vec3 ty = bark_tangent_normal(p.xz / junction_tile_m);
	vec3 tz = bark_tangent_normal(p.xy / junction_tile_m);
	vec3 nx = vec3(tx.z * n.x, tx.y + n.y, tx.x + n.z);
	vec3 ny = vec3(ty.x + n.x, ty.z * n.y, ty.y + n.z);
	vec3 nz = vec3(tz.x + n.x, tz.y + n.y, tz.z * n.z);
	return normalize(nx * w.x + ny * w.y + nz * w.z);
}

vec3 world_bark_albedo(vec3 p, vec3 n) {
	vec3 w = triplanar_weights(n);
	return bark_albedo_at(p.zy / junction_tile_m) * w.x
		+ bark_albedo_at(p.xz / junction_tile_m) * w.y
		+ bark_albedo_at(p.xy / junction_tile_m) * w.z;
}

void fragment() {
	vec3 n_world = normalize(world_nrm);
	float blend = pow(clamp(junction, 0.0, 1.0), junction_sharpness);
	blend = blend * blend * (3.0 - 2.0 * blend);

	vec3 n_rest = normalize(rest_nrm);
	vec3 axis_n = normalize(uv_basis(n_world, world_pos, UV) * bark_tangent_normal(UV));
	vec3 world_n = normalize(world_bark_normal(rest_pos, n_rest) + n_world - n_rest);
	vec3 bark_n = normalize(mix(axis_n, world_n, blend));

	vec3 a = mix(bark_albedo_at(UV), world_bark_albedo(rest_pos, n_rest), blend);
	float furrow = clamp(1.0 - max(dot(bark_n, n_world), 0.0), 0.0, 1.0);
	a *= mix(1.0, 1.0 - 0.65 * sqrt(furrow), ridge_contrast);
	float moss_mask = smoothstep(0.45, 0.88, n_world.y) * moss_amount;

	ALBEDO = mix(bark_tint.rgb * a, moss_colour * a, moss_mask);
	ROUGHNESS = roughness_value;
	NORMAL = normalize((VIEW_MATRIX * vec4(bark_n, 0.0)).xyz);
}
