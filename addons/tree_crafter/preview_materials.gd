@tool
extends RefCounted

const BARK_SHADER := preload("res://addons/tree_crafter/shaders/preview_bark.gdshader")
const LEAF_SHADER := preload("res://addons/tree_crafter/shaders/preview_leaf.gdshader")
const SHADOW_SHADER := preload("res://addons/tree_crafter/shaders/preview_shadow.gdshader")
const BARK := "tree_bark"
const CANOPY_MASS := "tree_canopy_mass"
const CANOPY_SHADOW := "tree_canopy_shadow"
const LEAF_CARDS := "tree_leaf_cards"
const BUSH_OPAQUE := "tree_bush_opaque"
const SHADOWLESS: Array[String] = [LEAF_CARDS]
const SHADOW_ONLY: Array[String] = [CANOPY_SHADOW, CANOPY_MASS]
const BARK_SCALE := 1.0
const MACRO_SCALE := 0.25
const NOISE_SIZE_PX := 512
const RIDGE_ELONGATION := 4
const LEAF_TEX_PX := 256
const CANOPY_PROXY_BLEND := 0.5
const LOD2_CLUSTER_SCALE := 1.2
const LOD2_ALPHA_CUT := 0.25
const FULL_SWAY_HEIGHT_M := 32.0
const SWAY_HEIGHT_EXPONENT := 0.7

const BARK_PALETTES := {
	"bark_default": {"tint": Color(0.39, 0.31, 0.24, 1.0), "normal": 1.10, "macro": 0.28, "ridge": 0.25, "moss": 0.10},
	"bark_world_tree": {"tint": Color(0.34, 0.26, 0.19, 1.0), "normal": 1.25, "macro": 0.32, "ridge": 0.38, "moss": 0.22},
	"bark_redwood": {"tint": Color(0.36, 0.16, 0.11, 1.0), "normal": 1.65, "macro": 0.40, "ridge": 0.55, "moss": 0.04},
	"bark_conifer": {"tint": Color(0.36, 0.16, 0.11, 1.0), "normal": 1.65, "macro": 0.40, "ridge": 0.55, "moss": 0.04},
	"bark_swamp": {"tint": Color(0.20, 0.19, 0.15, 1.0), "normal": 1.60, "macro": 0.38, "ridge": 0.50, "moss": 0.52},
	"bark_weeping": {"tint": Color(0.20, 0.19, 0.15, 1.0), "normal": 1.60, "macro": 0.38, "ridge": 0.50, "moss": 0.52},
}

const LEAF_PALETTES := {
	"leaf_default": {
		"kind": "broadleaf",
		"low": Color(0.09, 0.33, 0.13),
		"high": Color(0.66, 0.86, 0.22),
		"back": Color(0.22, 0.30, 0.06),
		"stiff": 1.00,
		"drag": 0.00,
		"flutter": 1.00,
	},
	"leaf_world_tree": {
		"kind": "broadleaf",
		"low": Color(0.07, 0.28, 0.12),
		"high": Color(0.68, 0.88, 0.24),
		"back": Color(0.26, 0.34, 0.07),
		"stiff": 1.00,
		"drag": 0.00,
		"flutter": 1.00,
	},
	"leaf_conifer": {
		"kind": "conifer",
		"low": Color(0.04, 0.17, 0.10),
		"high": Color(0.26, 0.49, 0.21),
		"back": Color(0.09, 0.20, 0.07),
		"stiff": 1.35,
		"drag": 0.00,
		"flutter": 0.55,
	},
	"leaf_redwood": {
		"kind": "conifer",
		"low": Color(0.04, 0.17, 0.10),
		"high": Color(0.26, 0.49, 0.21),
		"back": Color(0.09, 0.20, 0.07),
		"stiff": 1.35,
		"drag": 0.00,
		"flutter": 0.55,
	},
	"leaf_weeping": {
		"kind": "weeping",
		"low": Color(0.06, 0.18, 0.13),
		"high": Color(0.40, 0.58, 0.32),
		"back": Color(0.14, 0.24, 0.11),
		"stiff": 0.90,
		"drag": 0.65,
		"flutter": 1.25,
	},
	"leaf_swamp": {
		"kind": "weeping",
		"low": Color(0.06, 0.18, 0.13),
		"high": Color(0.40, 0.58, 0.32),
		"back": Color(0.14, 0.24, 0.11),
		"stiff": 0.90,
		"drag": 0.65,
		"flutter": 1.25,
	},
}

var bark: ShaderMaterial
var leaf: ShaderMaterial
var leaf_instanced: ShaderMaterial
var leaf_instanced_lod2: ShaderMaterial
var canopy_shadow: ShaderMaterial

var _bark_cache: Dictionary = {}
var _leaf_cache: Dictionary = {}
var _tex_cache: Dictionary = {}


func _init() -> void:
	bark = ShaderMaterial.new()
	bark.resource_name = BARK
	bark.shader = BARK_SHADER
	bark.set_shader_parameter("bark_scale", BARK_SCALE)
	bark.set_shader_parameter("macro_scale", MACRO_SCALE)
	bark.set_shader_parameter("bark_normal", _bark_normal_texture())
	var broadleaf := _broadleaf_texture()
	_tex_cache["broadleaf"] = broadleaf
	_tex_cache["conifer"] = _conifer_texture()
	_tex_cache["weeping"] = _weeping_texture()
	leaf = ShaderMaterial.new()
	leaf.resource_name = LEAF_CARDS
	leaf.shader = LEAF_SHADER
	leaf.set_shader_parameter("leaf_tex", broadleaf)
	leaf.set_shader_parameter("proxy_blend", 0.0)
	leaf_instanced = leaf.duplicate() as ShaderMaterial
	leaf_instanced.set_shader_parameter("proxy_blend", CANOPY_PROXY_BLEND)
	leaf_instanced_lod2 = leaf_instanced.duplicate() as ShaderMaterial
	leaf_instanced_lod2.set_shader_parameter("cluster_scale", LOD2_CLUSTER_SCALE)
	leaf_instanced_lod2.set_shader_parameter("alpha_cut", LOD2_ALPHA_CUT)
	canopy_shadow = ShaderMaterial.new()
	canopy_shadow.resource_name = CANOPY_SHADOW
	canopy_shadow.shader = SHADOW_SHADER


static func bark_palette_ids() -> PackedStringArray:
	return PackedStringArray([
		"bark_default",
		"bark_world_tree",
		"bark_redwood",
		"bark_conifer",
		"bark_swamp",
		"bark_weeping",
	])


static func leaf_palette_ids() -> PackedStringArray:
	return PackedStringArray([
		"leaf_default",
		"leaf_world_tree",
		"leaf_conifer",
		"leaf_redwood",
		"leaf_weeping",
		"leaf_swamp",
	])


func for_surface(material_name: String, bark_palette := "", leaf_palette := "") -> Material:
	match material_name:
		BARK, BUSH_OPAQUE:
			return bark_for(bark_palette)
		LEAF_CARDS:
			return leaf_for(leaf_palette, false, false)
		CANOPY_SHADOW, CANOPY_MASS:
			return canopy_shadow
	return null


static func sway_stiffness(leaf_palette: String, height_m: float) -> float:
	var spec: Dictionary = LEAF_PALETTES.get(leaf_palette, LEAF_PALETTES["leaf_default"])
	var size_scale := minf(1.0, pow(maxf(height_m, 1.0) / FULL_SWAY_HEIGHT_M, SWAY_HEIGHT_EXPONENT))
	return float(spec["stiff"]) / size_scale


func bark_for(palette_id: String) -> ShaderMaterial:
	if not BARK_PALETTES.has(palette_id):
		return bark
	if _bark_cache.has(palette_id):
		return _bark_cache[palette_id]
	var spec: Dictionary = BARK_PALETTES[palette_id]
	var mat := bark.duplicate() as ShaderMaterial
	mat.resource_name = "%s_%s" % [BARK, palette_id]
	mat.set_shader_parameter("bark_tint", spec["tint"])
	mat.set_shader_parameter("bark_normal_strength", float(spec["normal"]))
	mat.set_shader_parameter("macro_albedo_contrast", float(spec["macro"]))
	mat.set_shader_parameter("ridge_contrast", float(spec["ridge"]))
	mat.set_shader_parameter("moss_amount", float(spec["moss"]))
	_bark_cache[palette_id] = mat
	return mat


func leaf_for(palette_id: String, instanced: bool, lod2: bool) -> ShaderMaterial:
	if not LEAF_PALETTES.has(palette_id):
		if not instanced:
			return leaf
		return leaf_instanced_lod2 if lod2 else leaf_instanced
	var key := "%s_%d_%d" % [palette_id, int(instanced), int(lod2)]
	if _leaf_cache.has(key):
		return _leaf_cache[key]
	var spec: Dictionary = LEAF_PALETTES[palette_id]
	var base := leaf if not instanced else (leaf_instanced_lod2 if lod2 else leaf_instanced)
	var mat := base.duplicate() as ShaderMaterial
	mat.resource_name = "%s_%s" % [LEAF_CARDS, key]
	mat.set_shader_parameter("leaf_tex", _texture_for_kind(str(spec["kind"])))
	mat.set_shader_parameter("shade_low", spec["low"])
	mat.set_shader_parameter("shade_high", spec["high"])
	mat.set_shader_parameter("backlight_colour", spec["back"])
	mat.set_shader_parameter("weeping_drag", float(spec["drag"]))
	mat.set_shader_parameter("flutter_scale", float(spec["flutter"]))
	_leaf_cache[key] = mat
	return mat


func _texture_for_kind(kind: String) -> ImageTexture:
	if _tex_cache.has(kind):
		return _tex_cache[kind]
	var tex: ImageTexture
	match kind:
		"conifer":
			tex = _conifer_texture()
		"weeping":
			tex = _weeping_texture()
		_:
			tex = _broadleaf_texture()
	_tex_cache[kind] = tex
	return tex


static func casts_shadow(material_name: String) -> bool:
	return not SHADOWLESS.has(material_name)


static func shadow_only(material_name: String) -> bool:
	return SHADOW_ONLY.has(material_name)


static func _bark_normal_texture() -> Texture2D:
	var noise := FastNoiseLite.new()
	noise.noise_type = FastNoiseLite.TYPE_CELLULAR
	noise.frequency = 0.02
	noise.fractal_type = FastNoiseLite.FRACTAL_FBM
	noise.fractal_octaves = 3
	var tex := NoiseTexture2D.new()
	tex.width = NOISE_SIZE_PX
	tex.height = NOISE_SIZE_PX / RIDGE_ELONGATION
	tex.seamless = true
	tex.as_normal_map = true
	tex.bump_strength = 6.0
	tex.generate_mipmaps = true
	tex.noise = noise
	return tex


static func _broadleaf_texture() -> ImageTexture:
	var img := Image.create(LEAF_TEX_PX, LEAF_TEX_PX, true, Image.FORMAT_RGBA8)
	img.fill(Color(0.75, 0.9, 0.6, 0.0))
	var base := Vector2(0.5, 1.02)
	var leaflets: Array[Dictionary] = []
	var rows := 7
	for r in rows:
		var dist := 0.16 + 0.80 * float(r) / float(rows - 1)
		var half := minf(1.15, atan2(0.47, dist * 0.92))
		var n := 3 + r + (1 if r > 2 else 0)
		for k in n:
			var id := r * 31 + k
			var ang := -PI * 0.5 + half * (2.0 * (float(k) + 0.5) / float(n) - 1.0) + 0.10 * (_hash01(id) - 0.5)
			var d := dist + 0.05 * (_hash01(id + 500) - 0.5)
			var c := base + Vector2.from_angle(ang) * d
			var length := 0.088 + 0.03 * _hash01(id + 1300)
			if c.x < 0.06 or c.x > 0.94 or c.y < 0.07:
				continue
			leaflets.append({"c": c, "a": ang + 0.7 * (_hash01(id + 900) - 0.5), "l": length, "w": length * 0.56, "v": 0.80 + 0.2 * _hash01(id + 1700)})
	var inv_px := 1.0 / float(LEAF_TEX_PX)
	for idx in range(leaflets.size() - 1, -1, -1):
		var lf: Dictionary = leaflets[idx]
		var c: Vector2 = lf["c"]
		var ang := float(lf["a"])
		var hl := float(lf["l"])
		var w := float(lf["w"])
		var v := float(lf["v"])
		var ca := cos(ang)
		var sa := sin(ang)
		var ex := absf(ca) * hl + absf(sa) * (w * 1.25)
		var ey := absf(sa) * hl + absf(ca) * (w * 1.25)
		var x0 := maxi(0, int(floorf((c.x - ex) * LEAF_TEX_PX)))
		var x1 := mini(LEAF_TEX_PX - 1, int(ceilf((c.x + ex) * LEAF_TEX_PX)))
		var y0 := maxi(0, int(floorf((c.y - ey) * LEAF_TEX_PX)))
		var y1 := mini(LEAF_TEX_PX - 1, int(ceilf((c.y + ey) * LEAF_TEX_PX)))
		var inv_hl := 1.0 / hl
		for y in range(y0, y1 + 1):
			var dy := (float(y) + 0.5) * inv_px - c.y
			for x in range(x0, x1 + 1):
				var dx := (float(x) + 0.5) * inv_px - c.x
				var rx := dx * ca + dy * sa
				var ux := rx * inv_hl
				if absf(ux) >= 1.0:
					continue
				var ry := -dx * sa + dy * ca
				var wy := w * (1.0 - 0.8 * ux * ux) * (1.0 - 0.3 * ux) * (1.0 + 0.16 * sin(ux * 9.0))
				if absf(ry) < wy:
					var shade := v * (0.86 if absf(ry) < wy * 0.1 else 1.0)
					img.set_pixel(x, y, Color(shade, shade, shade, 1.0))
	img.generate_mipmaps()
	return ImageTexture.create_from_image(img)


static func _conifer_texture() -> ImageTexture:
	var img := Image.create(LEAF_TEX_PX, LEAF_TEX_PX, true, Image.FORMAT_RGBA8)
	img.fill(Color(0.55, 0.75, 0.55, 0.0))
	var shoots: Array[Dictionary] = [
		{"a": Vector2(0.50, 0.99), "b": Vector2(0.49, 0.07), "n": 28, "len": 0.165, "w": 0.020},
		{"a": Vector2(0.50, 0.90), "b": Vector2(0.11, 0.62), "n": 18, "len": 0.135, "w": 0.018},
		{"a": Vector2(0.50, 0.86), "b": Vector2(0.89, 0.56), "n": 18, "len": 0.135, "w": 0.018},
		{"a": Vector2(0.49, 0.72), "b": Vector2(0.10, 0.36), "n": 18, "len": 0.135, "w": 0.018},
		{"a": Vector2(0.50, 0.68), "b": Vector2(0.88, 0.34), "n": 18, "len": 0.130, "w": 0.018},
		{"a": Vector2(0.49, 0.50), "b": Vector2(0.18, 0.16), "n": 14, "len": 0.120, "w": 0.017},
		{"a": Vector2(0.50, 0.46), "b": Vector2(0.82, 0.16), "n": 14, "len": 0.120, "w": 0.017},
		{"a": Vector2(0.49, 0.30), "b": Vector2(0.32, 0.08), "n": 10, "len": 0.105, "w": 0.015},
		{"a": Vector2(0.50, 0.28), "b": Vector2(0.68, 0.09), "n": 10, "len": 0.105, "w": 0.015},
	]
	var needles: Array[Dictionary] = []
	var id := 100
	for s in shoots:
		var a: Vector2 = s["a"]
		var b: Vector2 = s["b"]
		var dir := (b - a).normalized()
		var base_ang := dir.angle()
		var count := int(s["n"])
		for i in count:
			var t := float(i) / float(maxi(count - 1, 1))
			var stem_p := a.lerp(b, t)
			var taper := 1.0 - 0.38 * t
			for side: float in [-1.0, 1.0]:
				id += 1
				var ang := base_ang + side * (0.64 + 0.32 * (_hash01(id) - 0.5))
				var nlen := float(s["len"]) * taper * (0.82 + 0.38 * _hash01(id + 300))
				var c := stem_p + Vector2.from_angle(ang) * (nlen * 0.48)
				if c.x < 0.04 or c.x > 0.96 or c.y < 0.04 or c.y > 0.98:
					continue
				needles.append({"c": c, "a": ang, "hl": nlen * 0.5, "hw": float(s["w"]), "v": 0.72 + 0.28 * _hash01(id + 700)})
	var inv_px := 1.0 / float(LEAF_TEX_PX)
	for idx in range(needles.size() - 1, -1, -1):
		var needle: Dictionary = needles[idx]
		var c: Vector2 = needle["c"]
		var ang := float(needle["a"])
		var hl := float(needle["hl"])
		var hw := float(needle["hw"])
		var v := float(needle["v"])
		var ca := cos(ang)
		var sa := sin(ang)
		var ex := absf(ca) * hl + absf(sa) * hw
		var ey := absf(sa) * hl + absf(ca) * hw
		var x0 := maxi(0, int(floorf((c.x - ex) * LEAF_TEX_PX)))
		var x1 := mini(LEAF_TEX_PX - 1, int(ceilf((c.x + ex) * LEAF_TEX_PX)))
		var y0 := maxi(0, int(floorf((c.y - ey) * LEAF_TEX_PX)))
		var y1 := mini(LEAF_TEX_PX - 1, int(ceilf((c.y + ey) * LEAF_TEX_PX)))
		var inv_hl := 1.0 / hl
		for y in range(y0, y1 + 1):
			var dy := (float(y) + 0.5) * inv_px - c.y
			for x in range(x0, x1 + 1):
				var dx := (float(x) + 0.5) * inv_px - c.x
				var rx := dx * ca + dy * sa
				var ux := rx * inv_hl
				if absf(ux) >= 1.0:
					continue
				var ry := -dx * sa + dy * ca
				var wy := hw * (1.0 - 0.60 * maxf(ux, 0.0)) * (1.0 - 0.25 * ux * ux)
				if absf(ry) < wy:
					var shade := v * (0.78 + 0.22 * (ux * 0.5 + 0.5))
					img.set_pixel(x, y, Color(shade, shade, shade, 1.0))
	img.generate_mipmaps()
	return ImageTexture.create_from_image(img)


static func _weeping_texture() -> ImageTexture:
	var img := Image.create(LEAF_TEX_PX, LEAF_TEX_PX, true, Image.FORMAT_RGBA8)
	img.fill(Color(0.62, 0.76, 0.56, 0.0))
	var strands := 16
	var leaflets: Array[Dictionary] = []
	var id := 2000
	for s in strands:
		var u0 := 0.07 + 0.86 * float(s) / float(strands - 1) + 0.025 * (_hash01(id + s) - 0.5)
		var centre_bias := 1.0 - absf(u0 - 0.5) * 1.4
		var tip_v := clampf(0.03 + 0.34 * (1.0 - centre_bias) + 0.16 * _hash01(id + s * 17), 0.03, 0.48)
		var wave_amp := 0.014 + 0.014 * _hash01(id + s * 29)
		var wave_phase := _hash01(id + s * 43) * TAU
		var steps := 24
		for i in steps:
			var t := float(i) / float(steps - 1)
			var v := lerpf(0.99, tip_v, t)
			var u := u0 + sin(t * PI * 1.6 + wave_phase) * wave_amp
			var taper := 1.0 - 0.58 * t
			leaflets.append({"c": Vector2(u, v), "a": -PI * 0.5, "hl": 0.042, "hw": 0.011 * taper, "v": 0.70 + 0.14 * (1.0 - t)})
			for side: float in [-1.0, 1.0]:
				id += 1
				var ang := -PI * 0.5 + side * (0.24 + 0.18 * _hash01(id))
				var llen := (0.068 + 0.034 * _hash01(id + 200)) * taper
				var c := Vector2(u, v) + Vector2.from_angle(ang) * (llen * 0.45)
				if c.x < 0.03 or c.x > 0.97 or c.y < 0.03 or c.y > 0.98:
					continue
				leaflets.append({"c": c, "a": ang, "hl": llen * 0.5, "hw": 0.015 * taper, "v": 0.74 + 0.26 * _hash01(id + 500)})
	var inv_px := 1.0 / float(LEAF_TEX_PX)
	for idx in range(leaflets.size() - 1, -1, -1):
		var lf: Dictionary = leaflets[idx]
		var c: Vector2 = lf["c"]
		var ang := float(lf["a"])
		var hl := float(lf["hl"])
		var hw := float(lf["hw"])
		var shade := float(lf["v"])
		var ca := cos(ang)
		var sa := sin(ang)
		var ex := absf(ca) * hl + absf(sa) * hw
		var ey := absf(sa) * hl + absf(ca) * hw
		var x0 := maxi(0, int(floorf((c.x - ex) * LEAF_TEX_PX)))
		var x1 := mini(LEAF_TEX_PX - 1, int(ceilf((c.x + ex) * LEAF_TEX_PX)))
		var y0 := maxi(0, int(floorf((c.y - ey) * LEAF_TEX_PX)))
		var y1 := mini(LEAF_TEX_PX - 1, int(ceilf((c.y + ey) * LEAF_TEX_PX)))
		var inv_hl := 1.0 / hl
		var col := Color(shade, shade, shade, 1.0)
		for y in range(y0, y1 + 1):
			var dy := (float(y) + 0.5) * inv_px - c.y
			for x in range(x0, x1 + 1):
				var dx := (float(x) + 0.5) * inv_px - c.x
				var rx := dx * ca + dy * sa
				var ux := rx * inv_hl
				if absf(ux) >= 1.0:
					continue
				var ry := -dx * sa + dy * ca
				if absf(ry) < hw * (1.0 - ux * ux):
					img.set_pixel(x, y, col)
	img.generate_mipmaps()
	return ImageTexture.create_from_image(img)


static func _hash01(n: int) -> float:
	var x := sin(float(n) * 12.9898 + 4.1414) * 43758.5453
	return x - floorf(x)
