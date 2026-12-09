extends SceneTree

const SpeciesSchema := preload("res://addons/tree_crafter/species_schema.gd")
const BakerRunner := preload("res://addons/tree_crafter/baker_runner.gd")
const TreeEditorDock := preload("res://addons/tree_crafter/tree_editor_dock.gd")
const TreeEditorPlugin := preload("res://addons/tree_crafter/plugin.gd")
const PreviewMaterials := preload("res://addons/tree_crafter/preview_materials.gd")

const PASS_LINE := "TREE CRAFTER TEST: PASS"

var _failures: Array[String] = []


func _initialize() -> void:
	_run.call_deferred()


func _run() -> void:
	var project_root := ProjectSettings.globalize_path("res://").trim_suffix("/")
	var base_tmp := OS.get_environment("TMPDIR").strip_edges()
	if base_tmp.is_empty() or not DirAccess.dir_exists_absolute(base_tmp):
		base_tmp = OS.get_cache_dir()
	var scratch := base_tmp.path_join("tree_crafter_test_%d" % OS.get_process_id())
	DirAccess.make_dir_recursive_absolute(scratch)

	var baker_bin := BakerRunner.discover_baker_binary(project_root)
	if baker_bin.is_empty() or not FileAccess.file_exists(baker_bin):
		var build_res := BakerRunner.build_baker_sync(project_root, scratch.path_join("baker-target"))
		if bool(build_res.get("ok", false)):
			baker_bin = str(build_res.get("binary_path", ""))
		else:
			printerr("FAIL: auto-build tree-baker failed: %s" % str(build_res.get("error", "")))
	var species_dir := BakerRunner.discover_species_dir(project_root)
	var budget_file := BakerRunner.discover_budget_file(project_root)

	_check(not baker_bin.is_empty() and FileAccess.file_exists(baker_bin), "discovered or built tree-baker release binary: %s" % baker_bin)
	_check(not species_dir.is_empty() and DirAccess.dir_exists_absolute(species_dir), "discovered species directory: %s" % species_dir)
	_check(not budget_file.is_empty() and FileAccess.file_exists(budget_file), "discovered budget.json: %s" % budget_file)
	if not _failures.is_empty():
		_remove_dir_recursive(scratch)
		_finish()
		return

	var dock := TreeEditorDock.new()
	root.add_child(dock)
	await process_frame
	dock.configure_paths(baker_bin, species_dir, budget_file)

	_test_ui_schema_and_controls(dock)
	_test_editor_importer_mesh_extraction(dock)
	_test_non_lossy_species_loads(dock, species_dir, scratch, baker_bin, budget_file)
	_test_constraints_and_security(dock, scratch)
	_test_live_preview_and_byte_identical_cli_roundtrip(dock, species_dir, scratch, baker_bin, budget_file)

	dock.queue_free()
	await process_frame
	_remove_dir_recursive(scratch)
	_finish()


func _test_ui_schema_and_controls(dock: Control) -> void:
	var sections := SpeciesSchema.ui_sections()
	_check(sections.size() == 7, "UI exposes 7 logical collapsible sections (got %d)" % sections.size())
	var expected_controls := 0
	for sec in sections:
		expected_controls += (sec["fields"] as Array).size()
		dock.expand_section(str(sec["id"]), true)
		dock.expand_section(str(sec["id"]), false)
	_check(dock.get_control_count() == expected_controls, "UI instantiated all %d parameter controls (got %d)" % [expected_controls, dock.get_control_count()])
	_check(expected_controls >= 140, "all species schema parameters are bound in UI (%d controls)" % expected_controls)

	for preset in [30.0, 80.0, 150.0, 260.0]:
		dock.set_preview_height(preset, false)
	dock.set_seed(42, false)
	dock.set_stage("ancient", false)
	dock.set_stage("mature", false)


func _test_editor_importer_mesh_extraction(dock: Control) -> void:
	var viewport: Control = dock.get_preview_viewport()
	var holder := Node3D.new()
	var imp_node := ImporterMeshInstance3D.new()
	imp_node.name = "bark"
	var imp_mesh := ImporterMesh.new()
	var box := BoxMesh.new()
	var mat := StandardMaterial3D.new()
	mat.resource_name = "tree_bark"
	imp_mesh.add_surface(Mesh.PRIMITIVE_TRIANGLES, box.get_mesh_arrays(), [], {}, mat, "bark")
	imp_node.mesh = imp_mesh
	holder.add_child(imp_node)
	var extracted: Array[Dictionary] = []
	viewport.get_script().call("_collect_parts_recursive", holder, extracted)
	holder.free()
	_check(extracted.size() == 1 and str(extracted[0]["material"]) == "tree_bark" and extracted[0]["mesh"] is Mesh,
		"editor-mode ImporterMeshInstance3D GLTF parts extract into renderable Mesh surfaces")

	var fake_scene_root := Node3D.new()
	var placed_preview := Node3D.new()
	var placed_group := Node3D.new()
	var placed_leaf := MeshInstance3D.new()
	placed_group.add_child(placed_leaf)
	placed_preview.add_child(placed_group)
	fake_scene_root.add_child(placed_preview)
	TreeEditorPlugin.assign_owner_recursive(placed_preview, fake_scene_root)
	_check(
		placed_preview.owner == fake_scene_root and placed_group.owner == fake_scene_root and placed_leaf.owner == fake_scene_root,
		"scene placement assigns owner recursively across preview hierarchy"
	)
	fake_scene_root.free()


func _test_non_lossy_species_loads(
	dock: Control,
	species_dir: String,
	scratch: String,
	baker_bin: String,
	budget_file: String
) -> void:
	for sp_name in ["world-tree.json", "redwood-conifer.json", "weeping-willow.json", "meadow-shrub.json"]:
		var full_path := species_dir.path_join(sp_name)
		var loaded: bool = dock.open_species_path(full_path, false)
		_check(loaded, "loaded %s into editor UI" % sp_name)

	var redwood_path := species_dir.path_join("redwood-conifer.json")
	dock.open_species_path(redwood_path, false)
	_check(is_equal_approx(float(dock.get_parameter("flare.flute_amount")), 0.026), "sub-centi float 0.026 preserved without slider quantization")
	_check(is_equal_approx(float(dock.get_parameter("flare.height")), 0.165), "three-decimal float 0.165 preserved on load")

	var shrub_orig := species_dir.path_join("meadow-shrub.json")
	var shrub_saved := scratch.path_join("unmodified_shrub.json")
	dock.open_species_path(shrub_orig, false)
	_check(dock.save_species_as(shrub_saved), "saved unmodified meadow-shrub.json via addon")

	var out_a := scratch.path_join("shrub_orig_bake")
	var out_b := scratch.path_join("shrub_saved_bake")
	_run_cli_body_bake(baker_bin, shrub_orig, budget_file, out_a, 3.0, 5)
	_run_cli_body_bake(baker_bin, shrub_saved, budget_file, out_b, 3.0, 5)
	for rel in ["body_lod0.glb", "body_lod1.glb", "body_lod2.glb", "body.json"]:
		var bytes_a := FileAccess.get_file_as_bytes(out_a.path_join(rel))
		var bytes_b := FileAccess.get_file_as_bytes(out_b.path_join(rel))
		_check(not bytes_a.is_empty() and bytes_a == bytes_b, "unmodified load->save round-trip is byte-identical on %s" % rel)


func _test_constraints_and_security(dock: Control, scratch: String) -> void:
	dock.new_species("constraint-probe")
	dock.set_parameter("spread.split_levels_max", 2, false)
	dock.set_parameter("spread.split_levels_min", 3, false)
	_check(int(dock.get_parameter("spread.split_levels_max")) == 3, "raising split_levels_min above max lifts split_levels_max to 3")

	dock.set_parameter("bark.texture_px", 2048, false)
	dock.set_parameter("bark.tile_m", 12.0, false)
	_check(int(dock.get_parameter("bark.texture_px")) >= 3072, "raising bark.tile_m enforces >= 256 texels/m")

	var constrained_path := scratch.path_join("constraint-probe.json")
	_check(dock.save_species_as(constrained_path), "constrained species passes tree-baker validate on save")

	var runner: Node = dock.get_runner()
	var flag_attempt: Dictionary = runner.validate_species_file_sync("--malicious-flag")
	_check(not bool(flag_attempt.get("ok", true)), "runner refuses leading-dash argument injection path")
	var ctrl_attempt: Dictionary = runner.validate_species_file_sync("/tmp/bad\npath.json")
	_check(not bool(ctrl_attempt.get("ok", true)), "runner refuses control characters in file path")

	var high_seed_work := scratch.path_join("high_seed_site_work")
	var high_seed_res: Dictionary = runner.bake_sync({
		"doc": SpeciesSchema.default_document("high-seed-shrub"),
		"seed": 42819,
		"stage": "sapling",
		"height_m": 4.0,
		"include_site": true,
		"fast_preview": true,
		"work_dir": high_seed_work,
	})
	_check(bool(high_seed_res.get("ok", false)), "site preview wraps seeds > 63 into valid 0..63 body variant range")


func _test_live_preview_and_byte_identical_cli_roundtrip(
	dock: Control,
	species_dir: String,
	scratch: String,
	baker_bin: String,
	budget_file: String
) -> void:
	var source_path := species_dir.path_join("world-tree.json")
	_check(dock.open_species_path(source_path, false), "opened world-tree.json for tuning")

	dock.set_parameter("spread.knots", 0.62, false)
	dock.set_parameter("spread.limbs_per_scaffold", 6, false)
	dock.set_parameter("spread.split_levels_max", 3, false)
	dock.set_parameter("canopy.kit.droop", 0.44, false)
	dock.set_parameter("stamps.ridge_ratio", 1.90, false)
	dock.set_parameter("palette.bark", "bark_swamp", false)
	dock.set_seed(7, false)
	dock.set_stage("mature", false)
	dock.set_preview_height(30.0, false)

	var runner: Node = dock.get_runner()
	var addon_work := scratch.path_join("addon_preview_work")
	var preview_params := {
		"doc": dock.get_species_document(),
		"seed": 7,
		"stage": "mature",
		"height_m": 30.0,
		"include_site": true,
		"fast_preview": false,
		"work_dir": addon_work,
	}
	var bake_res: Dictionary = runner.bake_sync(preview_params)
	_check(bool(bake_res.get("ok", false)), "addon live preview site bake succeeded (cli %.0f ms)" % float(bake_res.get("cli_ms", 0.0)))
	if not bool(bake_res.get("ok", false)):
		return

	var viewport: Control = dock.get_preview_viewport()
	var load_res: Dictionary = viewport.load_bake_result(bake_res, true)
	_check(bool(load_res.get("ok", false)), "3D preview viewport loaded baked tree + ground (total %.0f ms)" % float(load_res.get("total_ms", 0.0)))

	var tree_holder: Node3D = viewport.get_tree_holder()
	var mesh_count := 0
	var multimesh_instances := 0
	var has_roots_mesh := false
	for child in tree_holder.get_children():
		if child is MeshInstance3D and (child as MeshInstance3D).mesh != null:
			mesh_count += 1
			if str(child.name).begins_with("roots"):
				has_roots_mesh = true
		elif child is MultiMeshInstance3D and (child as MultiMeshInstance3D).multimesh != null:
			multimesh_instances += (child as MultiMeshInstance3D).multimesh.instance_count
	_check(mesh_count >= 2, "preview tree holder contains bark and shadow/root MeshInstance3D nodes (%d)" % mesh_count)
	_check(multimesh_instances > 0, "preview tree holder populated instanced canopy MultiMesh (%d clusters)" % multimesh_instances)
	_check(has_roots_mesh, "preview tree holder loaded site roots mesh")
	_check(viewport.get_max_ground_raise_m() > 0.2, "preview viewport decoded positive HPCH ground displacement (+%.2f m)" % viewport.get_max_ground_raise_m())
	_check(viewport.get_ground_mesh().mesh != null, "preview viewport generated displaced terrain mesh")
	_check(viewport.get_scale_figure().get_child_count() >= 4, "preview viewport placed 1.80 m scale figure on displaced ground")
	_test_preview_wind(viewport)

	var body_params := preview_params.duplicate()
	body_params["include_site"] = false
	body_params["work_dir"] = scratch.path_join("addon_body_work")
	var body_res: Dictionary = viewport.load_bake_result(runner.bake_sync(body_params), true)
	_check(bool(body_res.get("ok", false)) and is_zero_approx(viewport.get_max_ground_raise_m()), "preview loads a bake without roots and ground")

	var saved_dir := scratch.path_join("saved_species")
	DirAccess.make_dir_recursive_absolute(saved_dir)
	var saved_file := saved_dir.path_join("world-tree.json")
	_check(dock.save_species_as(saved_file), "saved tuned world-tree.json and passed tree-baker validate")

	var cli_out := scratch.path_join("direct_cli_out")
	DirAccess.make_dir_recursive_absolute(cli_out)
	FileAccess.open(cli_out.path_join(".tree-baker-output"), FileAccess.WRITE).close()
	var addon_ops := addon_work.path_join("preview_ops.json")
	var addon_terrain := addon_work.path_join("flat_128.hpch")
	var cli_args := PackedStringArray([
		"bake",
		"--ops", addon_ops,
		"--species-dir", saved_dir,
		"--budget", budget_file,
		"--out-dir", cli_out,
		"--terrain", addon_terrain,
	])
	var cli_output: Array = []
	var cli_rc := OS.execute(baker_bin, cli_args, cli_output, true)
	_check(cli_rc == 0, "direct tree-baker CLI bake of saved species exited 0")
	if cli_rc != 0:
		return

	var addon_out := addon_work.path_join("out")
	var files_to_compare := PackedStringArray([
		"report.json",
		"library.json",
		"ground/delta_0_0.hpch",
		"sites/preview/site.json",
		"sites/preview/roots_lod0.glb",
		"sites/preview/roots_lod1.glb",
		"sites/preview/roots_lod2.glb",
	])
	var site_info: Dictionary = JSON.parse_string(FileAccess.get_file_as_string(cli_out.path_join("sites/preview/site.json")))
	var body_rel := str(site_info.get("body", "")).trim_suffix("/")
	for body_artifact in ["body.json", "body_lod0.glb", "body_lod1.glb", "body_lod2.glb"]:
		files_to_compare.append(body_rel.path_join(body_artifact))

	for rel_path in files_to_compare:
		var addon_bytes := FileAccess.get_file_as_bytes(addon_out.path_join(rel_path))
		var cli_bytes := FileAccess.get_file_as_bytes(cli_out.path_join(rel_path))
		_check(not cli_bytes.is_empty() and addon_bytes == cli_bytes, "byte-identical addon vs direct CLI output: %s (%d bytes)" % [rel_path, cli_bytes.size()])

	var tuned_body_out := scratch.path_join("tuned_body_out")
	var control_body_out := scratch.path_join("control_body_out")
	_run_cli_body_bake(baker_bin, saved_file, budget_file, tuned_body_out, 16.0, 7)
	dock.set_parameter("spread.knots", 0.05, false)
	var control_dir := scratch.path_join("control_species")
	DirAccess.make_dir_recursive_absolute(control_dir)
	var control_file := control_dir.path_join("world-tree.json")
	_check(dock.save_species_as(control_file), "saved mutated negative-control species")
	_run_cli_body_bake(baker_bin, control_file, budget_file, control_body_out, 16.0, 7)
	var tuned_glb := FileAccess.get_file_as_bytes(tuned_body_out.path_join("body_lod0.glb"))
	var control_glb := FileAccess.get_file_as_bytes(control_body_out.path_join("body_lod0.glb"))
	_check(not tuned_glb.is_empty() and tuned_glb != control_glb, "negative control: mutating spread.knots changes baked body_lod0.glb bytes")


func _test_preview_wind(viewport: Control) -> void:
	var holder: Node3D = viewport.get_tree_holder()
	_check(_wind_strengths(holder) == [0.0], "preview starts in still air")
	viewport.set_wind_strength(0.6)
	_check(_wind_strengths(holder) == [0.6], "wind reaches bark, canopy, roots and shadow hull alike")
	var placed: Node3D = viewport.build_standalone_preview_node()
	_check(_wind_strengths(placed) == [0.0], "a tree placed in a scene stands at rest")
	placed.free()
	viewport.set_wind_strength(0.0)
	_check(_wind_strengths(holder) == [0.0], "turning the wind off returns the tree to rest")

	_check(is_equal_approx(PreviewMaterials.sway_stiffness("leaf_conifer", 80.0), 1.35), "a tall conifer keeps its species stiffness")
	_check(PreviewMaterials.sway_stiffness("leaf_conifer", 4.0) > 5.0, "a small tree sways less far than a tall one")


func _wind_strengths(holder: Node3D) -> Array:
	var found := []
	for child: GeometryInstance3D in holder.get_children():
		var strength := snappedf((child.get_instance_shader_parameter("wind_primary") as Vector4).z, 0.001)
		if not found.has(strength):
			found.append(strength)
	return found


func _run_cli_body_bake(
	baker_bin: String,
	species_path: String,
	budget_file: String,
	out_dir: String,
	height_m: float,
	seed_val: int
) -> void:
	DirAccess.make_dir_recursive_absolute(out_dir)
	FileAccess.open(out_dir.path_join(".tree-baker-output"), FileAccess.WRITE).close()
	var out: Array = []
	var rc := OS.execute(baker_bin, PackedStringArray([
		"body",
		"--species", species_path,
		"--height", "%.1f" % height_m,
		"--stage", "mature",
		"--seed", "%d" % seed_val,
		"--budget", budget_file,
		"--out-dir", out_dir,
	]), out, true)
	_check(rc == 0, "CLI body bake succeeded for %s" % species_path.get_file())


func _remove_dir_recursive(path: String) -> void:
	var dir := DirAccess.open(path)
	if dir == null:
		return
	for f in dir.get_files():
		dir.remove(f)
	for sub in dir.get_directories():
		_remove_dir_recursive(path.path_join(sub))
	DirAccess.remove_absolute(path)


func _check(condition: bool, label: String) -> void:
	if condition:
		print("  ok: " + label)
	else:
		_failures.append(label)
		printerr("FAIL: " + label)


func _finish() -> void:
	if _failures.is_empty():
		print(PASS_LINE)
		quit(0)
	else:
		printerr("TREE CRAFTER TEST: FAILED (%d)" % _failures.size())
		quit(1)
