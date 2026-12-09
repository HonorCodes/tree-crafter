@tool
extends VBoxContainer

const PreviewMaterials := preload("res://addons/tree_crafter/preview_materials.gd")

const INSTANCE_FLOATS := 16
const GROUND_STEP_M := 2.0
const MEADOW_COLOUR := Color(0.16, 0.25, 0.10)
const RIDGE_SOIL_COLOUR := Color(0.25, 0.18, 0.11)
const HIGH_MOUND_COLOUR := Color(0.21, 0.20, 0.12)
const FIGURE_HEIGHT_M := 1.80
const WIND_DIRECTION := Vector2(0.8660254, 0.5)
const WIND_PHASE_WRAP := 1024.0
const GUSTS_PER_M := 1.0 / 128.0
const SWAY_CULL_MARGIN_M := 6.0

var _materials: RefCounted
var _viewport_container: SubViewportContainer
var _subviewport: SubViewport
var _world_root: Node3D
var _camera: Camera3D
var _sun: DirectionalLight3D
var _tree_holder: Node3D
var _ground_mesh_instance: MeshInstance3D
var _figure_holder: Node3D
var _grid_mesh_instance: MeshInstance3D

var _lod_selector: OptionButton
var _ground_toggle: CheckBox
var _figure_toggle: CheckBox
var _wireframe_toggle: CheckBox
var _sun_slider: HSlider
var _wind_slider: HSlider
var _stats_label: Label
var _warning_label: Label
var _busy_label: Label

var _orbit_target := Vector3(0.0, 24.0, 0.0)
var _orbit_yaw := 0.62
var _orbit_pitch := 0.22
var _orbit_distance := 115.0
var _dragging_orbit := false
var _dragging_pan := false

var _current_bake: Dictionary = {}
var _current_lod := 0
var _deltas: Array[Dictionary] = []
var _tree_height_m := 72.0
var _trunk_radius_m := 3.2
var _tree_origin := Vector3.ZERO
var _max_ground_raise_m := 0.0
var _wind_strength := 0.0
var _wind_phase := Vector4.ZERO
var _busy_since_usec := 0
var _is_baking := false


func _ready() -> void:
	_materials = PreviewMaterials.new()
	size_flags_horizontal = Control.SIZE_EXPAND_FILL
	size_flags_vertical = Control.SIZE_EXPAND_FILL
	add_theme_constant_override("separation", 4)
	_build_toolbar()
	_build_viewport()
	_build_footer()
	_update_camera_transform()


func _process(delta: float) -> void:
	if _wind_strength > 0.0 and is_visible_in_tree():
		_advance_wind(delta)
	if _is_baking and _busy_label != null:
		var secs := float(Time.get_ticks_usec() - _busy_since_usec) / 1000000.0
		_busy_label.text = "Baking preview... %.1fs" % secs


func set_viewport_active(active: bool) -> void:
	if _subviewport == null:
		return
	if DisplayServer.get_name() == "headless":
		_subviewport.render_target_update_mode = SubViewport.UPDATE_DISABLED
		return
	_subviewport.render_target_update_mode = SubViewport.UPDATE_WHEN_VISIBLE if active else SubViewport.UPDATE_DISABLED


func set_baking_state(baking: bool) -> void:
	_is_baking = baking
	_busy_since_usec = Time.get_ticks_usec()
	if _busy_label != null:
		_busy_label.visible = baking
		if baking:
			_busy_label.text = "Baking preview... 0.0s"


func show_error(message: String) -> void:
	set_baking_state(false)
	if _warning_label != null:
		_warning_label.text = message
		_warning_label.modulate = Color(1.0, 0.48, 0.42)
		_warning_label.visible = not message.is_empty()


func get_subviewport() -> SubViewport:
	return _subviewport


func get_tree_holder() -> Node3D:
	return _tree_holder


func get_ground_mesh() -> MeshInstance3D:
	return _ground_mesh_instance


func get_scale_figure() -> Node3D:
	return _figure_holder


func get_max_ground_raise_m() -> float:
	return _max_ground_raise_m


func load_bake_result(result: Dictionary, auto_frame := false) -> Dictionary:
	var load_t0 := Time.get_ticks_usec()
	set_baking_state(false)
	if not bool(result.get("ok", false)):
		show_error(str(result.get("error", "Bake failed.")))
		return {"ok": false, "error": str(result.get("error", "Bake failed."))}

	_current_bake = result.duplicate(true)
	var out_dir := str(result["out_dir"])
	var is_site := str(result.get("mode", "site")) == "site" and FileAccess.file_exists(out_dir.path_join("sites/preview/site.json"))

	var site_doc := {}
	var body_dir := out_dir
	var site_dir := ""
	if is_site:
		site_dir = out_dir.path_join("sites/preview")
		site_doc = _read_json_dict(site_dir.path_join("site.json"))
		var rel_body := str(site_doc.get("body", "")).trim_suffix("/")
		if rel_body.is_empty():
			show_error("Baked site.json did not specify a body folder.")
			return {"ok": false, "error": "Missing body folder in site.json"}
		body_dir = out_dir.path_join(rel_body)

	var body_doc := _read_json_dict(body_dir.path_join("body.json"))
	if body_doc.is_empty():
		show_error("Baked body.json could not be read from %s" % body_dir)
		return {"ok": false, "error": "Missing body.json"}

	_deltas = []
	if is_site:
		_deltas = _load_hpch_deltas(out_dir.path_join("ground"))
	_max_ground_raise_m = _compute_max_delta(_deltas)

	_tree_origin = _parse_vec3(site_doc.get("origin", [0.0, 0.0, 0.0])) if is_site else Vector3.ZERO
	var yaw_deg := float(site_doc.get("yaw_deg", 0.0))
	var site_scale := float(site_doc.get("scale", 1.0))
	_tree_height_m = maxf(1.0, float(body_doc.get("height_m", result.get("height_m", 72.0))) * site_scale)
	_trunk_radius_m = maxf(0.15, float(body_doc.get("trunk_base_radius_m", _tree_height_m / 20.0)) * site_scale)

	var bark_palette := str(result.get("palette_bark", ""))
	var leaf_palette := str(result.get("palette_leaf", ""))
	if bark_palette.is_empty() or leaf_palette.is_empty():
		var sp_res: Variant = body_doc.get("species_resolved")
		if sp_res is Dictionary and (sp_res as Dictionary).has("palette"):
			var pal := (sp_res as Dictionary)["palette"] as Dictionary
			if bark_palette.is_empty():
				bark_palette = str(pal.get("bark", "bark_default"))
			if leaf_palette.is_empty():
				leaf_palette = str(pal.get("leaf", "leaf_default"))

	_rebuild_ground_mesh()
	_rebuild_tree_nodes(out_dir, body_dir, site_dir, site_doc, body_doc, yaw_deg, site_scale, bark_palette, leaf_palette)
	_rebuild_scale_figure()

	var load_ms := float(Time.get_ticks_usec() - load_t0) / 1000.0
	var cli_ms := float(result.get("cli_ms", 0.0))
	var total_ms := cli_ms + load_ms
	_update_hud(body_doc, out_dir, cli_ms, load_ms, total_ms)

	if auto_frame:
		frame_full_tree()
	elif _subviewport != null and DisplayServer.get_name() != "headless":
		_subviewport.render_target_update_mode = SubViewport.UPDATE_ONCE
		set_viewport_active(is_visible_in_tree())

	return {
		"ok": true,
		"cli_ms": cli_ms,
		"load_ms": load_ms,
		"total_ms": total_ms,
		"height_m": _tree_height_m,
		"max_ground_raise_m": _max_ground_raise_m,
	}


func frame_full_tree() -> void:
	_orbit_target = _tree_origin + Vector3(0.0, _tree_height_m * 0.44, 0.0)
	_orbit_pitch = 0.16
	_orbit_distance = maxf(6.0, _tree_height_m * 1.32)
	_update_camera_transform()


func frame_base_and_roots() -> void:
	var focus_h := clampf(_trunk_radius_m * 1.6, 1.5, 16.0)
	_orbit_target = _tree_origin + Vector3(_trunk_radius_m * 0.4, focus_h, 0.0)
	_orbit_pitch = 0.24
	_orbit_distance = clampf(_trunk_radius_m * 8.5 + 8.0, 7.0, 140.0)
	_update_camera_transform()


func frame_canopy() -> void:
	_orbit_target = _tree_origin + Vector3(0.0, _tree_height_m * 0.68, 0.0)
	_orbit_pitch = 0.22
	_orbit_distance = maxf(5.0, _tree_height_m * 0.92)
	_update_camera_transform()


func set_camera_angles(yaw_rad: float, pitch_rad: float, distance_m := -1.0) -> void:
	_orbit_yaw = yaw_rad
	_orbit_pitch = clampf(pitch_rad, -1.35, 1.42)
	if distance_m > 0.0:
		_orbit_distance = clampf(distance_m, 1.5, 1800.0)
	_update_camera_transform()


func build_standalone_preview_node() -> Node3D:
	if _tree_holder == null:
		return null
	var copy := _tree_holder.duplicate() as Node3D
	copy.name = "TreeCrafterPreview"
	_apply_wind(copy, 0.0)
	return copy


func set_wind_strength(strength: float) -> void:
	_wind_strength = clampf(strength, 0.0, 1.0)
	if _wind_slider != null:
		_wind_slider.set_value_no_signal(_wind_strength)
	_apply_wind(_tree_holder, _wind_strength)


func _advance_wind(delta: float) -> void:
	var gust_rate := lerpf(2.0, 19.0, _wind_strength) * GUSTS_PER_M
	var rates := Vector4(gust_rate, gust_rate * 0.12, lerpf(0.8, 3.9, _wind_strength), lerpf(6.0, 32.0, _wind_strength))
	_wind_phase = (_wind_phase + rates * delta).posmod(WIND_PHASE_WRAP)
	_apply_wind(_tree_holder, _wind_strength)


func _apply_wind(holder: Node3D, strength: float) -> void:
	if holder == null:
		return
	var turbulence := lerpf(0.12, 1.0, pow(strength, 0.85))
	var primary := Vector4(WIND_DIRECTION.x, WIND_DIRECTION.y, strength, turbulence)
	var gust := Vector4(GUSTS_PER_M, lerpf(0.40, 1.0, sqrt(strength)), strength * strength, 0.0)
	for child in holder.get_children():
		if child is GeometryInstance3D:
			child.set_instance_shader_parameter("wind_primary", primary)
			child.set_instance_shader_parameter("wind_phase", _wind_phase)
			child.set_instance_shader_parameter("wind_gust", gust)


func _build_toolbar() -> void:
	var bar := HFlowContainer.new()
	bar.add_theme_constant_override("h_separation", 6)
	bar.add_theme_constant_override("v_separation", 4)
	add_child(bar)

	var btn_full := Button.new()
	btn_full.text = "Frame Tree"
	btn_full.tooltip_text = "Frame the entire tree silhouette."
	btn_full.pressed.connect(frame_full_tree)
	bar.add_child(btn_full)

	var btn_roots := Button.new()
	btn_roots.text = "Base & Roots"
	btn_roots.tooltip_text = "Zoom into basal flare, surface roots, ground displacement, and 1.8 m scale figure."
	btn_roots.pressed.connect(frame_base_and_roots)
	bar.add_child(btn_roots)

	var btn_canopy := Button.new()
	btn_canopy.text = "Canopy"
	btn_canopy.tooltip_text = "Focus camera on upper boughs and foliage clusters."
	btn_canopy.pressed.connect(frame_canopy)
	bar.add_child(btn_canopy)

	bar.add_child(VSeparator.new())

	var lod_lbl := Label.new()
	lod_lbl.text = "LOD:"
	bar.add_child(lod_lbl)

	_lod_selector = OptionButton.new()
	_lod_selector.add_item("LOD 0 (Near)", 0)
	_lod_selector.add_item("LOD 1 (Mid)", 1)
	_lod_selector.add_item("LOD 2 (Far)", 2)
	_lod_selector.selected = 0
	_lod_selector.item_selected.connect(_on_lod_changed)
	bar.add_child(_lod_selector)

	_ground_toggle = CheckBox.new()
	_ground_toggle.text = "Ground"
	_ground_toggle.button_pressed = true
	_ground_toggle.toggled.connect(func(on: bool) -> void:
		if _ground_mesh_instance != null:
			_ground_mesh_instance.visible = on
		if _grid_mesh_instance != null:
			_grid_mesh_instance.visible = on
	)
	bar.add_child(_ground_toggle)

	_figure_toggle = CheckBox.new()
	_figure_toggle.text = "1.8m Figure"
	_figure_toggle.button_pressed = true
	_figure_toggle.toggled.connect(func(on: bool) -> void:
		if _figure_holder != null:
			_figure_holder.visible = on
	)
	bar.add_child(_figure_toggle)

	_wireframe_toggle = CheckBox.new()
	_wireframe_toggle.text = "Wireframe"
	_wireframe_toggle.toggled.connect(func(on: bool) -> void:
		if _subviewport != null:
			_subviewport.debug_draw = Viewport.DEBUG_DRAW_WIREFRAME if on else Viewport.DEBUG_DRAW_DISABLED
	)
	bar.add_child(_wireframe_toggle)

	bar.add_child(VSeparator.new())

	var sun_lbl := Label.new()
	sun_lbl.text = "Sun:"
	bar.add_child(sun_lbl)

	_sun_slider = HSlider.new()
	_sun_slider.min_value = 0.0
	_sun_slider.max_value = 360.0
	_sun_slider.step = 1.0
	_sun_slider.value = 38.0
	_sun_slider.custom_minimum_size = Vector2(90.0, 0.0)
	_sun_slider.size_flags_vertical = Control.SIZE_SHRINK_CENTER
	_sun_slider.tooltip_text = "Rotate directional sunlight azimuth."
	_sun_slider.value_changed.connect(func(deg: float) -> void:
		if _sun != null:
			_sun.rotation_degrees = Vector3(-48.0, deg, 0.0)
	)
	bar.add_child(_sun_slider)

	var wind_lbl := Label.new()
	wind_lbl.text = "Wind:"
	bar.add_child(wind_lbl)

	_wind_slider = HSlider.new()
	_wind_slider.min_value = 0.0
	_wind_slider.max_value = 1.0
	_wind_slider.step = 0.01
	_wind_slider.custom_minimum_size = Vector2(90.0, 0.0)
	_wind_slider.size_flags_vertical = Control.SIZE_SHRINK_CENTER
	_wind_slider.tooltip_text = "Sway the tree, from calm to storm."
	_wind_slider.value_changed.connect(set_wind_strength)
	bar.add_child(_wind_slider)

	var spacer := Control.new()
	spacer.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	bar.add_child(spacer)

	_busy_label = Label.new()
	_busy_label.text = "Baking preview..."
	_busy_label.modulate = Color(0.95, 0.80, 0.35)
	_busy_label.visible = false
	bar.add_child(_busy_label)


func _build_viewport() -> void:
	_viewport_container = SubViewportContainer.new()
	_viewport_container.stretch = true
	_viewport_container.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_viewport_container.size_flags_vertical = Control.SIZE_EXPAND_FILL
	_viewport_container.custom_minimum_size = Vector2(420.0, 360.0)
	_viewport_container.focus_mode = Control.FOCUS_CLICK
	_viewport_container.gui_input.connect(_on_viewport_gui_input)
	add_child(_viewport_container)

	_subviewport = SubViewport.new()
	_subviewport.own_world_3d = true
	_subviewport.msaa_3d = Viewport.MSAA_4X
	_subviewport.render_target_update_mode = SubViewport.UPDATE_DISABLED if DisplayServer.get_name() == "headless" else SubViewport.UPDATE_WHEN_VISIBLE
	_viewport_container.add_child(_subviewport)

	_world_root = Node3D.new()
	_world_root.name = "PreviewWorld"
	_subviewport.add_child(_world_root)

	var sky_mat := ProceduralSkyMaterial.new()
	sky_mat.sky_top_color = Color(0.24, 0.43, 0.72)
	sky_mat.sky_horizon_color = Color(0.67, 0.78, 0.88)
	sky_mat.ground_horizon_color = Color(0.45, 0.49, 0.44)
	sky_mat.ground_bottom_color = Color(0.20, 0.22, 0.18)
	var sky := Sky.new()
	sky.sky_material = sky_mat
	var env := Environment.new()
	env.background_mode = Environment.BG_SKY
	env.sky = sky
	env.ambient_light_source = Environment.AMBIENT_SOURCE_SKY
	env.ambient_light_energy = 0.72
	env.tonemap_mode = Environment.TONE_MAPPER_FILMIC
	env.fog_enabled = true
	env.fog_light_color = Color(0.62, 0.73, 0.84)
	env.fog_density = 0.0006
	env.fog_sky_affect = 0.22
	var world_env := WorldEnvironment.new()
	world_env.environment = env
	_world_root.add_child(world_env)

	_sun = DirectionalLight3D.new()
	_sun.rotation_degrees = Vector3(-48.0, 38.0, 0.0)
	_sun.light_energy = 1.0
	_sun.light_color = Color(1.0, 0.97, 0.91)
	_sun.shadow_enabled = true
	_sun.directional_shadow_max_distance = 650.0
	_world_root.add_child(_sun)

	_ground_mesh_instance = MeshInstance3D.new()
	_ground_mesh_instance.name = "DisplacedGround"
	_world_root.add_child(_ground_mesh_instance)

	_grid_mesh_instance = MeshInstance3D.new()
	_grid_mesh_instance.name = "ReferenceGrid"
	_world_root.add_child(_grid_mesh_instance)

	_tree_holder = Node3D.new()
	_tree_holder.name = "BakedTree"
	_world_root.add_child(_tree_holder)

	_figure_holder = Node3D.new()
	_figure_holder.name = "ScaleFigure"
	_world_root.add_child(_figure_holder)

	_camera = Camera3D.new()
	_camera.fov = 52.0
	_camera.near = 0.25
	_camera.far = 4500.0
	_world_root.add_child(_camera)
	_camera.make_current()

	_rebuild_ground_mesh()
	_rebuild_scale_figure()


func _build_footer() -> void:
	_stats_label = Label.new()
	_stats_label.text = "Select a species and click Live Preview to bake."
	_stats_label.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	_stats_label.modulate = Color(0.82, 0.87, 0.90)
	add_child(_stats_label)

	_warning_label = Label.new()
	_warning_label.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	_warning_label.visible = false
	add_child(_warning_label)


func _on_lod_changed(idx: int) -> void:
	_current_lod = clampi(idx, 0, 2)
	if not _current_bake.is_empty():
		load_bake_result(_current_bake, false)


func _on_viewport_gui_input(event: InputEvent) -> void:
	if event is InputEventMouseButton:
		var mb := event as InputEventMouseButton
		if mb.button_index == MOUSE_BUTTON_LEFT:
			if mb.shift_pressed:
				_dragging_pan = mb.pressed
				_dragging_orbit = false
			else:
				_dragging_orbit = mb.pressed
				_dragging_pan = false
		elif mb.button_index == MOUSE_BUTTON_RIGHT:
			_dragging_orbit = mb.pressed
		elif mb.button_index == MOUSE_BUTTON_MIDDLE:
			_dragging_pan = mb.pressed
		elif mb.button_index == MOUSE_BUTTON_WHEEL_UP and mb.pressed:
			_orbit_distance = clampf(_orbit_distance * 0.88, 1.5, 1800.0)
			_update_camera_transform()
		elif mb.button_index == MOUSE_BUTTON_WHEEL_DOWN and mb.pressed:
			_orbit_distance = clampf(_orbit_distance * 1.14, 1.5, 1800.0)
			_update_camera_transform()
	elif event is InputEventMouseMotion:
		var mm := event as InputEventMouseMotion
		if _dragging_orbit:
			_orbit_yaw -= mm.relative.x * 0.0065
			_orbit_pitch = clampf(_orbit_pitch + mm.relative.y * 0.0065, -1.35, 1.42)
			_update_camera_transform()
		elif _dragging_pan:
			var pan_scale := _orbit_distance * 0.0016
			var right := _camera.global_basis.x
			var up := _camera.global_basis.y
			_orbit_target -= right * (mm.relative.x * pan_scale)
			_orbit_target += up * (mm.relative.y * pan_scale)
			_update_camera_transform()


func _update_camera_transform() -> void:
	if _camera == null:
		return
	var cos_p := cos(_orbit_pitch)
	var offset := Vector3(
		sin(_orbit_yaw) * cos_p,
		sin(_orbit_pitch),
		cos(_orbit_yaw) * cos_p
	) * _orbit_distance
	_camera.position = _orbit_target + offset
	_camera.look_at(_orbit_target, Vector3.UP)
	if _sun != null:
		_sun.directional_shadow_max_distance = clampf(_orbit_distance * 3.0 + _tree_height_m * 1.5, 250.0, 2200.0)


func _rebuild_tree_nodes(
	out_dir: String,
	body_dir: String,
	site_dir: String,
	site_doc: Dictionary,
	body_doc: Dictionary,
	yaw_deg: float,
	site_scale: float,
	bark_palette: String,
	leaf_palette: String
) -> void:
	for child in _tree_holder.get_children():
		_tree_holder.remove_child(child)
		child.free()

	_tree_holder.position = _tree_origin
	var body_basis := Basis(Vector3.UP, deg_to_rad(yaw_deg)).scaled(Vector3.ONE * site_scale)
	var body_xf := Transform3D(body_basis, Vector3.ZERO)

	var body_glb := body_dir.path_join("body_lod%d.glb" % _current_lod)
	var body_parts := _load_glb_parts(body_glb)
	var has_lod_leaves := false
	for part in body_parts:
		if str(part["material"]) == PreviewMaterials.LEAF_CARDS:
			has_lod_leaves = true
		_tree_holder.add_child(_create_part_mesh(part, body_xf, bark_palette, leaf_palette))

	var canopy_dict: Dictionary = body_doc.get("canopy", {}) if body_doc.get("canopy") is Dictionary else {}
	var canopy_instances: Array = canopy_dict.get("instances", [])
	var has_instanced := not canopy_instances.is_empty()

	if _current_lod == 2 and not has_instanced and not has_lod_leaves:
		var lod1_parts := _load_glb_parts(body_dir.path_join("body_lod1.glb"))
		for part in lod1_parts:
			if str(part["material"]) == PreviewMaterials.LEAF_CARDS:
				_tree_holder.add_child(_create_part_mesh(part, body_xf, bark_palette, leaf_palette))

	if has_instanced:
		var proto_map := {}
		for proto: Dictionary in canopy_dict.get("prototypes", []):
			proto_map[str(proto.get("id", ""))] = proto
		for inst: Dictionary in canopy_instances:
			var proto_id := str(inst.get("prototype", ""))
			if not proto_map.has(proto_id):
				continue
			var proto_doc: Dictionary = proto_map[proto_id]
			var proto_rel := str(proto_doc.get("lod0_file" if _current_lod == 0 else "lod1_file", ""))
			var proto_path := out_dir.path_join(proto_rel)
			var inst_path := body_dir.path_join(str(inst.get("file", "")))
			var count_key := "count" if _current_lod == 0 else ("lod1_count" if _current_lod == 1 else "lod2_count")
			var target_count := int(inst.get(count_key, 0))
			var mmi := _create_canopy_multimesh(proto_id, proto_path, inst_path, target_count, body_xf, leaf_palette)
			if mmi != null:
				_tree_holder.add_child(mmi)

	if not site_dir.is_empty() and bool(site_doc.get("site_roots", false)):
		var roots_glb := site_dir.path_join("roots_lod%d.glb" % _current_lod)
		for part in _load_glb_parts(roots_glb):
			_tree_holder.add_child(_create_part_mesh(part, Transform3D.IDENTITY, bark_palette, leaf_palette))

	var stiffness := PreviewMaterials.sway_stiffness(leaf_palette, _tree_height_m)
	for child: GeometryInstance3D in _tree_holder.get_children():
		child.extra_cull_margin = SWAY_CULL_MARGIN_M
		child.set_instance_shader_parameter("sway_stiffness", stiffness)
	_apply_wind(_tree_holder, _wind_strength)


func _create_part_mesh(part: Dictionary, xf: Transform3D, bark_palette: String, leaf_palette: String) -> MeshInstance3D:
	var mi := MeshInstance3D.new()
	mi.name = str(part["node"])
	mi.mesh = part["mesh"]
	mi.transform = xf
	var mat_name := str(part["material"])
	var mat: Material = _materials.for_surface(mat_name, bark_palette, leaf_palette)
	if mat != null:
		mi.set_surface_override_material(0, mat)
	mi.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_ON if PreviewMaterials.casts_shadow(mat_name) else GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	if PreviewMaterials.shadow_only(mat_name):
		mi.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_SHADOWS_ONLY
	return mi


func _create_canopy_multimesh(
	proto_id: String,
	proto_glb_path: String,
	inst_bin_path: String,
	target_count: int,
	xf: Transform3D,
	leaf_palette: String
) -> MultiMeshInstance3D:
	if target_count <= 0 or not FileAccess.file_exists(proto_glb_path) or not FileAccess.file_exists(inst_bin_path):
		return null
	var parts := _load_glb_parts(proto_glb_path)
	if parts.is_empty():
		return null
	var floats := FileAccess.get_file_as_bytes(inst_bin_path).to_float32_array()
	var available := int(floats.size() / INSTANCE_FLOATS)
	var count := mini(target_count, available)
	if count <= 0:
		return null
	var mm := MultiMesh.new()
	mm.transform_format = MultiMesh.TRANSFORM_3D
	mm.use_colors = true
	mm.use_custom_data = true
	mm.mesh = parts[0]["mesh"]
	mm.instance_count = count
	for i in count:
		var base := i * INSTANCE_FLOATS
		var bx := Vector3(floats[base + 0], floats[base + 4], floats[base + 8])
		var by := Vector3(floats[base + 1], floats[base + 5], floats[base + 9])
		var bz := Vector3(floats[base + 2], floats[base + 6], floats[base + 10])
		var orig := Vector3(floats[base + 3], floats[base + 7], floats[base + 11])
		mm.set_instance_transform(i, Transform3D(Basis(bx, by, bz), orig))
		mm.set_instance_color(i, Color.WHITE)
		mm.set_instance_custom_data(i, Color(floats[base + 12], floats[base + 13], floats[base + 14], floats[base + 15]))
	var mmi := MultiMeshInstance3D.new()
	mmi.name = "canopy_%s" % proto_id
	mmi.multimesh = mm
	mmi.transform = xf
	mmi.material_override = _materials.leaf_for(leaf_palette, true, _current_lod == 2)
	mmi.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	return mmi


static func _load_glb_parts(path: String) -> Array[Dictionary]:
	var parts: Array[Dictionary] = []
	if not FileAccess.file_exists(path):
		return parts
	var doc := GLTFDocument.new()
	var state := GLTFState.new()
	if doc.append_from_file(path, state) != OK:
		return parts
	var scene := doc.generate_scene(state)
	if scene == null:
		return parts
	_collect_parts_recursive(scene, parts)
	scene.free()
	return parts


static func _collect_parts_recursive(node: Node, parts: Array[Dictionary]) -> void:
	if node is ImporterMeshInstance3D and (node as ImporterMeshInstance3D).mesh != null:
		var imp_mesh: ImporterMesh = (node as ImporterMeshInstance3D).mesh
		var surf_count := imp_mesh.get_surface_count()
		if surf_count == 1:
			var baked_mesh := imp_mesh.get_mesh()
			var mat := imp_mesh.get_surface_material(0)
			if baked_mesh != null:
				parts.append({
					"node": str(node.name),
					"material": mat.resource_name if mat != null else "",
					"mesh": baked_mesh,
				})
		else:
			for s in surf_count:
				var arr_mesh := ArrayMesh.new()
				arr_mesh.add_surface_from_arrays(imp_mesh.get_surface_primitive_type(s), imp_mesh.get_surface_arrays(s))
				var mat := imp_mesh.get_surface_material(s)
				if mat != null:
					arr_mesh.surface_set_material(0, mat)
				parts.append({
					"node": str(node.name),
					"material": mat.resource_name if mat != null else "",
					"mesh": arr_mesh,
				})
	elif node is MeshInstance3D and (node as MeshInstance3D).mesh != null:
		var mesh: Mesh = (node as MeshInstance3D).mesh
		for s in mesh.get_surface_count():
			var surface_mesh := mesh
			if mesh.get_surface_count() > 1:
				var arr_mesh := ArrayMesh.new()
				arr_mesh.add_surface_from_arrays(Mesh.PRIMITIVE_TRIANGLES, mesh.surface_get_arrays(s))
				arr_mesh.surface_set_material(0, mesh.surface_get_material(s))
				surface_mesh = arr_mesh
			var mat := mesh.surface_get_material(s)
			parts.append({
				"node": str(node.name),
				"material": mat.resource_name if mat != null else "",
				"mesh": surface_mesh,
			})
	for child in node.get_children():
		_collect_parts_recursive(child, parts)


func _rebuild_ground_mesh() -> void:
	if _ground_mesh_instance == null:
		return
	var half_m := snappedf(clampf(_tree_height_m * 1.35 + 32.0, 48.0, 320.0), GROUND_STEP_M * 4.0)
	var n := int(round(2.0 * half_m / GROUND_STEP_M)) + 1
	var heights := PackedFloat32Array()
	heights.resize(n * n)
	for j in n:
		var wz := -half_m + float(j) * GROUND_STEP_M
		for i in n:
			var wx := -half_m + float(i) * GROUND_STEP_M
			heights[j * n + i] = _sample_ground_raise(wx, wz)

	var st := SurfaceTool.new()
	st.begin(Mesh.PRIMITIVE_TRIANGLES)
	var max_h := maxf(_max_ground_raise_m, 0.5)
	for j in n:
		var wz := -half_m + float(j) * GROUND_STEP_M
		for i in n:
			var wx := -half_m + float(i) * GROUND_STEP_M
			var h := heights[j * n + i]
			var dx := heights[j * n + mini(i + 1, n - 1)] - heights[j * n + maxi(i - 1, 0)]
			var dz := heights[mini(j + 1, n - 1) * n + i] - heights[maxi(j - 1, 0) * n + i]
			var slope := Vector2(dx, dz).length() / (2.0 * GROUND_STEP_M)
			var base_col := MEADOW_COLOUR.lerp(HIGH_MOUND_COLOUR, clampf(h / max_h, 0.0, 1.0) * 0.55)
			var col := base_col.lerp(RIDGE_SOIL_COLOUR, clampf(slope / 0.72, 0.0, 1.0))
			st.set_color(col)
			st.add_vertex(Vector3(wx, h, wz))
	for j in n - 1:
		for i in n - 1:
			var a := j * n + i
			st.add_index(a)
			st.add_index(a + 1)
			st.add_index(a + n)
			st.add_index(a + 1)
			st.add_index(a + n + 1)
			st.add_index(a + n)
	st.generate_normals()
	_ground_mesh_instance.mesh = st.commit()
	var mat := StandardMaterial3D.new()
	mat.vertex_color_use_as_albedo = true
	mat.roughness = 0.96
	_ground_mesh_instance.material_override = mat
	_ground_mesh_instance.visible = _ground_toggle == null or _ground_toggle.button_pressed
	_rebuild_reference_grid(half_m)


func _rebuild_reference_grid(half_m: float) -> void:
	if _grid_mesh_instance == null:
		return
	var step := 10.0 if half_m <= 140.0 else 20.0
	var im := ImmediateMesh.new()
	im.surface_begin(Mesh.PRIMITIVE_LINES)
	var line_count := int(floor(half_m / step))
	for k in range(-line_count, line_count + 1):
		var coord := float(k) * step
		var major := (k % 5) == 0
		var col := Color(0.88, 0.92, 0.80, 0.34 if major else 0.16)
		var samples := 64
		for s in samples:
			var t0 := lerpf(-half_m, half_m, float(s) / float(samples))
			var t1 := lerpf(-half_m, half_m, float(s + 1) / float(samples))
			im.surface_set_color(col)
			im.surface_add_vertex(Vector3(t0, _sample_ground_raise(t0, coord) + 0.04, coord))
			im.surface_set_color(col)
			im.surface_add_vertex(Vector3(t1, _sample_ground_raise(t1, coord) + 0.04, coord))
			im.surface_set_color(col)
			im.surface_add_vertex(Vector3(coord, _sample_ground_raise(coord, t0) + 0.04, t0))
			im.surface_set_color(col)
			im.surface_add_vertex(Vector3(coord, _sample_ground_raise(coord, t1) + 0.04, t1))
	im.surface_end()
	var mat := StandardMaterial3D.new()
	mat.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	mat.vertex_color_use_as_albedo = true
	mat.transparency = BaseMaterial3D.TRANSPARENCY_ALPHA
	_grid_mesh_instance.mesh = im
	_grid_mesh_instance.material_override = mat
	_grid_mesh_instance.cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	_grid_mesh_instance.visible = _ground_toggle == null or _ground_toggle.button_pressed


func _rebuild_scale_figure() -> void:
	if _figure_holder == null:
		return
	for child in _figure_holder.get_children():
		_figure_holder.remove_child(child)
		child.free()

	var fig_mat := StandardMaterial3D.new()
	fig_mat.albedo_color = Color(0.92, 0.56, 0.20)
	fig_mat.roughness = 0.55

	var legs := MeshInstance3D.new()
	var legs_cap := CapsuleMesh.new()
	legs_cap.radius = 0.16
	legs_cap.height = 0.92
	legs.mesh = legs_cap
	legs.position = Vector3(0.0, 0.46, 0.0)
	legs.material_override = fig_mat
	_figure_holder.add_child(legs)

	var torso := MeshInstance3D.new()
	var torso_cap := CapsuleMesh.new()
	torso_cap.radius = 0.21
	torso_cap.height = 0.72
	torso.mesh = torso_cap
	torso.position = Vector3(0.0, 1.14, 0.0)
	torso.material_override = fig_mat
	_figure_holder.add_child(torso)

	var head := MeshInstance3D.new()
	var head_sph := SphereMesh.new()
	head_sph.radius = 0.13
	head_sph.height = 0.26
	head.mesh = head_sph
	head.position = Vector3(0.0, 1.67, 0.0)
	head.material_override = fig_mat
	_figure_holder.add_child(head)

	var pad := MeshInstance3D.new()
	var pad_cyl := CylinderMesh.new()
	pad_cyl.top_radius = 0.45
	pad_cyl.bottom_radius = 0.45
	pad_cyl.height = 0.04
	pad.mesh = pad_cyl
	pad.position = Vector3(0.0, 0.02, 0.0)
	pad.material_override = fig_mat
	_figure_holder.add_child(pad)

	var label := Label3D.new()
	label.text = "1.80 m scale"
	label.billboard = BaseMaterial3D.BILLBOARD_ENABLED
	label.pixel_size = 0.0055
	label.modulate = Color(1.0, 0.93, 0.75)
	label.outline_size = 8
	label.position = Vector3(0.0, FIGURE_HEIGHT_M + 0.45, 0.0)
	_figure_holder.add_child(label)

	var offset_x := _trunk_radius_m * 2.1 + clampf(_tree_height_m * 0.06, 2.0, 14.0)
	var offset_z := _trunk_radius_m * 1.1 + 1.5
	var fx := _tree_origin.x + offset_x
	var fz := _tree_origin.z + offset_z
	_figure_holder.position = Vector3(fx, _sample_ground_raise(fx, fz), fz)
	_figure_holder.visible = _figure_toggle == null or _figure_toggle.button_pressed


func _update_hud(body_doc: Dictionary, out_dir: String, cli_ms: float, load_ms: float, total_ms: float) -> void:
	var class_label := str(body_doc.get("class", "tree"))
	var lods: Array = body_doc.get("lods", [])
	var lod_info: Dictionary = lods[mini(_current_lod, lods.size() - 1)] if not lods.is_empty() else {}
	var total_tris := int(lod_info.get("triangles", 0))
	var mesh_tris := int(lod_info.get("mesh_triangles", 0))
	var inst_tris := int(lod_info.get("instance_triangles", 0))

	var root_tris := 0
	var report_doc := _read_json_dict(out_dir.path_join("report.json"))
	if not report_doc.is_empty():
		var sites_arr: Variant = report_doc.get("sites")
		if sites_arr is Array and not (sites_arr as Array).is_empty():
			var s0 := (sites_arr as Array)[0] as Dictionary
			var rlods: Variant = s0.get("root_triangles")
			if rlods is Array and _current_lod < (rlods as Array).size():
				root_tris = int((rlods as Array)[_current_lod])
			elif s0.has("roots_lod0_triangles") and _current_lod == 0:
				root_tris = int(s0["roots_lod0_triangles"])

	var parts := PackedStringArray([
		"Turnaround: %.0f ms (baker %.0f ms + load %.0f ms)" % [total_ms, cli_ms, load_ms],
		"Height: %.1f m (%s)" % [_tree_height_m, class_label],
		"LOD%d: %s tris (bark %s + canopy %s)" % [_current_lod, _fmt_int(total_tris), _fmt_int(mesh_tris), _fmt_int(inst_tris)],
	])
	if root_tris > 0:
		parts.append("Roots: %s tris" % _fmt_int(root_tris))
	if _max_ground_raise_m > 0.001:
		parts.append("Ground raise: +%.2f m" % _max_ground_raise_m)
	_stats_label.text = "  ·  ".join(parts)

	var warnings := PackedStringArray()
	for w in body_doc.get("warnings", []):
		warnings.append(str(w))
	if warnings.is_empty():
		_warning_label.visible = false
	else:
		_warning_label.text = "Note: " + " | ".join(warnings)
		_warning_label.modulate = Color(0.92, 0.78, 0.42)
		_warning_label.visible = true


static func _load_hpch_deltas(ground_dir: String) -> Array[Dictionary]:
	var out: Array[Dictionary] = []
	var dir := DirAccess.open(ground_dir)
	if dir == null:
		return out
	for fname in dir.get_files():
		if not fname.ends_with(".hpch"):
			continue
		var bytes := FileAccess.get_file_as_bytes(ground_dir.path_join(fname))
		if bytes.size() < 28 or bytes.slice(0, 4).get_string_from_ascii() != "HPCH":
			continue
		out.append({
			"origin": Vector2(bytes.decode_float(8), bytes.decode_float(12)),
			"spacing": bytes.decode_float(16),
			"cols": bytes.decode_u32(20),
			"rows": bytes.decode_u32(24),
			"heights": bytes.slice(28).to_float32_array(),
		})
	return out


static func _compute_max_delta(deltas: Array[Dictionary]) -> float:
	var peak := 0.0
	for d in deltas:
		for v in d["heights"] as PackedFloat32Array:
			if v > peak:
				peak = v
	return peak


func _sample_ground_raise(x: float, z: float) -> float:
	var h := 0.0
	for d in _deltas:
		var origin: Vector2 = d["origin"]
		var spacing: float = d["spacing"]
		var fx := (x - origin.x) / spacing
		var fz := (z - origin.y) / spacing
		var i := floori(fx)
		var j := floori(fz)
		var cols := int(d["cols"])
		var rows := int(d["rows"])
		if i + 1 < 0 or j + 1 < 0 or i >= cols or j >= rows:
			continue
		var tx := fx - float(i)
		var tz := fz - float(j)
		var top := lerpf(_delta_cell(d, i, j), _delta_cell(d, i + 1, j), tx)
		var bot := lerpf(_delta_cell(d, i, j + 1), _delta_cell(d, i + 1, j + 1), tx)
		h += lerpf(top, bot, tz)
	return h


static func _delta_cell(d: Dictionary, i: int, j: int) -> float:
	var cols := int(d["cols"])
	if i < 0 or j < 0 or i >= cols or j >= int(d["rows"]):
		return 0.0
	return (d["heights"] as PackedFloat32Array)[j * cols + i]


static func _read_json_dict(path: String) -> Dictionary:
	if not FileAccess.file_exists(path):
		return {}
	var parsed: Variant = JSON.parse_string(FileAccess.get_file_as_string(path))
	return parsed if parsed is Dictionary else {}


static func _parse_vec3(arr: Variant) -> Vector3:
	if arr is Array and (arr as Array).size() == 3:
		var a := arr as Array
		return Vector3(float(a[0]), float(a[1]), float(a[2]))
	return Vector3.ZERO


static func _fmt_int(n: int) -> String:
	var s := str(absi(n))
	var out := ""
	var count := 0
	for i in range(s.length() - 1, -1, -1):
		if count > 0 and count % 3 == 0:
			out = "," + out
		out = s[i] + out
		count += 1
	return ("-" + out) if n < 0 else out
