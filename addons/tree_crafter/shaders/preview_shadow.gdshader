shader_type spatial;

#include "res://addons/tree_crafter/shaders/tree_wind.gdshaderinc"

void vertex() {
	vec3 rest = (MODEL_MATRIX * vec4(VERTEX, 1.0)).xyz;
	VERTEX += world_offset_to_local(MODEL_MATRIX, limb_sway(rest, COLOR.r, COLOR.g, gust_at(rest)));
}
