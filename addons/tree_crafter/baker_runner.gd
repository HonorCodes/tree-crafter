@tool
extends Node

signal bake_started(request_id: int)
signal bake_finished(result: Dictionary)
signal build_finished(result: Dictionary)

const SpeciesSchema := preload("res://addons/tree_crafter/species_schema.gd")

const LATTICE_SPACING_M := 2.0
const MAX_SITE_VARIANT := 63

var baker_binary_path := ""
var species_dir_path := ""
var budget_file_path := ""

var _mutex := Mutex.new()
var _active_task_id := -1
var _running := false
var _building := false
var _next_request_id := 1
var _queued_request: Dictionary = {}
var _completed_results: Array[Dictionary] = []
var _completed_builds: Array[Dictionary] = []


func _ready() -> void:
	auto_discover_paths()


func _process(_delta: float) -> void:
	var results: Array[Dictionary] = []
	var builds: Array[Dictionary] = []
	var to_start: Dictionary = {}
	_mutex.lock()
	if not _completed_results.is_empty():
		results.assign(_completed_results)
		_completed_results.clear()
	if not _completed_builds.is_empty():
		builds.assign(_completed_builds)
		_completed_builds.clear()
	if not _running and not _building and not _queued_request.is_empty():
		to_start = _queued_request.duplicate(true)
		_queued_request.clear()
		_running = true
	_mutex.unlock()

	if not results.is_empty() or not builds.is_empty():
		_reap_active_task()

	for b in builds:
		if b.get("ok", false) and not str(b.get("binary_path", "")).is_empty():
			baker_binary_path = str(b["binary_path"])
		build_finished.emit(b)

	for r in results:
		bake_finished.emit(r)

	if not to_start.is_empty():
		_launch_worker(to_start)


func _exit_tree() -> void:
	wait_idle()


func wait_idle() -> void:
	_mutex.lock()
	_queued_request.clear()
	_mutex.unlock()
	_reap_active_task()


func is_busy() -> bool:
	_mutex.lock()
	var busy := _running or _building
	_mutex.unlock()
	return busy


func auto_discover_paths() -> void:
	var project_root := _project_root()
	if baker_binary_path.is_empty() or not FileAccess.file_exists(baker_binary_path):
		baker_binary_path = discover_baker_binary(project_root)
	if species_dir_path.is_empty() or not DirAccess.dir_exists_absolute(species_dir_path):
		species_dir_path = discover_species_dir(project_root)
	if budget_file_path.is_empty() or not FileAccess.file_exists(budget_file_path):
		budget_file_path = discover_budget_file(project_root)


static func _project_root() -> String:
	return ProjectSettings.globalize_path("res://").trim_suffix("/")


static func _baker_exe_name() -> String:
	return "tree-baker.exe" if OS.get_name() == "Windows" else "tree-baker"


static func discover_baker_binary(project_root: String) -> String:
	var exe := _baker_exe_name()
	var env_bin := OS.get_environment("TREE_BAKER_BIN").strip_edges()
	if not env_bin.is_empty() and FileAccess.file_exists(env_bin):
		return env_bin
	var candidates := PackedStringArray()
	var cargo_target := OS.get_environment("CARGO_TARGET_DIR").strip_edges()
	if not cargo_target.is_empty():
		candidates.append(cargo_target.path_join("release").path_join(exe))
	candidates.append_array(PackedStringArray([
		project_root.path_join("tree-baker/target/release").path_join(exe),
		project_root.path_join("bin").path_join(exe),
	]))
	for path in candidates:
		if FileAccess.file_exists(path):
			return path
	var path_env := OS.get_environment("PATH")
	var sep := ";" if OS.get_name() == "Windows" else ":"
	for entry in path_env.split(sep, false):
		var candidate := entry.path_join(exe)
		if FileAccess.file_exists(candidate):
			return candidate
	var debug_build := project_root.path_join("tree-baker/target/debug").path_join(exe)
	if FileAccess.file_exists(debug_build):
		return debug_build
	return ""


static func discover_species_dir(project_root: String) -> String:
	for dir_path in [
		project_root.path_join("species"),
		project_root.path_join("tree-baker/fixtures/species"),
	]:
		if DirAccess.dir_exists_absolute(dir_path):
			return dir_path
	return ""


static func discover_budget_file(project_root: String) -> String:
	for file_path in [
		project_root.path_join("tree-baker/budget.json"),
		project_root.path_join("budget.json"),
	]:
		if FileAccess.file_exists(file_path):
			return file_path
	return ""


static func discover_cargo_manifest(project_root: String) -> String:
	var manifest := project_root.path_join("tree-baker/Cargo.toml")
	return manifest if FileAccess.file_exists(manifest) else ""


func list_species_files() -> Array[Dictionary]:
	var items: Array[Dictionary] = []
	if species_dir_path.is_empty() or not DirAccess.dir_exists_absolute(species_dir_path):
		return items
	var dir := DirAccess.open(species_dir_path)
	if dir == null:
		return items
	var files := dir.get_files()
	files.sort()
	for fname in files:
		if fname.ends_with(".json"):
			items.append({
				"id": fname.get_basename(),
				"name": fname,
				"path": species_dir_path.path_join(fname),
			})
	return items


func request_bake(params: Dictionary) -> int:
	var req := _prepare_request(params)
	var req_id := int(req["request_id"])
	var start_now := false
	_mutex.lock()
	if _running or _building:
		_queued_request = req
	else:
		_running = true
		start_now = true
	_mutex.unlock()
	if start_now:
		_launch_worker(req)
	return req_id


func bake_sync(params: Dictionary) -> Dictionary:
	var req := _prepare_request(params)
	return _execute_bake(req)


func validate_species_file_sync(species_file: String) -> Dictionary:
	var path_err := _validate_safe_path(baker_binary_path, "Baker binary")
	if not path_err.is_empty():
		return {"ok": false, "error": path_err}
	var sp_err := _validate_safe_path(species_file, "Species file")
	if not sp_err.is_empty():
		return {"ok": false, "error": sp_err}
	var args := PackedStringArray(["validate", "--species", species_file])
	var output: Array = []
	var exit_code := OS.execute(baker_binary_path, args, output, true)
	var raw_text := "\n".join(PackedStringArray(output)).strip_edges()
	if exit_code != 0:
		return {"ok": false, "exit_code": exit_code, "error": _extract_baker_error(raw_text, exit_code)}
	return {"ok": true, "exit_code": 0}


func request_build_baker() -> bool:
	var project_root := _project_root()
	var manifest := discover_cargo_manifest(project_root)
	if manifest.is_empty():
		build_finished.emit({"ok": false, "error": "Could not locate Cargo.toml for tree-baker."})
		return false
	_mutex.lock()
	if _running or _building:
		_mutex.unlock()
		return false
	_building = true
	_mutex.unlock()
	_reap_active_task()
	_active_task_id = WorkerThreadPool.add_task(_build_worker.bind(project_root), false, "build tree-baker")
	return true


static func build_baker_sync(project_root: String, target_dir := "") -> Dictionary:
	var manifest := discover_cargo_manifest(project_root)
	if manifest.is_empty():
		return {"ok": false, "elapsed_ms": 0.0, "error": "Could not locate Cargo.toml for tree-baker."}
	var manifest_err := _validate_safe_path(manifest, "Cargo manifest")
	if not manifest_err.is_empty():
		return {"ok": false, "elapsed_ms": 0.0, "error": manifest_err}
	var t0 := Time.get_ticks_usec()
	var args := PackedStringArray([
		"build",
		"--release",
		"--manifest-path",
		manifest,
		"-p",
		"tree-baker",
	])
	if not target_dir.is_empty():
		if target_dir.begins_with("-"):
			return {"ok": false, "elapsed_ms": 0.0, "error": "Target directory must not start with '-'."}
		for i in target_dir.length():
			if target_dir.unicode_at(i) < 32:
				return {"ok": false, "elapsed_ms": 0.0, "error": "Target directory contains control characters."}
		args.append("--target-dir")
		args.append(target_dir)
	var output: Array = []
	var exit_code := OS.execute("cargo", args, output, true)
	var elapsed_ms := float(Time.get_ticks_usec() - t0) / 1000.0
	var text := "\n".join(PackedStringArray(output)).strip_edges()
	if exit_code != 0:
		return {
			"ok": false,
			"elapsed_ms": elapsed_ms,
			"error": "cargo build failed (exit %d): %s" % [exit_code, text.right(600)],
		}
	var found := ""
	if not target_dir.is_empty():
		var candidate := target_dir.path_join("release").path_join(_baker_exe_name())
		if FileAccess.file_exists(candidate):
			found = candidate
	if found.is_empty():
		found = discover_baker_binary(project_root)
	return {
		"ok": not found.is_empty(),
		"binary_path": found,
		"elapsed_ms": elapsed_ms,
		"error": "" if not found.is_empty() else "Build succeeded, but tree-baker binary was not found in target/release.",
	}


func _build_worker(project_root: String) -> void:
	var res := build_baker_sync(project_root)
	_mutex.lock()
	_building = false
	_completed_builds.append(res)
	_mutex.unlock()


func _prepare_request(params: Dictionary) -> Dictionary:
	var req_id := _next_request_id
	_next_request_id += 1
	var doc: Dictionary = (params.get("doc", {}) as Dictionary).duplicate(true)
	var raw_id := str(doc.get("id", "preview-species"))
	var clean_id := raw_id if SpeciesSchema.is_valid_id(raw_id) else SpeciesSchema.sanitize_id(raw_id)
	doc["id"] = clean_id
	var stage := str(params.get("stage", "mature"))
	if not SpeciesSchema.STAGE_NAMES.has(stage):
		stage = "mature"
	var height_m := clampf(float(params.get("height_m", doc.get("default_height_m", 72.0))), 1.0, 320.0)
	var stage_scale := _stage_height_scale(doc, stage)
	if height_m * stage_scale > 320.0:
		height_m = floor((320.0 / maxf(stage_scale, 0.01)) * 10.0) / 10.0
	var seed_val := maxi(0, int(params.get("seed", 1)))
	var include_site := bool(params.get("include_site", true))
	var fast_preview := bool(params.get("fast_preview", false))
	var out_root := str(params.get("work_dir", _default_work_dir()))
	return {
		"request_id": req_id,
		"doc": doc,
		"species_id": clean_id,
		"stage": stage,
		"height_m": height_m,
		"seed": seed_val,
		"include_site": include_site,
		"fast_preview": fast_preview,
		"baker_binary": baker_binary_path,
		"budget_file": budget_file_path,
		"work_dir": out_root,
	}


func _launch_worker(req: Dictionary) -> void:
	_reap_active_task()
	bake_started.emit(int(req["request_id"]))
	_active_task_id = WorkerThreadPool.add_task(_bake_worker.bind(req), false, "tree-baker preview")


func _bake_worker(req: Dictionary) -> void:
	var result := _execute_bake(req)
	_mutex.lock()
	_running = false
	_completed_results.append(result)
	_mutex.unlock()


func _reap_active_task() -> void:
	if _active_task_id >= 0:
		WorkerThreadPool.wait_for_task_completion(_active_task_id)
		_active_task_id = -1


static func _execute_bake(req: Dictionary) -> Dictionary:
	var t0 := Time.get_ticks_usec()
	var req_id := int(req["request_id"])
	var bin_path := str(req["baker_binary"]).strip_edges()
	var bin_err := _validate_safe_path(bin_path, "Baker binary")
	if not bin_err.is_empty():
		return {"ok": false, "request_id": req_id, "error": bin_err}

	var work_dir := str(req["work_dir"])
	var sp_dir := work_dir.path_join("species")
	var out_dir := work_dir.path_join("out")
	if DirAccess.make_dir_recursive_absolute(sp_dir) != OK:
		return {"ok": false, "request_id": req_id, "error": "Failed to create preview work directory: %s" % sp_dir}
	if DirAccess.make_dir_recursive_absolute(out_dir) != OK:
		return {"ok": false, "request_id": req_id, "error": "Failed to create preview output directory: %s" % out_dir}
	var marker_file := FileAccess.open(out_dir.path_join(".tree-baker-output"), FileAccess.WRITE)
	if marker_file != null:
		marker_file.close()

	var budget_path := str(req["budget_file"]).strip_edges()
	if bool(req.get("fast_preview", false)):
		budget_path = work_dir.path_join("fast_preview_budget.json")
		if not FileAccess.file_exists(budget_path):
			_write_fast_preview_budget(budget_path)
	elif budget_path.is_empty() or not FileAccess.file_exists(budget_path):
		budget_path = work_dir.path_join("fallback_budget.json")
		_write_fallback_budget(budget_path)
	else:
		var b_err := _validate_safe_path(budget_path, "Budget file")
		if not b_err.is_empty():
			return {"ok": false, "request_id": req_id, "error": b_err}

	var species_id := str(req["species_id"])
	if not SpeciesSchema.is_valid_id(species_id):
		return {"ok": false, "request_id": req_id, "error": "Invalid species ID: %s" % species_id}
	var doc: Dictionary = req["doc"]
	var species_file := sp_dir.path_join(species_id + ".json")
	if SpeciesSchema.save_species_file(species_file, doc) != OK:
		return {"ok": false, "request_id": req_id, "error": "Failed to write preview species JSON."}

	var stage := str(req["stage"])
	var height_m := float(req["height_m"])
	var seed_val := int(req["seed"])
	var include_site := bool(req["include_site"])
	var args: PackedStringArray

	if include_site:
		var half_extent := snappedf(clampf(height_m * 1.8 + 64.0, 128.0, 640.0), LATTICE_SPACING_M * 2.0)
		var terrain_path := work_dir.path_join("flat_%d.hpch" % int(half_extent))
		if not FileAccess.file_exists(terrain_path):
			var terr_err := write_flat_hpch(terrain_path, half_extent)
			if terr_err != OK:
				return {"ok": false, "request_id": req_id, "error": "Failed to write preview HPCH terrain patch."}
		var ops_path := work_dir.path_join("preview_ops.json")
		var variant_id := posmod(seed_val, MAX_SITE_VARIANT + 1)
		var site_seed := maxi(1, (seed_val * 2654435761 + 1013904223) & 0x3fffffff)
		var ops_doc := {
			"format_version": 1,
			"tile": "preview_0_0",
			"placements": [
				{
					"id": "preview",
					"species": species_id,
					"stage": stage,
					"height_m": snappedf(height_m, 0.1),
					"variant": variant_id,
					"seed": site_seed,
					"position": [0.0, 0.0],
					"yaw_deg": 0.0,
					"scale": 1.0,
				},
			],
		}
		var ops_file := FileAccess.open(ops_path, FileAccess.WRITE)
		if ops_file == null:
			return {"ok": false, "request_id": req_id, "error": "Failed to write preview op list."}
		ops_file.store_string(JSON.stringify(ops_doc, "  ") + "\n")
		ops_file.close()
		args = PackedStringArray([
			"bake",
			"--ops", ops_path,
			"--species-dir", sp_dir,
			"--budget", budget_path,
			"--out-dir", out_dir,
			"--terrain", terrain_path,
		])
	else:
		args = PackedStringArray([
			"body",
			"--species", species_file,
			"--height", "%.1f" % height_m,
			"--stage", stage,
			"--seed", "%d" % seed_val,
			"--budget", budget_path,
			"--out-dir", out_dir,
		])

	var output: Array = []
	var exit_code := OS.execute(bin_path, args, output, true)
	var cli_ms := float(Time.get_ticks_usec() - t0) / 1000.0
	var raw_text := "\n".join(PackedStringArray(output)).strip_edges()
	if exit_code != 0:
		return {
			"ok": false,
			"request_id": req_id,
			"exit_code": exit_code,
			"cli_ms": cli_ms,
			"error": _extract_baker_error(raw_text, exit_code),
		}
	return {
		"ok": true,
		"request_id": req_id,
		"mode": "site" if include_site else "body",
		"out_dir": out_dir,
		"species_file": species_file,
		"species_id": species_id,
		"stage": stage,
		"height_m": height_m,
		"seed": seed_val,
		"cli_ms": cli_ms,
		"summary_raw": raw_text,
		"palette_bark": str(SpeciesSchema.get_value(doc, "palette.bark")),
		"palette_leaf": str(SpeciesSchema.get_value(doc, "palette.leaf")),
	}


static func write_flat_hpch(path: String, half_extent_m: float) -> Error:
	var cols := int(round(2.0 * half_extent_m / LATTICE_SPACING_M)) + 1
	var rows := cols
	var header := PackedByteArray()
	header.resize(28)
	var magic := "HPCH".to_ascii_buffer()
	for i in magic.size():
		header[i] = magic[i]
	header.encode_u32(4, 1)
	header.encode_float(8, -half_extent_m)
	header.encode_float(12, -half_extent_m)
	header.encode_float(16, LATTICE_SPACING_M)
	header.encode_u32(20, cols)
	header.encode_u32(24, rows)
	var heights := PackedByteArray()
	heights.resize(4 * cols * rows)
	var f := FileAccess.open(path, FileAccess.WRITE)
	if f == null:
		return FileAccess.get_open_error()
	f.store_buffer(header)
	f.store_buffer(heights)
	f.close()
	return OK


static func _validate_safe_path(path: String, label: String) -> String:
	if path.is_empty():
		return "%s is not configured." % label
	if path.begins_with("-"):
		return "%s must not start with '-'." % label
	for i in path.length():
		if path.unicode_at(i) < 32:
			return "%s contains control characters." % label
	if not FileAccess.file_exists(path):
		return "%s does not exist: %s" % [label, path]
	return ""


static func _extract_baker_error(raw_text: String, exit_code: int) -> String:
	for line in raw_text.split("\n", false):
		var trimmed := line.strip_edges()
		if trimmed.begins_with("{") and trimmed.ends_with("}"):
			var parsed: Variant = JSON.parse_string(trimmed)
			if parsed is Dictionary and (parsed as Dictionary).has("error"):
				var code := str((parsed as Dictionary).get("code", "ERROR"))
				return "%s: %s" % [code, str((parsed as Dictionary)["error"])]
	if raw_text.is_empty():
		return "tree-baker exited with code %d." % exit_code
	return raw_text


static func _stage_height_scale(doc: Dictionary, stage: String) -> float:
	var curve: Variant = doc.get("stage_curve")
	if curve is Array:
		for item in curve as Array:
			if item is Dictionary and str((item as Dictionary).get("stage", "")) == stage:
				return float((item as Dictionary).get("height_scale", 1.0))
	match stage:
		"sapling":
			return 0.2
		"young":
			return 0.55
		"ancient":
			return 1.15
		_:
			return 1.0


static func _default_work_dir() -> String:
	var tmp_env := OS.get_environment("TMPDIR").strip_edges()
	var base := tmp_env if not tmp_env.is_empty() and DirAccess.dir_exists_absolute(tmp_env) else OS.get_cache_dir()
	return base.path_join("tree_crafter_preview_%d" % OS.get_process_id())


static func _write_fallback_budget(path: String) -> void:
	var budget := {
		"format_version": 2,
		"enforce": false,
		"classes": [
			{"name": "bush", "min_height_m": 0, "body_lod0_triangles": 3000, "roots_lod0_triangles": 0, "detail": {"trunk_radial": 6, "bough_radial": 5, "twig_radial": 4, "weld_junctions": false, "fillet_rings": 1, "node_stride": 2, "canopy_instances": 32, "canopy_prototypes": 3, "shadow_proxy_triangles": 0, "lod2_mass_triangles": 240}},
			{"name": "small", "min_height_m": 4, "body_lod0_triangles": 6500, "roots_lod0_triangles": 0, "detail": {"trunk_radial": 10, "bough_radial": 6, "twig_radial": 4, "weld_junctions": false, "fillet_rings": 1, "node_stride": 2, "canopy_instances": 90, "canopy_prototypes": 3, "shadow_proxy_triangles": 0, "lod2_mass_triangles": 600}},
			{"name": "common", "min_height_m": 15, "body_lod0_triangles": 48000, "roots_lod0_triangles": 8000, "detail": {"trunk_radial": 24, "bough_radial": 8, "twig_radial": 5, "weld_junctions": true, "fillet_rings": 2, "node_stride": 1, "canopy_instances": 600, "canopy_prototypes": 4, "shadow_proxy_triangles": 3600, "lod2_mass_triangles": 1600}},
			{"name": "giant", "min_height_m": 60, "body_lod0_triangles": 96000, "roots_lod0_triangles": 18000, "detail": {"trunk_radial": 48, "bough_radial": 12, "twig_radial": 7, "weld_junctions": true, "fillet_rings": 3, "node_stride": 1, "canopy_instances": 1650, "canopy_prototypes": 4, "shadow_proxy_triangles": 4800, "lod2_mass_triangles": 2800}},
			{"name": "landmark", "min_height_m": 150, "body_lod0_triangles": 190000, "roots_lod0_triangles": 40000, "detail": {"trunk_radial": 72, "bough_radial": 16, "twig_radial": 9, "weld_junctions": true, "fillet_rings": 4, "node_stride": 1, "canopy_instances": 4800, "canopy_prototypes": 4, "shadow_proxy_triangles": 7200, "lod2_mass_triangles": 5600}},
			{"name": "colossus", "min_height_m": 220, "body_lod0_triangles": 480000, "roots_lod0_triangles": 85000, "detail": {"trunk_radial": 88, "bough_radial": 20, "twig_radial": 10, "weld_junctions": true, "fillet_rings": 4, "node_stride": 1, "canopy_instances": 6800, "canopy_prototypes": 4, "shadow_proxy_triangles": 7800, "lod2_mass_triangles": 7200}},
		],
	}
	var f := FileAccess.open(path, FileAccess.WRITE)
	if f != null:
		f.store_string(JSON.stringify(budget, "  ") + "\n")
		f.close()


static func _write_fast_preview_budget(path: String) -> void:
	var budget := {
		"format_version": 2,
		"enforce": false,
		"classes": [
			{"name": "bush", "min_height_m": 0, "body_lod0_triangles": 3000, "roots_lod0_triangles": 0, "detail": {"trunk_radial": 6, "bough_radial": 5, "twig_radial": 4, "weld_junctions": false, "fillet_rings": 1, "node_stride": 2, "canopy_instances": 32, "canopy_prototypes": 3, "shadow_proxy_triangles": 0, "lod2_mass_triangles": 120}},
			{"name": "small", "min_height_m": 4, "body_lod0_triangles": 6500, "roots_lod0_triangles": 0, "detail": {"trunk_radial": 10, "bough_radial": 6, "twig_radial": 4, "weld_junctions": false, "fillet_rings": 1, "node_stride": 2, "canopy_instances": 90, "canopy_prototypes": 3, "shadow_proxy_triangles": 0, "lod2_mass_triangles": 240}},
			{"name": "common", "min_height_m": 15, "body_lod0_triangles": 48000, "roots_lod0_triangles": 8000, "detail": {"trunk_radial": 16, "bough_radial": 7, "twig_radial": 4, "weld_junctions": false, "fillet_rings": 1, "node_stride": 2, "canopy_instances": 420, "canopy_prototypes": 3, "shadow_proxy_triangles": 600, "lod2_mass_triangles": 400}},
			{"name": "giant", "min_height_m": 60, "body_lod0_triangles": 96000, "roots_lod0_triangles": 18000, "detail": {"trunk_radial": 26, "bough_radial": 9, "twig_radial": 5, "weld_junctions": false, "fillet_rings": 1, "node_stride": 2, "canopy_instances": 1100, "canopy_prototypes": 3, "shadow_proxy_triangles": 900, "lod2_mass_triangles": 600}},
			{"name": "landmark", "min_height_m": 150, "body_lod0_triangles": 190000, "roots_lod0_triangles": 40000, "detail": {"trunk_radial": 36, "bough_radial": 11, "twig_radial": 6, "weld_junctions": false, "fillet_rings": 2, "node_stride": 2, "canopy_instances": 2400, "canopy_prototypes": 4, "shadow_proxy_triangles": 1200, "lod2_mass_triangles": 800}},
			{"name": "colossus", "min_height_m": 220, "body_lod0_triangles": 480000, "roots_lod0_triangles": 85000, "detail": {"trunk_radial": 44, "bough_radial": 12, "twig_radial": 7, "weld_junctions": false, "fillet_rings": 2, "node_stride": 2, "canopy_instances": 3200, "canopy_prototypes": 4, "shadow_proxy_triangles": 1500, "lod2_mass_triangles": 1000}},
		],
	}
	var f := FileAccess.open(path, FileAccess.WRITE)
	if f != null:
		f.store_string(JSON.stringify(budget, "  ") + "\n")
		f.close()
