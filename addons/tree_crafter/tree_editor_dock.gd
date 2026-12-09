@tool
extends HSplitContainer

signal paths_changed(baker_path: String, species_dir: String, budget_path: String)
signal place_in_scene_requested(preview_node: Node3D)

const SpeciesSchema := preload("res://addons/tree_crafter/species_schema.gd")
const BakerRunner := preload("res://addons/tree_crafter/baker_runner.gd")
const PreviewViewport := preload("res://addons/tree_crafter/preview_viewport.gd")

const DEBOUNCE_SEC := 0.55

var _runner: Node
var _preview: Control
var _debounce_remaining := 0.0

var _field_specs: Dictionary = {}
var _controls_by_path: Dictionary = {}
var _sections_by_id: Dictionary = {}

var _species_doc: Dictionary = {}
var _current_file_path := ""
var _species_files: Array[Dictionary] = []
var _is_dirty := false
var _suppress_signals := false
var _slider_dragging := false
var _pending_auto_frame := true
var _last_turnaround_ms := 0.0

var _paths_panel: PanelContainer
var _baker_path_edit: LineEdit
var _species_dir_edit: LineEdit
var _budget_path_edit: LineEdit
var _baker_status_badge: Label
var _build_baker_btn: Button

var _species_dropdown: OptionButton
var _save_btn: Button
var _species_id_edit: LineEdit
var _file_status_label: Label

var _seed_spin: SpinBox
var _stage_dropdown: OptionButton
var _height_spin: SpinBox
var _preset_buttons: Dictionary = {}
var _site_roots_check: CheckBox
var _fast_draft_check: CheckBox
var _auto_preview_check: CheckBox
var _live_preview_btn: Button
var _filter_edit: LineEdit

var _open_dialog: FileDialog
var _save_dialog: FileDialog
var _baker_dialog: FileDialog
var _dir_dialog: FileDialog
var _budget_dialog: FileDialog


func _ready() -> void:
	name = "TreeCrafterWorkspace"
	size_flags_horizontal = Control.SIZE_EXPAND_FILL
	size_flags_vertical = Control.SIZE_EXPAND_FILL
	split_offset = 476

	_field_specs = SpeciesSchema.field_map()
	_species_doc = SpeciesSchema.default_document("custom-tree")

	_runner = BakerRunner.new()
	_runner.name = "BakerRunner"
	add_child(_runner)
	_runner.bake_started.connect(_on_bake_started)
	_runner.bake_finished.connect(_on_bake_finished)
	_runner.build_finished.connect(_on_build_finished)

	set_process(false)

	var left_panel := _build_inspector_column()
	add_child(left_panel)

	_preview = PreviewViewport.new()
	_preview.name = "PreviewViewport"
	add_child(_preview)

	_build_file_dialogs()
	_sync_paths_to_ui()
	refresh_species_list()
	if not _species_files.is_empty():
		var preferred_idx := 0
		for i in _species_files.size():
			if str(_species_files[i]["id"]) == "world-tree":
				preferred_idx = i
				break
		open_species_path(str(_species_files[preferred_idx]["path"]), false)
	else:
		_load_document_into_ui(_species_doc, "")


func _process(delta: float) -> void:
	if _debounce_remaining <= 0.0:
		set_process(false)
		return
	if _slider_dragging:
		_debounce_remaining = DEBOUNCE_SEC
		return
	_debounce_remaining -= delta
	if _debounce_remaining > 0.0:
		return
	_debounce_remaining = 0.0
	set_process(false)
	trigger_live_preview(false)


func configure_paths(baker_path: String, species_dir: String, budget_path: String) -> void:
	if not baker_path.is_empty():
		_runner.baker_binary_path = baker_path
	if not species_dir.is_empty():
		_runner.species_dir_path = species_dir
	if not budget_path.is_empty():
		_runner.budget_file_path = budget_path
	_runner.auto_discover_paths()
	_sync_paths_to_ui()
	refresh_species_list()


func set_workspace_visible(active: bool) -> void:
	visible = active
	if _preview != null:
		_preview.set_viewport_active(active)


func get_preview_viewport() -> Control:
	return _preview


func get_runner() -> Node:
	return _runner


func get_species_document() -> Dictionary:
	return _species_doc.duplicate(true)


func get_current_file_path() -> String:
	return _current_file_path


func get_control_count() -> int:
	return _controls_by_path.size()


func get_last_turnaround_ms() -> float:
	return _last_turnaround_ms


func expand_section(section_id: String, expanded := true) -> void:
	if not _sections_by_id.has(section_id):
		return
	var entry: Dictionary = _sections_by_id[section_id]
	var body := entry["body"] as Control
	var btn := entry["button"] as Button
	var title := str(entry["title"])
	body.visible = expanded
	btn.text = ("%s  %s" % ["▼" if expanded else "▶", title])


func refresh_species_list() -> void:
	_species_files = _runner.list_species_files()
	if _species_dropdown == null:
		return
	_suppress_signals = true
	_species_dropdown.clear()
	var selected_idx := -1
	for i in _species_files.size():
		var item: Dictionary = _species_files[i]
		_species_dropdown.add_item(str(item["id"]), i)
		if str(item["path"]) == _current_file_path:
			selected_idx = i
	_species_dropdown.add_item("(Custom / External)", _species_files.size())
	_species_dropdown.selected = selected_idx if selected_idx >= 0 else _species_files.size()
	_suppress_signals = false


func new_species(species_id := "custom-tree") -> void:
	var doc := SpeciesSchema.default_document(SpeciesSchema.sanitize_id(species_id))
	_load_document_into_ui(doc, "")
	_set_dirty(true)
	_status("Created new species '%s'." % str(doc["id"]), Color(0.75, 0.88, 0.96))


func open_species_path(path: String, trigger_preview := false) -> bool:
	var parsed := SpeciesSchema.parse_species_file(path)
	if not bool(parsed.get("ok", false)):
		_status(str(parsed.get("error", "Failed to open species file.")), Color(1.0, 0.48, 0.42))
		return false
	var doc: Dictionary = parsed["doc"]
	_load_document_into_ui(doc, path)
	_set_dirty(false)
	refresh_species_list()
	_status("Loaded %s" % path.get_file(), Color(0.68, 0.90, 0.72))
	if trigger_preview:
		trigger_live_preview(true)
	return true


func save_current_species() -> bool:
	if _current_file_path.is_empty():
		var sp_dir := str(_runner.species_dir_path)
		if not sp_dir.is_empty() and DirAccess.dir_exists_absolute(sp_dir):
			var target := sp_dir.path_join(str(_species_doc.get("id", "custom-tree")) + ".json")
			return save_species_as(target)
		_save_dialog.popup_centered_ratio(0.62)
		return false
	return save_species_as(_current_file_path)


func save_species_as(path: String) -> bool:
	var clean_id := SpeciesSchema.sanitize_id(str(_species_doc.get("id", path.get_file().get_basename())))
	_species_doc["id"] = clean_id
	_suppress_signals = true
	if _species_id_edit != null:
		_species_id_edit.text = clean_id
	_suppress_signals = false

	var err := SpeciesSchema.save_species_file(path, _species_doc)
	if err != OK:
		_status("Save failed (%s): %s" % [error_string(err), path], Color(1.0, 0.48, 0.42))
		return false

	if not _runner.baker_binary_path.is_empty() and FileAccess.file_exists(_runner.baker_binary_path):
		var check: Dictionary = _runner.validate_species_file_sync(path)
		if not bool(check.get("ok", false)):
			_status("Saved with baker validation error: %s" % str(check.get("error", "")), Color(1.0, 0.58, 0.36))
			return false

	_current_file_path = path
	_set_dirty(false)
	refresh_species_list()
	_status("Saved & validated %s" % path.get_file(), Color(0.58, 0.92, 0.66))
	return true


func set_parameter(path: String, value: Variant, trigger_preview := false) -> void:
	if not _field_specs.has(path):
		return
	var spec: Dictionary = _field_specs[path]
	if spec["kind"] == "opt_float" and value == null:
		SpeciesSchema.clear_optional_value(_species_doc, path)
	else:
		SpeciesSchema.set_value(_species_doc, path, value)
	var adjusted := SpeciesSchema.enforce_constraints(_species_doc, path, _field_specs)
	_refresh_control_from_doc(path)
	for partner in adjusted:
		_refresh_control_from_doc(partner)
	if path == "habit":
		_update_habit_dimming()
	if path == "default_height_m" and _height_spin != null and is_equal_approx(_height_spin.value, float(value)):
		_update_height_preset_highlights()
	_set_dirty(true)
	if trigger_preview:
		trigger_live_preview(false)


func get_parameter(path: String) -> Variant:
	if path == "roots.branch_reach_ratio" and not SpeciesSchema.has_optional_value(_species_doc, path):
		return null
	return SpeciesSchema.get_value(_species_doc, path, _field_specs)


func set_seed(seed_val: int, trigger_preview := false) -> void:
	_suppress_signals = true
	_seed_spin.value = maxi(0, seed_val)
	_suppress_signals = false
	if trigger_preview:
		trigger_live_preview(false)


func set_stage(stage_name: String, trigger_preview := false) -> void:
	var idx := SpeciesSchema.STAGE_NAMES.find(stage_name)
	if idx < 0:
		return
	_suppress_signals = true
	_stage_dropdown.selected = idx
	_suppress_signals = false
	if trigger_preview:
		trigger_live_preview(false)


func set_preview_height(height_m: float, trigger_preview := false) -> void:
	_suppress_signals = true
	_height_spin.value = clampf(height_m, 1.0, 320.0)
	_suppress_signals = false
	_update_height_preset_highlights()
	if trigger_preview:
		trigger_live_preview(true)


func trigger_live_preview(auto_frame := false) -> int:
	_debounce_remaining = 0.0
	set_process(false)
	if _runner.baker_binary_path.is_empty() or not FileAccess.file_exists(_runner.baker_binary_path):
		_runner.auto_discover_paths()
		_sync_paths_to_ui()
	if _runner.baker_binary_path.is_empty() or not FileAccess.file_exists(_runner.baker_binary_path):
		_paths_panel.visible = true
		var msg := "tree-baker binary not configured. Set its path or click Build Baker above."
		_preview.show_error(msg)
		_status(msg, Color(1.0, 0.62, 0.36))
		return -1
	_pending_auto_frame = _pending_auto_frame or auto_frame
	return _runner.request_bake(_current_bake_params())


func bake_preview_sync(auto_frame := true) -> Dictionary:
	_debounce_remaining = 0.0
	set_process(false)
	var bake_res: Dictionary = _runner.bake_sync(_current_bake_params())
	if not bool(bake_res.get("ok", false)):
		_preview.show_error(str(bake_res.get("error", "Bake failed.")))
		return bake_res
	var view_res: Dictionary = _preview.load_bake_result(bake_res, auto_frame)
	_last_turnaround_ms = float(view_res.get("total_ms", bake_res.get("cli_ms", 0.0)))
	_pending_auto_frame = false
	bake_res["load_ms"] = view_res.get("load_ms", 0.0)
	bake_res["total_ms"] = _last_turnaround_ms
	bake_res["max_ground_raise_m"] = view_res.get("max_ground_raise_m", 0.0)
	return bake_res


func _current_bake_params() -> Dictionary:
	var stage_idx := clampi(_stage_dropdown.selected, 0, SpeciesSchema.STAGE_NAMES.size() - 1)
	return {
		"doc": _species_doc,
		"seed": int(_seed_spin.value),
		"stage": SpeciesSchema.STAGE_NAMES[stage_idx],
		"height_m": float(_height_spin.value),
		"include_site": _site_roots_check.button_pressed,
		"fast_preview": _fast_draft_check.button_pressed,
	}


func _build_inspector_column() -> Control:
	var col := VBoxContainer.new()
	col.custom_minimum_size = Vector2(420.0, 0.0)
	col.add_theme_constant_override("separation", 6)

	col.add_child(_build_file_toolbar())
	col.add_child(_build_paths_drawer())
	col.add_child(_build_identity_row())
	col.add_child(_build_preview_card())
	col.add_child(_build_filter_bar())

	var scroll := ScrollContainer.new()
	scroll.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	scroll.size_flags_vertical = Control.SIZE_EXPAND_FILL
	scroll.horizontal_scroll_mode = ScrollContainer.SCROLL_MODE_DISABLED
	col.add_child(scroll)

	var sec_stack := VBoxContainer.new()
	sec_stack.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	sec_stack.add_theme_constant_override("separation", 6)
	scroll.add_child(sec_stack)

	for sec in SpeciesSchema.ui_sections():
		sec_stack.add_child(_build_collapsible_section(sec))

	return col


func _build_file_toolbar() -> Control:
	var row := HBoxContainer.new()
	row.add_theme_constant_override("separation", 4)

	_species_dropdown = OptionButton.new()
	_species_dropdown.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_species_dropdown.tooltip_text = "Switch between species JSON files in the configured species directory."
	_species_dropdown.item_selected.connect(_on_species_dropdown_selected)
	row.add_child(_species_dropdown)

	var open_btn := Button.new()
	open_btn.text = "Open..."
	open_btn.tooltip_text = "Open a species .json file from any directory."
	open_btn.pressed.connect(func() -> void:
		if not _runner.species_dir_path.is_empty() and DirAccess.dir_exists_absolute(_runner.species_dir_path):
			_open_dialog.current_dir = _runner.species_dir_path
		_open_dialog.popup_centered_ratio(0.62)
	)
	row.add_child(open_btn)

	var new_btn := Button.new()
	new_btn.text = "New"
	new_btn.tooltip_text = "Start a new species from clean defaults."
	new_btn.pressed.connect(func() -> void: new_species("custom-tree"))
	row.add_child(new_btn)

	_save_btn = Button.new()
	_save_btn.text = "Save"
	_save_btn.tooltip_text = "Save and validate the current species JSON."
	_save_btn.pressed.connect(save_current_species)
	row.add_child(_save_btn)

	var save_as_btn := Button.new()
	save_as_btn.text = "Save As..."
	save_as_btn.tooltip_text = "Save the current species JSON to a new path."
	save_as_btn.pressed.connect(func() -> void:
		if not _runner.species_dir_path.is_empty() and DirAccess.dir_exists_absolute(_runner.species_dir_path):
			_save_dialog.current_dir = _runner.species_dir_path
		_save_dialog.current_file = str(_species_doc.get("id", "custom-tree")) + ".json"
		_save_dialog.popup_centered_ratio(0.62)
	)
	row.add_child(save_as_btn)

	var paths_btn := Button.new()
	paths_btn.text = "Paths"
	paths_btn.toggle_mode = true
	paths_btn.tooltip_text = "Configure tree-baker binary, species folder, and budget JSON paths."
	paths_btn.toggled.connect(func(on: bool) -> void:
		if _paths_panel != null:
			_paths_panel.visible = on
	)
	row.add_child(paths_btn)

	return row


func _build_paths_drawer() -> Control:
	_paths_panel = PanelContainer.new()
	_paths_panel.visible = false
	var box := VBoxContainer.new()
	box.add_theme_constant_override("separation", 4)
	_paths_panel.add_child(box)

	var status_row := HBoxContainer.new()
	_baker_status_badge = Label.new()
	_baker_status_badge.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	status_row.add_child(_baker_status_badge)

	_build_baker_btn = Button.new()
	_build_baker_btn.text = "Build Baker (Release)"
	_build_baker_btn.tooltip_text = "Compile tree-baker in release mode via cargo."
	_build_baker_btn.pressed.connect(_on_build_baker_pressed)
	status_row.add_child(_build_baker_btn)
	box.add_child(status_row)

	_baker_path_edit = _add_path_row(box, "Baker Binary:", "Path to tree-baker executable", func() -> void:
		_baker_dialog.popup_centered_ratio(0.62)
	, func(val: String) -> void:
		_runner.baker_binary_path = val.strip_edges()
		_update_baker_badge()
		paths_changed.emit(_runner.baker_binary_path, _runner.species_dir_path, _runner.budget_file_path)
	)

	_species_dir_edit = _add_path_row(box, "Species Dir:", "Directory containing species .json files", func() -> void:
		_dir_dialog.popup_centered_ratio(0.62)
	, func(val: String) -> void:
		_runner.species_dir_path = val.strip_edges()
		refresh_species_list()
		paths_changed.emit(_runner.baker_binary_path, _runner.species_dir_path, _runner.budget_file_path)
	)

	_budget_path_edit = _add_path_row(box, "Budget JSON:", "Optional budget.json path (uses built-in fallback if blank)", func() -> void:
		_budget_dialog.popup_centered_ratio(0.62)
	, func(val: String) -> void:
		_runner.budget_file_path = val.strip_edges()
		paths_changed.emit(_runner.baker_binary_path, _runner.species_dir_path, _runner.budget_file_path)
	)

	return _paths_panel


func _add_path_row(parent: VBoxContainer, title: String, placeholder: String, on_browse: Callable, on_commit: Callable) -> LineEdit:
	var row := HBoxContainer.new()
	row.add_theme_constant_override("separation", 4)
	var lbl := Label.new()
	lbl.text = title
	lbl.custom_minimum_size = Vector2(96.0, 0.0)
	row.add_child(lbl)
	var edit := LineEdit.new()
	edit.placeholder_text = placeholder
	edit.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	edit.text_submitted.connect(func(t: String) -> void: on_commit.call(t))
	edit.focus_exited.connect(func() -> void: on_commit.call(edit.text))
	row.add_child(edit)
	var btn := Button.new()
	btn.text = "..."
	btn.pressed.connect(on_browse)
	row.add_child(btn)
	parent.add_child(row)
	return edit


func _build_identity_row() -> Control:
	var row := HBoxContainer.new()
	row.add_theme_constant_override("separation", 6)

	var id_lbl := Label.new()
	id_lbl.text = "Species ID:"
	row.add_child(id_lbl)

	_species_id_edit = LineEdit.new()
	_species_id_edit.custom_minimum_size = Vector2(140.0, 0.0)
	_species_id_edit.tooltip_text = "Identifier stored in species JSON 'id' field."
	_species_id_edit.text_changed.connect(func(new_text: String) -> void:
		if _suppress_signals:
			return
		_species_doc["id"] = SpeciesSchema.sanitize_id(new_text)
		_set_dirty(true)
	)
	row.add_child(_species_id_edit)

	_file_status_label = Label.new()
	_file_status_label.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_file_status_label.clip_text = true
	_file_status_label.text = "Ready"
	row.add_child(_file_status_label)

	var scene_btn := Button.new()
	scene_btn.text = "To 3D Scene"
	scene_btn.tooltip_text = "Copy the current baked tree into the open 3D scene for context inspection."
	scene_btn.pressed.connect(func() -> void:
		var node: Node3D = _preview.build_standalone_preview_node()
		if node != null:
			place_in_scene_requested.emit(node)
	)
	row.add_child(scene_btn)

	return row


func _build_preview_card() -> Control:
	var panel := PanelContainer.new()
	var box := VBoxContainer.new()
	box.add_theme_constant_override("separation", 5)
	panel.add_child(box)

	var seed_row := HBoxContainer.new()
	seed_row.add_theme_constant_override("separation", 4)
	var seed_lbl := Label.new()
	seed_lbl.text = "Seed:"
	seed_row.add_child(seed_lbl)

	var prev_seed := Button.new()
	prev_seed.text = "◀"
	prev_seed.tooltip_text = "Previous seed"
	prev_seed.pressed.connect(func() -> void:
		_seed_spin.value = maxf(0.0, _seed_spin.value - 1.0)
	)
	seed_row.add_child(prev_seed)

	_seed_spin = SpinBox.new()
	_seed_spin.min_value = 0
	_seed_spin.max_value = 999999
	_seed_spin.step = 1
	_seed_spin.value = 1
	_seed_spin.custom_minimum_size = Vector2(92.0, 0.0)
	_seed_spin.tooltip_text = "Deterministic seed (body variant wraps 0..63 in Roots & Ground site mode)."
	_seed_spin.value_changed.connect(func(_v: float) -> void:
		if not _suppress_signals:
			_schedule_auto_preview()
	)
	seed_row.add_child(_seed_spin)

	var next_seed := Button.new()
	next_seed.text = "▶"
	next_seed.tooltip_text = "Next seed"
	next_seed.pressed.connect(func() -> void:
		_seed_spin.value = _seed_spin.value + 1.0
	)
	seed_row.add_child(next_seed)

	var rand_btn := Button.new()
	rand_btn.text = "Random"
	rand_btn.tooltip_text = "Pick a random deterministic seed."
	rand_btn.pressed.connect(func() -> void:
		var span := 64 if (_site_roots_check != null and _site_roots_check.button_pressed) else 100000
		_seed_spin.value = float(randi() % span)
	)
	seed_row.add_child(rand_btn)

	seed_row.add_child(VSeparator.new())

	var stage_lbl := Label.new()
	stage_lbl.text = "Stage:"
	seed_row.add_child(stage_lbl)

	_stage_dropdown = OptionButton.new()
	_stage_dropdown.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	for i in SpeciesSchema.STAGE_NAMES.size():
		_stage_dropdown.add_item(SpeciesSchema.STAGE_NAMES[i].capitalize(), i)
	_stage_dropdown.selected = 2
	_stage_dropdown.item_selected.connect(func(_idx: int) -> void:
		if not _suppress_signals:
			_pending_auto_frame = true
			_schedule_auto_preview()
	)
	seed_row.add_child(_stage_dropdown)
	box.add_child(seed_row)

	var height_row := HBoxContainer.new()
	height_row.add_theme_constant_override("separation", 4)
	var h_lbl := Label.new()
	h_lbl.text = "Height:"
	height_row.add_child(h_lbl)

	_height_spin = SpinBox.new()
	_height_spin.min_value = 1.0
	_height_spin.max_value = 320.0
	_height_spin.step = 0.5
	_height_spin.value = 90.0
	_height_spin.suffix = "m"
	_height_spin.custom_minimum_size = Vector2(88.0, 0.0)
	_height_spin.tooltip_text = "Mature preview height in metres."
	_height_spin.value_changed.connect(func(_v: float) -> void:
		_update_height_preset_highlights()
		if not _suppress_signals:
			_pending_auto_frame = true
			_schedule_auto_preview()
	)
	height_row.add_child(_height_spin)

	for preset_m in SpeciesSchema.HEIGHT_PRESETS_M:
		var p_btn := Button.new()
		p_btn.text = "%d m" % int(preset_m)
		p_btn.toggle_mode = true
		p_btn.tooltip_text = "Preview at %d m height preset." % int(preset_m)
		p_btn.pressed.connect(_on_height_preset_pressed.bind(preset_m))
		height_row.add_child(p_btn)
		_preset_buttons[int(preset_m)] = p_btn

	var apply_h_btn := Button.new()
	apply_h_btn.text = "Use as Default"
	apply_h_btn.tooltip_text = "Write this preview height to default_height_m in the species JSON."
	apply_h_btn.pressed.connect(func() -> void:
		set_parameter("default_height_m", float(_height_spin.value), false)
		_status("Set default_height_m = %.1f m" % _height_spin.value, Color(0.72, 0.88, 0.96))
	)
	height_row.add_child(apply_h_btn)
	box.add_child(height_row)

	var action_row := HBoxContainer.new()
	action_row.add_theme_constant_override("separation", 6)

	_site_roots_check = CheckBox.new()
	_site_roots_check.text = "Roots & Ground"
	_site_roots_check.button_pressed = true
	_site_roots_check.tooltip_text = "Run full site bake including surface roots and 2 m terrain height displacement."
	_site_roots_check.toggled.connect(func(_on: bool) -> void:
		if not _suppress_signals:
			_schedule_auto_preview()
	)
	action_row.add_child(_site_roots_check)

	_fast_draft_check = CheckBox.new()
	_fast_draft_check.text = "Fast Draft"
	_fast_draft_check.button_pressed = true
	_fast_draft_check.tooltip_text = "Use lightweight preview budget (unwelded collars) for faster iteration on huge trees."
	_fast_draft_check.toggled.connect(func(_on: bool) -> void:
		if not _suppress_signals:
			_schedule_auto_preview()
	)
	action_row.add_child(_fast_draft_check)

	_auto_preview_check = CheckBox.new()
	_auto_preview_check.text = "Auto"
	_auto_preview_check.button_pressed = true
	_auto_preview_check.tooltip_text = "Automatically rebake after slider release or parameter edits."
	action_row.add_child(_auto_preview_check)

	_live_preview_btn = Button.new()
	_live_preview_btn.text = "Live Preview"
	_live_preview_btn.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_live_preview_btn.tooltip_text = "Run tree-baker now and render the 3D preview."
	_live_preview_btn.modulate = Color(0.76, 0.98, 0.82)
	_live_preview_btn.pressed.connect(func() -> void: trigger_live_preview(false))
	action_row.add_child(_live_preview_btn)

	box.add_child(action_row)
	return panel


func _build_filter_bar() -> Control:
	var row := HBoxContainer.new()
	row.add_theme_constant_override("separation", 4)

	_filter_edit = LineEdit.new()
	_filter_edit.placeholder_text = "Filter parameters (e.g. gnarl, knot, flare, droop, ridge)..."
	_filter_edit.clear_button_enabled = true
	_filter_edit.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_filter_edit.text_changed.connect(_apply_parameter_filter)
	row.add_child(_filter_edit)

	var exp_btn := Button.new()
	exp_btn.text = "Expand All"
	exp_btn.pressed.connect(func() -> void:
		for sec_id in _sections_by_id.keys():
			expand_section(str(sec_id), true)
	)
	row.add_child(exp_btn)

	var col_btn := Button.new()
	col_btn.text = "Collapse All"
	col_btn.pressed.connect(func() -> void:
		for sec_id in _sections_by_id.keys():
			expand_section(str(sec_id), false)
	)
	row.add_child(col_btn)

	return row


func _build_collapsible_section(sec: Dictionary) -> Control:
	var sec_id := str(sec["id"])
	var title := str(sec["title"])
	var expanded := bool(sec.get("expanded", false))

	var wrapper := VBoxContainer.new()
	wrapper.add_theme_constant_override("separation", 3)

	var header_btn := Button.new()
	header_btn.alignment = HORIZONTAL_ALIGNMENT_LEFT
	header_btn.text = "%s  %s" % ["▼" if expanded else "▶", title]
	header_btn.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	wrapper.add_child(header_btn)

	var margin := MarginContainer.new()
	margin.add_theme_constant_override("margin_left", 10)
	margin.add_theme_constant_override("margin_right", 4)
	margin.add_theme_constant_override("margin_top", 2)
	margin.add_theme_constant_override("margin_bottom", 6)
	margin.visible = expanded
	wrapper.add_child(margin)

	var fields_box := VBoxContainer.new()
	fields_box.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	fields_box.add_theme_constant_override("separation", 4)
	margin.add_child(fields_box)

	header_btn.pressed.connect(func() -> void:
		expand_section(sec_id, not margin.visible)
	)

	var field_rows: Array[Dictionary] = []
	for field_spec: Dictionary in sec["fields"]:
		var row_ctrl := _build_field_control(field_spec)
		fields_box.add_child(row_ctrl)
		field_rows.append({
			"path": str(field_spec["path"]),
			"label": str(field_spec["label"]),
			"row": row_ctrl,
		})

	_sections_by_id[sec_id] = {
		"title": title,
		"button": header_btn,
		"body": margin,
		"wrapper": wrapper,
		"rows": field_rows,
	}
	return wrapper


func _build_field_control(spec: Dictionary) -> Control:
	var path := str(spec["path"])
	var kind := str(spec["kind"])
	var tip := "%s\nJSON: %s" % [str(spec.get("tooltip", "")), path]

	var row := HBoxContainer.new()
	row.add_theme_constant_override("separation", 5)
	row.tooltip_text = tip

	var lbl := Label.new()
	lbl.text = str(spec["label"])
	lbl.custom_minimum_size = Vector2(182.0, 0.0)
	lbl.clip_text = true
	lbl.tooltip_text = tip
	lbl.mouse_filter = Control.MOUSE_FILTER_PASS
	row.add_child(lbl)

	if kind == "float" or kind == "int":
		var is_int := kind == "int"
		var slider := HSlider.new()
		slider.min_value = float(spec["min"])
		slider.max_value = float(spec["max"])
		slider.step = float(spec["step"])
		slider.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		slider.size_flags_vertical = Control.SIZE_SHRINK_CENTER
		slider.tooltip_text = tip
		row.add_child(slider)

		var spin := SpinBox.new()
		spin.min_value = float(spec["min"])
		spin.max_value = float(spec["max"])
		spin.step = float(spec["step"]) if is_int else 0.0001
		spin.custom_minimum_size = Vector2(86.0, 0.0)
		spin.tooltip_text = tip
		row.add_child(spin)

		var reset_btn := _make_reset_button(path)
		row.add_child(reset_btn)

		slider.drag_started.connect(func() -> void:
			_slider_dragging = true
		)
		slider.drag_ended.connect(func(_changed: bool) -> void:
			_slider_dragging = false
			if not _suppress_signals:
				_schedule_auto_preview()
		)
		slider.value_changed.connect(func(v: float) -> void:
			if _suppress_signals:
				return
			var val: Variant = int(round(v)) if is_int else snappedf(v, float(spec["step"]))
			_on_user_field_edited(path, val)
		)
		spin.value_changed.connect(func(v: float) -> void:
			if _suppress_signals:
				return
			var val: Variant = int(round(v)) if is_int else snappedf(v, 0.0001)
			_on_user_field_edited(path, val)
			if not _slider_dragging:
				_schedule_auto_preview()
		)
		_controls_by_path[path] = {"kind": kind, "row": row, "slider": slider, "spin": spin}

	elif kind == "opt_float":
		var check := CheckBox.new()
		check.tooltip_text = "Enable optional parameter " + path
		row.add_child(check)

		var slider := HSlider.new()
		slider.min_value = float(spec["min"])
		slider.max_value = float(spec["max"])
		slider.step = float(spec["step"])
		slider.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		slider.size_flags_vertical = Control.SIZE_SHRINK_CENTER
		row.add_child(slider)

		var spin := SpinBox.new()
		spin.min_value = float(spec["min"])
		spin.max_value = float(spec["max"])
		spin.step = 0.0001
		spin.custom_minimum_size = Vector2(82.0, 0.0)
		row.add_child(spin)

		var reset_btn := _make_reset_button(path)
		row.add_child(reset_btn)

		check.toggled.connect(func(enabled: bool) -> void:
			if _suppress_signals:
				return
			slider.editable = enabled
			spin.editable = enabled
			if enabled:
				_on_user_field_edited(path, snappedf(spin.value, 0.0001))
			else:
				SpeciesSchema.clear_optional_value(_species_doc, path)
				_set_dirty(true)
			_schedule_auto_preview()
		)
		slider.drag_started.connect(func() -> void: _slider_dragging = true)
		slider.drag_ended.connect(func(_c: bool) -> void:
			_slider_dragging = false
			if not _suppress_signals:
				_schedule_auto_preview()
		)
		slider.value_changed.connect(func(v: float) -> void:
			if _suppress_signals or not check.button_pressed:
				return
			_on_user_field_edited(path, snappedf(v, float(spec["step"])))
		)
		spin.value_changed.connect(func(v: float) -> void:
			if _suppress_signals or not check.button_pressed:
				return
			_on_user_field_edited(path, snappedf(v, 0.0001))
			if not _slider_dragging:
				_schedule_auto_preview()
		)
		_controls_by_path[path] = {"kind": kind, "row": row, "check": check, "slider": slider, "spin": spin}

	elif kind == "enum":
		var opt := OptionButton.new()
		opt.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		var options: Array = spec["options"]
		for i in options.size():
			opt.add_item(str(options[i]), i)
		opt.item_selected.connect(func(idx: int) -> void:
			if _suppress_signals:
				return
			_on_user_field_edited(path, str(options[idx]))
			_schedule_auto_preview()
		)
		row.add_child(opt)
		row.add_child(_make_reset_button(path))
		_controls_by_path[path] = {"kind": kind, "row": row, "option": opt, "options": options}

	elif kind == "combo":
		var opt := OptionButton.new()
		var presets: Array = spec["options"]
		for i in presets.size():
			opt.add_item(str(presets[i]), i)
		opt.add_item("Custom", presets.size())
		row.add_child(opt)

		var edit := LineEdit.new()
		edit.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		edit.custom_minimum_size = Vector2(96.0, 0.0)
		row.add_child(edit)
		row.add_child(_make_reset_button(path))

		opt.item_selected.connect(func(idx: int) -> void:
			if _suppress_signals or idx >= presets.size():
				return
			var chosen := str(presets[idx])
			edit.text = chosen
			_on_user_field_edited(path, chosen)
			_schedule_auto_preview()
		)
		edit.text_changed.connect(func(txt: String) -> void:
			if _suppress_signals:
				return
			var clean := txt.strip_edges()
			var found := presets.find(clean)
			_suppress_signals = true
			opt.selected = found if found >= 0 else presets.size()
			_suppress_signals = false
			_on_user_field_edited(path, clean)
			_schedule_auto_preview()
		)
		_controls_by_path[path] = {"kind": kind, "row": row, "option": opt, "edit": edit, "options": presets}

	return row


func _make_reset_button(path: String) -> Button:
	var btn := Button.new()
	btn.text = "↺"
	btn.tooltip_text = "Reset %s to default" % path
	btn.pressed.connect(func() -> void:
		SpeciesSchema.reset_field(_species_doc, path, _field_specs)
		var adjusted := SpeciesSchema.enforce_constraints(_species_doc, path, _field_specs)
		_refresh_control_from_doc(path)
		for partner in adjusted:
			_refresh_control_from_doc(partner)
		if path == "habit":
			_update_habit_dimming()
		_set_dirty(true)
		_schedule_auto_preview()
	)
	return btn


func _on_user_field_edited(path: String, value: Variant) -> void:
	SpeciesSchema.set_value(_species_doc, path, value)
	var adjusted := SpeciesSchema.enforce_constraints(_species_doc, path, _field_specs)
	_refresh_control_from_doc(path)
	for partner in adjusted:
		_refresh_control_from_doc(partner)
	if path == "habit":
		_update_habit_dimming()
	_set_dirty(true)


func _load_document_into_ui(doc: Dictionary, file_path: String) -> void:
	_species_doc = doc.duplicate(true)
	_current_file_path = file_path
	_suppress_signals = true
	if _species_id_edit != null:
		_species_id_edit.text = str(_species_doc.get("id", "custom-tree"))
	if _height_spin != null:
		_height_spin.value = clampf(float(SpeciesSchema.get_value(_species_doc, "default_height_m", _field_specs)), 1.0, 320.0)
	_suppress_signals = false
	for path in _controls_by_path.keys():
		_refresh_control_from_doc(str(path))
	_update_habit_dimming()
	_update_height_preset_highlights()
	_pending_auto_frame = true


func _refresh_control_from_doc(path: String) -> void:
	if not _controls_by_path.has(path):
		return
	var entry: Dictionary = _controls_by_path[path]
	var kind := str(entry["kind"])
	_suppress_signals = true
	if kind == "float" or kind == "int":
		var val := float(SpeciesSchema.get_value(_species_doc, path, _field_specs))
		(entry["spin"] as SpinBox).set_value_no_signal(val)
		(entry["slider"] as HSlider).set_value_no_signal(val)
	elif kind == "opt_float":
		var present := SpeciesSchema.has_optional_value(_species_doc, path)
		var val := float(SpeciesSchema.get_value(_species_doc, path, _field_specs))
		var chk := entry["check"] as CheckBox
		var sld := entry["slider"] as HSlider
		var spn := entry["spin"] as SpinBox
		chk.set_pressed_no_signal(present)
		sld.set_value_no_signal(val)
		spn.set_value_no_signal(val)
		sld.editable = present
		spn.editable = present
	elif kind == "enum":
		var str_val := str(SpeciesSchema.get_value(_species_doc, path, _field_specs))
		var options: Array = entry["options"]
		var idx := options.find(str_val)
		(entry["option"] as OptionButton).selected = maxi(0, idx)
	elif kind == "combo":
		var str_val := str(SpeciesSchema.get_value(_species_doc, path, _field_specs))
		var presets: Array = entry["options"]
		var idx := presets.find(str_val)
		(entry["option"] as OptionButton).selected = idx if idx >= 0 else presets.size()
		var edit := entry["edit"] as LineEdit
		if edit.text != str_val:
			edit.text = str_val
	_suppress_signals = false


func _update_habit_dimming() -> void:
	var is_spreading := str(SpeciesSchema.get_value(_species_doc, "habit", _field_specs)) == "spreading"
	for path in _controls_by_path.keys():
		var p := str(path)
		if p.begins_with("spread."):
			var row := (_controls_by_path[p] as Dictionary)["row"] as Control
			row.modulate = Color(1.0, 1.0, 1.0, 1.0 if is_spreading else 0.58)


func _on_height_preset_pressed(preset_m: float) -> void:
	set_preview_height(preset_m, true)


func _update_height_preset_highlights() -> void:
	if _height_spin == null:
		return
	var cur := _height_spin.value
	for key in _preset_buttons.keys():
		var btn := _preset_buttons[key] as Button
		btn.set_pressed_no_signal(is_equal_approx(cur, float(key)))


func _apply_parameter_filter(query: String) -> void:
	var q := query.strip_edges().to_lower()
	for sec_id in _sections_by_id.keys():
		var sec: Dictionary = _sections_by_id[sec_id]
		var any_match := false
		for item: Dictionary in sec["rows"]:
			var row := item["row"] as Control
			var matched := q.is_empty() or str(item["label"]).to_lower().contains(q) or str(item["path"]).to_lower().contains(q)
			row.visible = matched
			if matched:
				any_match = true
		(sec["wrapper"] as Control).visible = any_match
		if not q.is_empty() and any_match:
			expand_section(str(sec_id), true)


func _schedule_auto_preview() -> void:
	if _auto_preview_check == null or not _auto_preview_check.button_pressed:
		return
	if DisplayServer.get_name() == "headless":
		return
	_debounce_remaining = DEBOUNCE_SEC
	set_process(true)


func _on_species_dropdown_selected(idx: int) -> void:
	if _suppress_signals:
		return
	if idx >= 0 and idx < _species_files.size():
		open_species_path(str(_species_files[idx]["path"]), not _runner.baker_binary_path.is_empty())


func _on_build_baker_pressed() -> void:
	_build_baker_btn.disabled = true
	_status("Building tree-baker release binary via cargo...", Color(0.95, 0.82, 0.40))
	if not _runner.request_build_baker():
		_build_baker_btn.disabled = false


func _on_build_finished(res: Dictionary) -> void:
	_build_baker_btn.disabled = false
	_sync_paths_to_ui()
	if bool(res.get("ok", false)):
		_status("Built tree-baker in %.1fs" % (float(res.get("elapsed_ms", 0.0)) / 1000.0), Color(0.58, 0.92, 0.66))
		paths_changed.emit(_runner.baker_binary_path, _runner.species_dir_path, _runner.budget_file_path)
	else:
		var err := str(res.get("error", "Build failed."))
		_status(err, Color(1.0, 0.48, 0.42))
		_preview.show_error(err)


func _on_bake_started(_req_id: int) -> void:
	_preview.set_baking_state(true)


func _on_bake_finished(res: Dictionary) -> void:
	if not bool(res.get("ok", false)):
		_preview.show_error(str(res.get("error", "Bake failed.")))
		_status("Bake failed — see message below viewport.", Color(1.0, 0.52, 0.42))
		return
	var view_res: Dictionary = _preview.load_bake_result(res, _pending_auto_frame)
	_pending_auto_frame = false
	_last_turnaround_ms = float(view_res.get("total_ms", res.get("cli_ms", 0.0)))


func _sync_paths_to_ui() -> void:
	if _baker_path_edit != null:
		_baker_path_edit.text = _runner.baker_binary_path
	if _species_dir_edit != null:
		_species_dir_edit.text = _runner.species_dir_path
	if _budget_path_edit != null:
		_budget_path_edit.text = _runner.budget_file_path
	_update_baker_badge()
	if _paths_panel != null and (_runner.baker_binary_path.is_empty() or not FileAccess.file_exists(_runner.baker_binary_path)):
		_paths_panel.visible = true


func _update_baker_badge() -> void:
	if _baker_status_badge == null:
		return
	var bin_path := str(_runner.baker_binary_path)
	var ready := not bin_path.is_empty() and FileAccess.file_exists(bin_path)
	if ready:
		_baker_status_badge.text = "Baker ready: " + bin_path.get_file()
		_baker_status_badge.modulate = Color(0.60, 0.92, 0.68)
	else:
		_baker_status_badge.text = "tree-baker binary not found — build or locate below"
		_baker_status_badge.modulate = Color(0.98, 0.72, 0.38)


func _set_dirty(dirty: bool) -> void:
	_is_dirty = dirty
	if _save_btn != null:
		_save_btn.text = "Save *" if dirty else "Save"


func _status(text: String, colour: Color) -> void:
	if _file_status_label != null:
		_file_status_label.text = text
		_file_status_label.modulate = colour


func _build_file_dialogs() -> void:
	_open_dialog = FileDialog.new()
	_open_dialog.access = FileDialog.ACCESS_FILESYSTEM
	_open_dialog.file_mode = FileDialog.FILE_MODE_OPEN_FILE
	_open_dialog.filters = PackedStringArray(["*.json ; Tree Species JSON"])
	_open_dialog.file_selected.connect(func(p: String) -> void:
		open_species_path(p, not _runner.baker_binary_path.is_empty())
	)
	add_child(_open_dialog)

	_save_dialog = FileDialog.new()
	_save_dialog.access = FileDialog.ACCESS_FILESYSTEM
	_save_dialog.file_mode = FileDialog.FILE_MODE_SAVE_FILE
	_save_dialog.filters = PackedStringArray(["*.json ; Tree Species JSON"])
	_save_dialog.file_selected.connect(func(p: String) -> void:
		save_species_as(p)
	)
	add_child(_save_dialog)

	_baker_dialog = FileDialog.new()
	_baker_dialog.access = FileDialog.ACCESS_FILESYSTEM
	_baker_dialog.file_mode = FileDialog.FILE_MODE_OPEN_FILE
	_baker_dialog.file_selected.connect(func(p: String) -> void:
		_runner.baker_binary_path = p
		_sync_paths_to_ui()
		paths_changed.emit(_runner.baker_binary_path, _runner.species_dir_path, _runner.budget_file_path)
	)
	add_child(_baker_dialog)

	_dir_dialog = FileDialog.new()
	_dir_dialog.access = FileDialog.ACCESS_FILESYSTEM
	_dir_dialog.file_mode = FileDialog.FILE_MODE_OPEN_DIR
	_dir_dialog.dir_selected.connect(func(d: String) -> void:
		_runner.species_dir_path = d
		_sync_paths_to_ui()
		refresh_species_list()
		paths_changed.emit(_runner.baker_binary_path, _runner.species_dir_path, _runner.budget_file_path)
	)
	add_child(_dir_dialog)

	_budget_dialog = FileDialog.new()
	_budget_dialog.access = FileDialog.ACCESS_FILESYSTEM
	_budget_dialog.file_mode = FileDialog.FILE_MODE_OPEN_FILE
	_budget_dialog.filters = PackedStringArray(["*.json ; Tree Budget JSON"])
	_budget_dialog.file_selected.connect(func(p: String) -> void:
		_runner.budget_file_path = p
		_sync_paths_to_ui()
		paths_changed.emit(_runner.baker_binary_path, _runner.species_dir_path, _runner.budget_file_path)
	)
	add_child(_budget_dialog)
