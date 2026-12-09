@tool
extends EditorPlugin

const TreeEditorDock := preload("res://addons/tree_crafter/tree_editor_dock.gd")

const METADATA_SECTION := "tree_crafter"
const KEY_BAKER_PATH := "baker_binary_path"
const KEY_SPECIES_DIR := "species_dir_path"
const KEY_BUDGET_PATH := "budget_file_path"
const SCENE_PREVIEW_NAME := "TreeCrafterPreview"

var _workspace: Control
var _spatial_shortcut_btn: Button
var _initial_bake_done := false


func _enter_tree() -> void:
	_workspace = TreeEditorDock.new()
	_workspace.visible = false
	EditorInterface.get_editor_main_screen().add_child(_workspace)
	_restore_saved_paths()
	_workspace.paths_changed.connect(_on_paths_changed)
	_workspace.place_in_scene_requested.connect(_on_place_in_scene_requested)

	_spatial_shortcut_btn = Button.new()
	_spatial_shortcut_btn.text = "Trees"
	_spatial_shortcut_btn.flat = true
	_spatial_shortcut_btn.tooltip_text = "Open Tree Crafter species workspace"
	var icon := _get_plugin_icon()
	if icon != null:
		_spatial_shortcut_btn.icon = icon
	_spatial_shortcut_btn.pressed.connect(func() -> void:
		EditorInterface.set_main_screen_editor(_get_plugin_name())
	)
	add_control_to_container(CONTAINER_SPATIAL_EDITOR_MENU, _spatial_shortcut_btn)


func _exit_tree() -> void:
	if _spatial_shortcut_btn != null:
		remove_control_from_container(CONTAINER_SPATIAL_EDITOR_MENU, _spatial_shortcut_btn)
		_spatial_shortcut_btn.queue_free()
		_spatial_shortcut_btn = null
	if _workspace != null:
		_workspace.queue_free()
		_workspace = null


func _has_main_screen() -> bool:
	return true


func _make_visible(visible: bool) -> void:
	if _workspace == null:
		return
	_workspace.set_workspace_visible(visible)
	if visible and not _initial_bake_done and DisplayServer.get_name() != "headless":
		var runner: Node = _workspace.get_runner()
		if not str(runner.baker_binary_path).is_empty() and FileAccess.file_exists(str(runner.baker_binary_path)):
			_initial_bake_done = true
			_workspace.trigger_live_preview(true)


func _get_plugin_name() -> String:
	return "Trees"


func _get_plugin_icon() -> Texture2D:
	var theme := EditorInterface.get_editor_theme()
	if theme != null:
		for icon_name in ["MeshInstance3D", "Node3D"]:
			if theme.has_icon(icon_name, "EditorIcons"):
				return theme.get_icon(icon_name, "EditorIcons")
	return null


func get_workspace() -> Control:
	return _workspace


func _restore_saved_paths() -> void:
	var settings := EditorInterface.get_editor_settings()
	if settings == null:
		return
	var baker := str(settings.get_project_metadata(METADATA_SECTION, KEY_BAKER_PATH, ""))
	var sp_dir := str(settings.get_project_metadata(METADATA_SECTION, KEY_SPECIES_DIR, ""))
	var budget := str(settings.get_project_metadata(METADATA_SECTION, KEY_BUDGET_PATH, ""))
	_workspace.configure_paths(baker, sp_dir, budget)


func _on_paths_changed(baker_path: String, species_dir: String, budget_path: String) -> void:
	var settings := EditorInterface.get_editor_settings()
	if settings == null:
		return
	settings.set_project_metadata(METADATA_SECTION, KEY_BAKER_PATH, baker_path)
	settings.set_project_metadata(METADATA_SECTION, KEY_SPECIES_DIR, species_dir)
	settings.set_project_metadata(METADATA_SECTION, KEY_BUDGET_PATH, budget_path)


func _on_place_in_scene_requested(preview_node: Node3D) -> void:
	var scene_root := EditorInterface.get_edited_scene_root()
	if not (scene_root is Node3D):
		preview_node.free()
		return
	var existing := scene_root.get_node_or_null(SCENE_PREVIEW_NAME)
	if existing != null:
		scene_root.remove_child(existing)
		existing.queue_free()
	preview_node.name = SCENE_PREVIEW_NAME
	scene_root.add_child(preview_node)
	assign_owner_recursive(preview_node, scene_root)
	EditorInterface.set_main_screen_editor("3D")


static func assign_owner_recursive(node: Node, owner_node: Node) -> void:
	node.owner = owner_node
	for child in node.get_children():
		assign_owner_recursive(child, owner_node)
