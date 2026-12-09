// Direction in xy, strength in z, turbulence in w.
instance uniform vec4 wind_primary = vec4(1.0, 0.0, 0.0, 0.0);
// Gust phase along and across the wind, branch phase, flutter phase.
instance uniform vec4 wind_phase = vec4(0.0);
// Gusts per metre, gust contrast, storm droop.
instance uniform vec4 wind_gust = vec4(0.0078125, 0.0, 0.0, 0.0);
instance uniform float sway_stiffness = 1.0;

vec3 soft_wave(vec3 cycles) {
	return smoothstep(0.0, 1.0, abs(fract(cycles + 0.5) * 2.0 - 1.0));
}

vec3 world_offset_to_local(mat4 model, vec3 offset) {
	vec3 lengths_sq = vec3(dot(model[0].xyz, model[0].xyz), dot(model[1].xyz, model[1].xyz), dot(model[2].xyz, model[2].xyz));
	return (transpose(mat3(model)) * offset) / max(lengths_sq, vec3(1e-8));
}

float gust_at(vec3 world_pos) {
	vec2 dir = wind_primary.xy;
	float along = (dot(world_pos.xz, dir) + world_pos.y * 0.22) * wind_gust.x - wind_phase.x;
	float across = dot(world_pos.xz, vec2(-dir.y, dir.x)) * wind_gust.x * 0.45 - wind_phase.y;
	vec3 wave = soft_wave(vec3(along, along * 2.0 + across, 0.0));
	return mix(1.0, 1.35 * mix(0.65, 1.0, 0.65 * wave.x + 0.35 * wave.y), wind_gust.y);
}

vec3 limb_sway(vec3 anchor, float weight, float phase, float gust) {
	float strength = wind_primary.z;
	if (strength <= 1e-4 || weight <= 1e-4) {
		return vec3(0.0);
	}
	vec2 dir = wind_primary.xy;
	vec2 side = vec2(-dir.y, dir.x);
	float give = 1.0 / max(sway_stiffness, 0.25);
	float force = (0.18 * strength + 0.82 * strength * strength) * gust * give;
	vec2 push = dir * (force * weight * weight * 1.85);
	float lift = 0.0;

	float branch = max(weight - 0.08, 0.0);
	if (branch > 0.0) {
		float spread = phase + dot(anchor, vec3(0.013, 0.009, 0.017));
		vec3 swing = soft_wave(vec3(
			wind_phase.z * (163.0 / 1024.0) + spread,
			wind_phase.z * (280.0 / 1024.0) + spread * 2.0,
			wind_phase.z * (115.0 / 1024.0) + spread + 0.25
		)) * 2.0 - 1.0;
		float branch_force = force * mix(0.35, 1.0, wind_primary.w) * branch;
		push += (dir * (swing.x * 0.70 + swing.y * 0.30) + side * (swing.z * 0.42)) * (branch_force * 1.25);
		lift = swing.y * branch_force * 0.22 - wind_gust.z * strength * strength * branch * 0.35 * give;
	}
	float drop = dot(push, push) / (2.0 * mix(3.5, 22.0, weight));
	return vec3(push.x, lift - drop, push.y);
}
