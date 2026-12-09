@tool
extends RefCounted

const FORMAT_VERSION := 1
const STAGE_NAMES: Array[String] = ["sapling", "young", "mature", "ancient"]
const HEIGHT_PRESETS_M: Array[float] = [30.0, 80.0, 150.0, 260.0]

const TOP_KEY_ORDER: Array[String] = [
	"format_version",
	"id",
	"habit",
	"default_height_m",
	"trunks",
	"spread",
	"skeleton",
	"flare",
	"collar",
	"canopy",
	"bark",
	"detail",
	"morph",
	"roots",
	"stamps",
	"palette",
	"stage_curve",
]

const SECTION_KEY_ORDERS := {
	"spread": [
		"first_limb_height", "crown_spread", "scaffold_count", "scaffold_radius_ratio",
		"crown_break", "leaders", "limbs_per_scaffold", "branchlets_per_limb",
		"split_levels_min", "split_levels_max", "limb_bend", "base_flare",
		"ridge_amount", "ridge_floor", "ridge_twist_deg", "ridge_toe",
		"buttress_groups", "burls", "knots", "merged_every", "fork_height", "merged_mass",
	],
	"skeleton": [
		"height_to_width", "trunk_taper", "trunk_taper_power", "trunk_gnarl", "trunk_sections",
		"bough_count", "bough_start", "bough_end", "bough_length_ratio", "bough_length_top",
		"bough_radius_ratio", "bough_tip_ratio", "bough_tilt_low_deg", "bough_tilt_high_deg",
		"bough_gnarl", "bough_up_pull", "bough_sections", "twigs_per_bough", "twig_extra_chance",
		"twig_start", "twig_end", "split_length_ratio", "twig_radius_ratio", "twig_tip_ratio",
		"twig_angle_deg", "twig_up_pull", "twig_gnarl", "twig_sections", "fusion_height", "stem_tilt_deg",
	],
	"flare": [
		"amount", "height", "lobe_amount", "lobe_height", "lobe_sharpness",
		"flute_amount", "flute_count", "flute_height", "skirt",
	],
	"collar": ["under", "top", "length", "swell"],
	"canopy": [
		"cluster_radius_min", "cluster_radius_max", "squash", "mass_ratio", "mass_noise",
		"card_size_min", "card_size_max", "card_lift_min", "card_lift_max",
		"card_tilt_deg", "card_fringe", "top_clusters", "kit",
		"instance_density", "instance_radius_min", "instance_radius_max",
		"instance_scale_min", "instance_scale_max", "inward_falloff",
	],
	"canopy.kit": ["prototypes", "droop", "openness", "card_size"],
	"bark": ["texture_px", "tile_m"],
	"detail": ["mesh", "cards"],
	"morph": [
		"allometric_flair", "self_prune", "vertical_wave", "weeping",
		"swamp_knees", "extra_tiers", "crown_arch",
	],
	"roots": [
		"main_count", "base_radius_ratio", "body_root_length", "main_length_ratio",
		"branch_reach_ratio", "buttress_height_ratio", "buried_share",
		"split_radius_ratio", "bury_radius_ratio", "arches",
	],
	"stamps": [
		"plate_height_ratio", "plate_width_ratio", "trunk_height_ratio", "trunk_width_ratio",
		"shoulder_ratio", "ridge_ratio", "cover_m", "min_half_width_m", "burrow_factor",
	],
	"palette": ["bark", "leaf"],
	"stage_point": ["stage", "age", "height_scale", "slenderness", "bough_fraction", "gnarl_scale"],
}

const WHOLE_NUMBER_PATHS := {
	"format_version": true,
	"trunks": true,
	"skeleton.trunk_sections": true,
	"skeleton.bough_count": true,
	"skeleton.bough_sections": true,
	"skeleton.twigs_per_bough": true,
	"skeleton.twig_sections": true,
	"flare.flute_count": true,
	"spread.scaffold_count": true,
	"spread.leaders": true,
	"spread.limbs_per_scaffold": true,
	"spread.branchlets_per_limb": true,
	"spread.split_levels_min": true,
	"spread.split_levels_max": true,
	"spread.buttress_groups": true,
	"spread.burls": true,
	"spread.merged_every": true,
	"canopy.top_clusters": true,
	"canopy.kit.prototypes": true,
	"bark.texture_px": true,
	"roots.main_count": true,
	"roots.arches": true,
}


static func ui_sections() -> Array[Dictionary]:
	return [
		{
			"id": "trunk_allometry",
			"title": "Trunk & Allometry",
			"expanded": true,
			"fields": [
				_enum("habit", "Crown Habit", ["spreading", "excurrent"], "spreading", "Spreading divides low into heavy scaffold boughs; excurrent keeps a single leader."),
				_num("default_height_m", "Default Height (m)", 1.0, 320.0, 0.5, 72.0, "Mature reference height in metres."),
				_int("trunks", "Trunk Count", 1, 5, 1, "Number of stems rising from the base."),
				_num("skeleton.height_to_width", "Height / Width Ratio", 9.0, 13.0, 0.05, 10.5, "Height divided by bole width before basal flare."),
				_num("skeleton.trunk_taper", "Trunk Taper", 0.30, 0.95, 0.01, 0.86, "Fraction of base radius lost toward the top."),
				_num("skeleton.trunk_taper_power", "Taper Power", 0.50, 3.00, 0.01, 1.15, "Exponent shaping trunk taper profile."),
				_num("skeleton.trunk_gnarl", "Trunk Gnarl", 0.00, 0.20, 0.005, 0.04, "Lateral crookedness along the bole."),
				_int("skeleton.trunk_sections", "Trunk Sections", 4, 64, 34, "Lengthwise segments along the trunk."),
				_num("skeleton.fusion_height", "Multi-Stem Fusion Height", 0.04, 0.30, 0.01, 0.10, "Height fraction where multiple trunks part."),
				_num("skeleton.stem_tilt_deg", "Multi-Stem Tilt (deg)", 15.0, 50.0, 0.5, 30.0, "Outward lean angle of fused stems."),
				_int("spread.burls", "Trunk Burls", 0, 4, 3, "Rounded ancient growth burls when stage gnarl > 1.2."),
				_num("spread.knots", "Bark Knots", 0.00, 1.00, 0.01, 0.0, "Swelling density and depth along bole and heavy boughs."),
				_int("spread.merged_every", "Merged Base Cadence", 0, 6, 3, "Every Nth seed forms a fused multi-stem base (0 = off)."),
				_num("spread.fork_height", "Merged Fork Height", 0.05, 0.16, 0.005, 0.10, "Height fraction where merged stems separate."),
				_num("spread.merged_mass", "Merged Stem Mass", 1.00, 1.30, 0.01, 1.25, "Cross-section multiplier of a merged trunk."),
				_num("morph.allometric_flair", "Allometric Flair", 0.00, 1.00, 0.01, 0.0, "Widens bole and buttress flare as height scales toward giant/colossus."),
				_num("morph.self_prune", "Self-Prune", 0.00, 1.00, 0.01, 0.0, "Lifts lowest limbs upward on tall trees."),
				_num("morph.vertical_wave", "Vertical S-Wave", 0.00, 1.00, 0.01, 0.0, "3D out-of-plane S-curves and crooked elbows."),
				_num("morph.extra_tiers", "Extra Upper Tiers", 0.00, 1.00, 0.01, 0.0, "Adds upper bough tiers as tree height grows."),
				_num("morph.crown_arch", "Crown Arch", 0.00, 1.00, 0.01, 0.0, "Mid-span gravity sag with phototropic tip lift."),
				_num("morph.weeping", "Weeping Curtain", 0.00, 1.00, 0.01, 0.0, "Pendulous hanging branchlets and draped foliage clusters."),
			],
		},
		{
			"id": "root_flare_arches",
			"title": "Root Flare & Arches",
			"expanded": false,
			"fields": [
				_num("flare.amount", "Basal Flare Amount", 0.00, 1.50, 0.01, 0.50, "Radial expansion at ground level."),
				_num("flare.height", "Basal Flare Height", 0.01, 0.30, 0.005, 0.07, "Height fraction of basal flare."),
				_num("flare.lobe_amount", "Root Lobe Amount", 0.00, 1.50, 0.01, 0.60, "Buttress lobe protrusion toward each root socket."),
				_num("flare.lobe_height", "Root Lobe Height", 0.02, 0.40, 0.005, 0.125, "Vertical reach of root lobes up the trunk."),
				_num("flare.lobe_sharpness", "Root Lobe Sharpness", 1.0, 16.0, 0.1, 8.0, "Angular sharpness of each buttress lobe."),
				_num("flare.flute_amount", "Flute Depth", 0.00, 0.20, 0.002, 0.05, "Vertical bark fluting amplitude."),
				_int("flare.flute_count", "Flute Count", 0, 32, 13, "Number of flutes around trunk circumference."),
				_num("flare.flute_height", "Flute Height", 0.05, 1.00, 0.01, 0.35, "Height fraction reached by trunk flutes."),
				_num("flare.skirt", "Underground Skirt", 0.20, 3.00, 0.05, 0.75, "Depth trunk extends below ground in trunk radii."),
				_num("spread.base_flare", "Spreading Base Flare", 0.00, 0.30, 0.01, 0.10, "Additional basal flare for spreading habit."),
				_int("spread.buttress_groups", "Buttress Ridge Groups", 3, 5, 4, "Groups gathering root sockets into helical trunk ridges."),
				_num("spread.ridge_amount", "Buttress Ridge Amount", 0.00, 1.20, 0.01, 0.45, "Radial projection of buttress ridges."),
				_num("spread.ridge_floor", "Ridge Top Retention", 0.20, 1.00, 0.01, 0.60, "Share of ridge amplitude retained at the first limb."),
				_num("spread.ridge_twist_deg", "Ridge Twist (deg)", 10.0, 40.0, 0.5, 24.0, "Helical turn of ridges from ground to first limb."),
				_num("spread.ridge_toe", "Ridge Toe Reach", 0.00, 2.00, 0.02, 0.90, "Outward foot extension of buttress ridges."),
				_num("morph.swamp_knees", "Swamp Knees & Stilts", 0.00, 1.00, 0.01, 0.0, "Stilt buttresses and marsh-knee arches along outer roots."),
				_int("roots.main_count", "Main Root Sockets", 3, 16, 8, "Number of primary root sockets around the bole."),
				_num("roots.base_radius_ratio", "Socket Radius Ratio", 0.50, 1.00, 0.01, 0.55, "Root socket base radius relative to trunk radius."),
				_num("roots.body_root_length", "Small-Tree Root Length", 1.00, 8.00, 0.1, 3.50, "Short body-attached root length in trunk widths (< 15 m trees)."),
				_num("roots.main_length_min", "Main Root Min Length", 0.50, 1.20, 0.01, 0.85, "Minimum main root reach as fraction of tree height."),
				_num("roots.main_length_max", "Main Root Max Length", 0.50, 1.20, 0.01, 1.10, "Maximum main root reach as fraction of tree height."),
				_opt_num("roots.branch_reach_ratio", "Crown-Linked Root Reach", 0.80, 2.20, 0.02, 1.40, "Optional main-root target reach relative to crown branch reach."),
				_num("roots.buttress_height_ratio", "Buttress Sweep Height", 0.00, 2.50, 0.02, 0.0, "How high curved root collars sweep up the trunk wall."),
				_num("roots.split_radius_ratio", "Root Split Radius", 0.04, 0.40, 0.005, 0.12, "Radius ratio at which main roots bifurcate."),
				_num("roots.bury_radius_ratio", "Root Bury Radius", 0.01, 0.10, 0.002, 0.03, "Terminal radius ratio where roots dive underground."),
				_num("roots.buried_share", "Buried Root Share", 0.15, 0.70, 0.01, 0.50, "Target fraction of root runs submerged below soil."),
				_int("roots.arches", "Max Terrain Root Arches", 0, 6, 2, "Maximum freestanding root arches across ground dips."),
			],
		},
		{
			"id": "branches",
			"title": "Primary & Secondary Branches",
			"expanded": true,
			"fields": [
				_num("spread.first_limb_height", "First Scaffold Height", 0.05, 0.16, 0.005, 0.12, "Height fraction of the lowest spreading scaffold limb."),
				_num("spread.crown_spread", "Crown Width / Height", 0.85, 1.10, 0.01, 1.00, "Crown diameter relative to tree height."),
				_int("spread.scaffold_count", "Scaffold Limb Count", 3, 8, 6, "Primary scaffold boughs dividing from the lower trunk."),
				_num("spread.scaffold_radius_ratio", "Scaffold Radius Ratio", 0.40, 0.60, 0.01, 0.46, "Scaffold base radius relative to bole radius."),
				_num("spread.crown_break", "Crown Break Height", 0.30, 0.60, 0.01, 0.30, "Height fraction where trunk divides into co-dominant leaders."),
				_int("spread.leaders", "Co-Dominant Leaders", 2, 4, 3, "Number of main upper stems above crown break."),
				_int("spread.limbs_per_scaffold", "Secondary Limbs / Scaffold", 2, 8, 5, "Order-2 limbs carried by each scaffold bough."),
				_int("spread.branchlets_per_limb", "Branchlets / Limb", 2, 8, 4, "Fine branchlets per order-2 limb."),
				_int("spread.split_levels_min", "Min Welded Split Levels", 1, 3, 1, "Minimum orders of welded child limbs under a scaffold."),
				_int("spread.split_levels_max", "Max Welded Split Levels", 1, 3, 2, "Maximum orders of welded child limbs (seeded per limb)."),
				_num("spread.limb_bend", "Scaffold Limb Bend", 0.00, 1.00, 0.01, 0.50, "Curvature and sweep across scaffold limbs."),
				_int("skeleton.bough_count", "Bough Count", 1, 24, 10, "Primary boughs along leader stems."),
				_num("skeleton.bough_start", "Bough Start Height", 0.10, 0.80, 0.01, 0.30, "Lowest bough attachment fraction."),
				_num("skeleton.bough_end", "Bough End Height", 0.20, 0.98, 0.01, 0.93, "Highest bough attachment fraction."),
				_num("skeleton.bough_length_ratio", "Bough Length Ratio", 0.05, 0.35, 0.01, 0.33, "Lower bough length relative to tree height."),
				_num("skeleton.bough_length_top", "Top Bough Length Share", 0.20, 1.00, 0.01, 0.48, "Upper bough length relative to lower boughs."),
				_num("skeleton.bough_radius_ratio", "Bough Base Radius Ratio", 0.20, 0.70, 0.01, 0.55, "Bough base radius relative to parent trunk."),
				_num("skeleton.bough_tip_ratio", "Bough Tip Ratio", 0.05, 0.60, 0.01, 0.22, "Bough tip radius relative to bough base."),
				_num("skeleton.bough_tilt_low_deg", "Lower Bough Tilt (deg)", 30.0, 100.0, 0.5, 82.0, "Insertion angle from vertical for lower boughs."),
				_num("skeleton.bough_tilt_high_deg", "Upper Bough Tilt (deg)", 20.0, 90.0, 0.5, 34.0, "Insertion angle from vertical for upper boughs."),
				_num("skeleton.bough_gnarl", "Bough Gnarl", 0.00, 0.40, 0.01, 0.12, "Tortuosity and twist along primary boughs."),
				_num("skeleton.bough_up_pull", "Bough Phototropism", -0.20, 0.30, 0.01, 0.05, "Upward or downward pull along bough growth."),
				_int("skeleton.bough_sections", "Bough Sections", 3, 24, 9, "Lengthwise segments per bough."),
				_int("skeleton.twigs_per_bough", "Twigs / Bough", 0, 8, 4, "Secondary twigs branching off each bough."),
				_num("skeleton.twig_extra_chance", "Extra Twig Chance", 0.00, 1.00, 0.01, 0.50, "Seeded probability of extra secondary twigs."),
				_num("skeleton.twig_start", "Twig Start Fraction", 0.20, 0.90, 0.01, 0.35, "Start position of twigs along parent bough."),
				_num("skeleton.twig_end", "Twig End Fraction", 0.30, 0.98, 0.01, 0.95, "End position of twigs along parent bough."),
				_num("skeleton.split_length_ratio", "Twig Length Ratio", 0.05, 0.50, 0.01, 0.40, "Twig length relative to parent bough."),
				_num("skeleton.twig_radius_ratio", "Twig Base Radius Ratio", 0.20, 0.70, 0.01, 0.55, "Twig base radius relative to parent bough."),
				_num("skeleton.twig_tip_ratio", "Twig Tip Ratio", 0.05, 0.60, 0.01, 0.30, "Twig tip radius relative to twig base."),
				_num("skeleton.twig_angle_deg", "Twig Branch Angle (deg)", 30.0, 85.0, 0.5, 48.7, "Insertion angle of twigs from parent bough."),
				_num("skeleton.twig_up_pull", "Twig Phototropism", -0.20, 0.50, 0.01, 0.25, "Upward or drooping pull on secondary twigs."),
				_num("skeleton.twig_gnarl", "Twig Gnarl", 0.00, 0.40, 0.01, 0.16, "Crookedness of secondary twigs."),
				_int("skeleton.twig_sections", "Twig Sections", 3, 16, 5, "Lengthwise segments per twig."),
				_num("collar.under", "Junction Collar Underside", 1.30, 2.50, 0.01, 1.60, "Underside collar flare factor on child radius."),
				_num("collar.top", "Junction Collar Top", 1.00, 1.29, 0.01, 1.25, "Topside collar flare factor on child radius."),
				_num("collar.length", "Junction Collar Length", 0.60, 4.00, 0.05, 1.30, "Collar blend length in child radii."),
				_num("collar.swell", "Parent Junction Swell", 0.00, 0.80, 0.01, 0.32, "Local swelling on parent limb around branch collar."),
			],
		},
		{
			"id": "canopy_leaves",
			"title": "Canopy & Leaves",
			"expanded": false,
			"fields": [
				_int("canopy.kit.prototypes", "Cluster Kit Prototypes", 3, 8, 5, "Distinct leaf-cluster prototype meshes in species kit."),
				_num("canopy.kit.droop", "Foliage Droop", 0.00, 1.00, 0.01, 0.30, "Downward drape of cards inside each leaf cluster."),
				_num("canopy.kit.openness", "Cluster Openness", 0.00, 1.00, 0.01, 0.50, "Airiness and sky gaps within leaf clusters."),
				_num("canopy.kit.card_size", "Kit Card Size", 0.50, 1.50, 0.01, 1.00, "Card scale multiplier inside instanced cluster prototypes."),
				_num("canopy.instance_density", "Canopy Instance Density", 0.10, 4.00, 0.02, 1.00, "Multiplier on class leaf-cluster instance budget."),
				_num("canopy.instance_radius_min", "Min Instance Radius Ratio", 0.012, 0.040, 0.001, 0.030, "Smallest instanced cluster radius as fraction of height."),
				_num("canopy.instance_radius_max", "Max Instance Radius Ratio", 0.012, 0.040, 0.001, 0.040, "Largest instanced cluster radius as fraction of height."),
				_num("canopy.instance_scale_min", "Min Instance Scale", 0.75, 1.30, 0.01, 0.75, "Minimum per-instance scale variation."),
				_num("canopy.instance_scale_max", "Max Instance Scale", 0.75, 1.30, 0.01, 1.30, "Maximum per-instance scale variation."),
				_num("canopy.inward_falloff", "Interior Falloff", 0.00, 1.00, 0.01, 0.65, "How strongly foliage thins toward the crown interior."),
				_num("canopy.cluster_radius_min", "Small-Tree Cluster Min", 0.02, 0.40, 0.005, 0.10, "Baked card cluster minimum radius ratio (< 15 m trees)."),
				_num("canopy.cluster_radius_max", "Small-Tree Cluster Max", 0.02, 0.40, 0.005, 0.14, "Baked card cluster maximum radius ratio (< 15 m trees)."),
				_num("canopy.squash", "Crown Vertical Squash", 0.40, 1.00, 0.01, 0.66, "Vertical flattening of foliage lobes."),
				_num("canopy.mass_ratio", "Shadow Proxy Mass Ratio", 0.40, 1.00, 0.01, 0.95, "Scale of canopy shadow proxy and LOD2 mass hulls."),
				_num("canopy.mass_noise", "Shadow Hull Noise", 0.00, 0.40, 0.01, 0.14, "Organic irregularity on canopy mass hulls."),
				_num("canopy.card_size_min", "Baked Card Min Size", 0.10, 1.50, 0.01, 0.34, "Minimum leaf card size on small trees and bushes."),
				_num("canopy.card_size_max", "Baked Card Max Size", 0.10, 1.50, 0.01, 0.50, "Maximum leaf card size on small trees and bushes."),
				_num("canopy.card_lift_min", "Baked Card Lift Min", 0.50, 2.00, 0.01, 1.00, "Minimum upward offset of baked foliage cards."),
				_num("canopy.card_lift_max", "Baked Card Lift Max", 0.50, 2.00, 0.01, 1.06, "Maximum upward offset of baked foliage cards."),
				_num("canopy.card_tilt_deg", "Baked Card Tilt (deg)", 0.0, 80.0, 0.5, 40.0, "Angular spread of baked leaf cards."),
				_num("canopy.card_fringe", "Crown Fringe Scatter", 0.00, 1.00, 0.01, 0.10, "Outward fringe jitter around cluster rims."),
				_int("canopy.top_clusters", "Leader Top Clusters", 0, 6, 3, "Extra foliage clusters crowning upper leader tips."),
			],
		},
		{
			"id": "ground_displacement",
			"title": "Ground Displacement",
			"expanded": false,
			"fields": [
				_num("stamps.plate_height_ratio", "Root Plate Height Ratio", 0.030, 0.080, 0.001, 0.050, "Broad root-plate mound height as fraction of tree height."),
				_num("stamps.plate_width_ratio", "Root Plate Width Ratio", 0.30, 1.00, 0.01, 0.60, "Root-plate half-width relative to total root spread."),
				_num("stamps.trunk_height_ratio", "Trunk Mound Height Ratio", 0.00, 1.00, 0.01, 0.50, "Central bole mound amplitude in trunk radii."),
				_num("stamps.trunk_width_ratio", "Trunk Mound Width Ratio", 2.00, 8.00, 0.05, 4.50, "Central bole mound half-width in trunk radii."),
				_num("stamps.ridge_ratio", "Exposed Root Ridge Ratio", 0.00, 2.50, 0.05, 1.50, "Soil ridge height raised beneath exposed surface roots."),
				_num("stamps.shoulder_ratio", "Root Shoulder Ratio", 0.00, 1.00, 0.01, 0.50, "Soil shoulder height banked beside thick exposed roots."),
				_num("stamps.cover_m", "Buried Root Cover (m)", 0.00, 1.00, 0.01, 0.15, "Soil depth raised over submerged root segments."),
				_num("stamps.min_half_width_m", "Min Stamp Half-Width (m)", 4.00, 16.00, 0.25, 4.00, "Minimum raised-cosine half-width on the 2 m terrain lattice."),
				_num("stamps.burrow_factor", "Crossing Burrow Factor", 1.00, 2.00, 0.01, 1.45, "Cover amplification where roots burrow at crossings."),
			],
		},
		{
			"id": "palette_bark_detail",
			"title": "Bark & Leaf Palette",
			"expanded": false,
			"fields": [
				_combo("palette.bark", "Bark Palette", [
					"bark_default", "bark_world_tree", "bark_redwood",
					"bark_conifer", "bark_swamp", "bark_weeping",
				], "bark_default", "Bark shader material palette identifier."),
				_combo("palette.leaf", "Leaf Palette", [
					"leaf_default", "leaf_world_tree", "leaf_conifer",
					"leaf_redwood", "leaf_weeping", "leaf_swamp",
				], "leaf_default", "Leaf card texture and shading palette identifier."),
				_int("bark.texture_px", "Bark Texture Size (px)", 256, 8192, 2048, "Bark map resolution (texture_px / tile_m must be >= 256).", 64),
				_num("bark.tile_m", "Bark Tile Length (m)", 0.25, 32.0, 0.05, 2.00, "Metres covered by one UV repeat along trunk and limbs."),
				_num("detail.mesh", "Bark Mesh Detail Scale", 0.25, 4.00, 0.05, 1.00, "Multiplier on budget class radial/ring tessellation."),
				_num("detail.cards", "Foliage Card Detail Scale", 0.00, 4.00, 0.05, 1.00, "Multiplier on budget class leaf card count."),
			],
		},
		{
			"id": "stage_curve",
			"title": "Growth Stage Curve",
			"expanded": false,
			"fields": _stage_curve_fields(),
		},
	]


static func _stage_curve_fields() -> Array[Dictionary]:
	var defaults := [
		{"stage": "sapling", "age": 0.12, "height_scale": 0.20, "slenderness": 1.50, "bough_fraction": 0.50, "gnarl_scale": 0.70},
		{"stage": "young", "age": 0.35, "height_scale": 0.55, "slenderness": 1.20, "bough_fraction": 0.75, "gnarl_scale": 0.85},
		{"stage": "mature", "age": 0.70, "height_scale": 1.00, "slenderness": 1.00, "bough_fraction": 1.00, "gnarl_scale": 1.00},
		{"stage": "ancient", "age": 1.00, "height_scale": 1.10, "slenderness": 0.90, "bough_fraction": 1.15, "gnarl_scale": 1.40},
	]
	var out: Array[Dictionary] = []
	for i in defaults.size():
		var d: Dictionary = defaults[i]
		var title := str(d["stage"]).capitalize()
		out.append(_num("stage_curve.%d.age" % i, "%s Age" % title, 0.01, 1.00, 0.01, float(d["age"]), "Normalized age point (must rise across stages)."))
		out.append(_num("stage_curve.%d.height_scale" % i, "%s Height Scale" % title, 0.02, 1.50, 0.01, float(d["height_scale"]), "Height multiplier on default_height_m (must rise across stages)."))
		out.append(_num("stage_curve.%d.slenderness" % i, "%s Slenderness" % title, 0.50, 3.00, 0.01, float(d["slenderness"]), "Trunk slenderness multiplier at this stage."))
		out.append(_num("stage_curve.%d.bough_fraction" % i, "%s Bough Share" % title, 0.10, 2.00, 0.01, float(d["bough_fraction"]), "Active bough fraction at this stage."))
		out.append(_num("stage_curve.%d.gnarl_scale" % i, "%s Gnarl Scale" % title, 0.00, 3.00, 0.01, float(d["gnarl_scale"]), "Gnarl multiplier (> 1.2 activates trunk burls)."))
	return out


static func _num(path: String, label: String, min_v: float, max_v: float, slider_step: float, def_v: float, tip: String) -> Dictionary:
	return {
		"kind": "float",
		"path": path,
		"label": label,
		"min": min_v,
		"max": max_v,
		"step": slider_step,
		"default": def_v,
		"tooltip": tip,
	}


static func _opt_num(path: String, label: String, min_v: float, max_v: float, slider_step: float, def_v: float, tip: String) -> Dictionary:
	var item := _num(path, label, min_v, max_v, slider_step, def_v, tip)
	item["kind"] = "opt_float"
	return item


static func _int(path: String, label: String, min_v: int, max_v: int, def_v: int, tip: String, step_v := 1) -> Dictionary:
	return {
		"kind": "int",
		"path": path,
		"label": label,
		"min": min_v,
		"max": max_v,
		"step": step_v,
		"default": def_v,
		"tooltip": tip,
	}


static func _enum(path: String, label: String, options: Array[String], def_v: String, tip: String) -> Dictionary:
	return {
		"kind": "enum",
		"path": path,
		"label": label,
		"options": options,
		"default": def_v,
		"tooltip": tip,
	}


static func _combo(path: String, label: String, presets: Array[String], def_v: String, tip: String) -> Dictionary:
	return {
		"kind": "combo",
		"path": path,
		"label": label,
		"options": presets,
		"default": def_v,
		"tooltip": tip,
	}


static func field_map() -> Dictionary:
	var out: Dictionary = {}
	for sec: Dictionary in ui_sections():
		for f: Dictionary in sec["fields"]:
			out[f["path"]] = f
	return out


static func default_document(species_id := "custom-tree") -> Dictionary:
	return {
		"format_version": 1,
		"id": species_id,
		"habit": "spreading",
		"default_height_m": 72.0,
		"trunks": 1,
		"spread": {
			"first_limb_height": 0.12,
			"crown_spread": 1.0,
			"scaffold_count": 6,
			"scaffold_radius_ratio": 0.46,
			"crown_break": 0.3,
			"leaders": 3,
			"limbs_per_scaffold": 5,
			"branchlets_per_limb": 4,
			"split_levels_min": 1,
			"split_levels_max": 2,
			"limb_bend": 0.5,
			"base_flare": 0.1,
			"ridge_amount": 0.45,
			"ridge_floor": 0.6,
			"ridge_twist_deg": 24.0,
			"ridge_toe": 0.9,
			"buttress_groups": 4,
			"burls": 3,
			"knots": 0.0,
			"merged_every": 3,
			"fork_height": 0.1,
			"merged_mass": 1.25,
		},
		"skeleton": {
			"height_to_width": 10.5,
			"trunk_taper": 0.86,
			"trunk_taper_power": 1.15,
			"trunk_gnarl": 0.04,
			"trunk_sections": 34,
			"bough_count": 10,
			"bough_start": 0.3,
			"bough_end": 0.93,
			"bough_length_ratio": 0.33,
			"bough_length_top": 0.48,
			"bough_radius_ratio": 0.55,
			"bough_tip_ratio": 0.22,
			"bough_tilt_low_deg": 82.0,
			"bough_tilt_high_deg": 34.0,
			"bough_gnarl": 0.12,
			"bough_up_pull": 0.05,
			"bough_sections": 9,
			"twigs_per_bough": 4,
			"twig_extra_chance": 0.5,
			"twig_start": 0.35,
			"twig_end": 0.95,
			"split_length_ratio": 0.4,
			"twig_radius_ratio": 0.55,
			"twig_tip_ratio": 0.3,
			"twig_angle_deg": 48.7,
			"twig_up_pull": 0.25,
			"twig_gnarl": 0.16,
			"twig_sections": 5,
			"fusion_height": 0.1,
			"stem_tilt_deg": 30.0,
		},
		"flare": {
			"amount": 0.5,
			"height": 0.07,
			"lobe_amount": 0.6,
			"lobe_height": 0.125,
			"lobe_sharpness": 8.0,
			"flute_amount": 0.05,
			"flute_count": 13,
			"flute_height": 0.35,
			"skirt": 0.75,
		},
		"collar": {
			"under": 1.6,
			"top": 1.25,
			"length": 1.3,
			"swell": 0.32,
		},
		"canopy": {
			"cluster_radius_min": 0.1,
			"cluster_radius_max": 0.14,
			"squash": 0.66,
			"mass_ratio": 0.95,
			"mass_noise": 0.14,
			"card_size_min": 0.34,
			"card_size_max": 0.5,
			"card_lift_min": 1.0,
			"card_lift_max": 1.06,
			"card_tilt_deg": 40.0,
			"card_fringe": 0.1,
			"top_clusters": 3,
			"kit": {
				"prototypes": 5,
				"droop": 0.3,
				"openness": 0.5,
				"card_size": 1.0,
			},
			"instance_density": 1.0,
			"instance_radius_min": 0.03,
			"instance_radius_max": 0.04,
			"instance_scale_min": 0.75,
			"instance_scale_max": 1.3,
			"inward_falloff": 0.65,
		},
		"bark": {
			"texture_px": 2048,
			"tile_m": 2.0,
		},
		"detail": {
			"mesh": 1.0,
			"cards": 1.0,
		},
		"morph": {
			"allometric_flair": 0.0,
			"self_prune": 0.0,
			"vertical_wave": 0.0,
			"weeping": 0.0,
			"swamp_knees": 0.0,
			"extra_tiers": 0.0,
			"crown_arch": 0.0,
		},
		"roots": {
			"main_count": 8,
			"base_radius_ratio": 0.55,
			"body_root_length": 3.5,
		},
		"stamps": {},
		"palette": {
			"bark": "bark_default",
			"leaf": "leaf_default",
		},
		"stage_curve": [
			{"stage": "sapling", "age": 0.12, "height_scale": 0.2, "slenderness": 1.5, "bough_fraction": 0.5, "gnarl_scale": 0.7},
			{"stage": "young", "age": 0.35, "height_scale": 0.55, "slenderness": 1.2, "bough_fraction": 0.75, "gnarl_scale": 0.85},
			{"stage": "mature", "age": 0.7, "height_scale": 1.0, "slenderness": 1.0, "bough_fraction": 1.0, "gnarl_scale": 1.0},
			{"stage": "ancient", "age": 1.0, "height_scale": 1.1, "slenderness": 0.9, "bough_fraction": 1.15, "gnarl_scale": 1.4},
		],
	}


static func is_valid_id(species_id: String) -> bool:
	if species_id.is_empty() or species_id.length() > 96:
		return false
	for i in species_id.length():
		var code := species_id.unicode_at(i)
		var alnum := (code >= 48 and code <= 57) or (code >= 65 and code <= 90) or (code >= 97 and code <= 122)
		var sym := code == 95 or code == 45 or code == 43
		if not alnum and not sym:
			return false
	return true


static func sanitize_id(raw: String) -> String:
	var out := ""
	for i in raw.strip_edges().length():
		if out.length() >= 96:
			break
		var code := raw.strip_edges().unicode_at(i)
		var alnum := (code >= 48 and code <= 57) or (code >= 65 and code <= 90) or (code >= 97 and code <= 122)
		var sym := code == 95 or code == 45 or code == 43
		if alnum or sym:
			out += char(code)
		elif code == 32:
			out += "-"
	return out if not out.is_empty() else "custom-tree"


static func parse_species_file(path: String) -> Dictionary:
	if not FileAccess.file_exists(path):
		return {"ok": false, "error": "Species file not found: %s" % path}
	var text := FileAccess.get_file_as_string(path)
	var res := parse_species_text(text)
	if res["ok"] and str((res["doc"] as Dictionary).get("id", "")).is_empty():
		(res["doc"] as Dictionary)["id"] = sanitize_id(path.get_file().get_basename())
	return res


static func parse_species_text(text: String) -> Dictionary:
	var parser := JSON.new()
	var err := parser.parse(text)
	if err != OK:
		return {"ok": false, "error": "JSON parse error at line %d: %s" % [parser.get_error_line(), parser.get_error_message()]}
	if not (parser.data is Dictionary):
		return {"ok": false, "error": "Species JSON root must be an object"}
	var doc := (parser.data as Dictionary).duplicate(true)
	if not doc.has("format_version"):
		doc["format_version"] = FORMAT_VERSION
	return {"ok": true, "doc": doc}


static func has_optional_value(doc: Dictionary, path: String) -> bool:
	if path == "roots.branch_reach_ratio":
		return doc.has("roots") and (doc["roots"] as Dictionary).has("branch_reach_ratio")
	return _raw_lookup(doc, path) != null


static func get_value(doc: Dictionary, path: String, fmap: Dictionary = {}) -> Variant:
	if path == "roots.main_length_min" or path == "roots.main_length_max":
		var roots_sec: Variant = doc.get("roots")
		if roots_sec is Dictionary and (roots_sec as Dictionary).has("main_length_ratio"):
			var arr: Variant = (roots_sec as Dictionary)["main_length_ratio"]
			if arr is Array and (arr as Array).size() == 2:
				return float((arr as Array)[0 if path.ends_with("_min") else 1])
		return 0.85 if path.ends_with("_min") else 1.10
	var raw: Variant = _raw_lookup(doc, path)
	if raw != null:
		if WHOLE_NUMBER_PATHS.has(path):
			return int(round(float(raw)))
		if raw is float or raw is int:
			return float(raw)
		return raw
	var lookup := fmap if not fmap.is_empty() else field_map()
	if lookup.has(path):
		return (lookup[path] as Dictionary)["default"]
	return null


static func set_value(doc: Dictionary, path: String, value: Variant) -> void:
	if path == "roots.main_length_min" or path == "roots.main_length_max":
		if not doc.has("roots") or not (doc["roots"] is Dictionary):
			doc["roots"] = default_document()["roots"].duplicate(true)
		var roots_dict := doc["roots"] as Dictionary
		var cur_min := float(get_value(doc, "roots.main_length_min"))
		var cur_max := float(get_value(doc, "roots.main_length_max"))
		if path.ends_with("_min"):
			cur_min = float(value)
		else:
			cur_max = float(value)
		roots_dict["main_length_ratio"] = [cur_min, cur_max]
		return
	if path.begins_with("stage_curve."):
		var parts := path.split(".")
		var idx := int(parts[1])
		var key := parts[2]
		if not doc.has("stage_curve") or not (doc["stage_curve"] is Array) or (doc["stage_curve"] as Array).size() != 4:
			doc["stage_curve"] = default_document()["stage_curve"].duplicate(true)
		var point := (doc["stage_curve"] as Array)[idx] as Dictionary
		point[key] = float(value)
		return
	var clean_val: Variant = value
	if WHOLE_NUMBER_PATHS.has(path):
		clean_val = int(round(float(value)))
	elif value is float or value is int:
		clean_val = float(value)
	var parts := path.split(".")
	if parts.size() == 1:
		doc[parts[0]] = clean_val
		return
	var defs := default_document()
	var cursor := doc
	var def_cursor: Variant = defs
	for i in range(parts.size() - 1):
		var seg := parts[i]
		var next_def: Variant = (def_cursor as Dictionary).get(seg, {}) if def_cursor is Dictionary else {}
		if not cursor.has(seg) or not (cursor[seg] is Dictionary):
			cursor[seg] = (next_def as Dictionary).duplicate(true) if next_def is Dictionary else {}
		cursor = cursor[seg] as Dictionary
		def_cursor = next_def
	cursor[parts[parts.size() - 1]] = clean_val


static func clear_optional_value(doc: Dictionary, path: String) -> void:
	if path == "roots.branch_reach_ratio":
		if doc.has("roots") and doc["roots"] is Dictionary:
			(doc["roots"] as Dictionary).erase("branch_reach_ratio")


static func reset_field(doc: Dictionary, path: String, fmap: Dictionary = {}) -> void:
	var lookup := fmap if not fmap.is_empty() else field_map()
	if not lookup.has(path):
		return
	var spec: Dictionary = lookup[path]
	if spec["kind"] == "opt_float":
		clear_optional_value(doc, path)
	else:
		set_value(doc, path, spec["default"])


static func enforce_constraints(doc: Dictionary, changed_path := "", fmap: Dictionary = {}) -> PackedStringArray:
	var lookup := fmap if not fmap.is_empty() else field_map()
	var adjusted := PackedStringArray()
	_enforce_pair(doc, "spread.split_levels_min", "spread.split_levels_max", 0.0, true, changed_path, lookup, adjusted)
	_enforce_pair(doc, "skeleton.bough_start", "skeleton.bough_end", 0.05, false, changed_path, lookup, adjusted)
	_enforce_pair(doc, "skeleton.twig_start", "skeleton.twig_end", 0.0, false, changed_path, lookup, adjusted)
	_enforce_pair(doc, "canopy.cluster_radius_min", "canopy.cluster_radius_max", 0.0, false, changed_path, lookup, adjusted)
	_enforce_pair(doc, "canopy.card_size_min", "canopy.card_size_max", 0.0, false, changed_path, lookup, adjusted)
	_enforce_pair(doc, "canopy.card_lift_min", "canopy.card_lift_max", 0.0, false, changed_path, lookup, adjusted)
	_enforce_pair(doc, "canopy.instance_radius_min", "canopy.instance_radius_max", 0.0, false, changed_path, lookup, adjusted)
	_enforce_pair(doc, "canopy.instance_scale_min", "canopy.instance_scale_max", 0.0, false, changed_path, lookup, adjusted)
	if doc.has("roots") and doc["roots"] is Dictionary and (doc["roots"] as Dictionary).has("main_length_ratio"):
		_enforce_pair(doc, "roots.main_length_min", "roots.main_length_max", 0.0, false, changed_path, lookup, adjusted)

	var split_r := float(get_value(doc, "roots.split_radius_ratio", lookup))
	var bury_r := float(get_value(doc, "roots.bury_radius_ratio", lookup))
	if split_r < bury_r * 1.5 - 1e-6:
		if changed_path == "roots.split_radius_ratio":
			var new_bury := clampf(floor(split_r / 1.5 * 10000.0) / 10000.0, 0.01, 0.10)
			set_value(doc, "roots.bury_radius_ratio", new_bury)
			adjusted.append("roots.bury_radius_ratio")
		else:
			var new_split := clampf(ceil(bury_r * 1.5 * 10000.0) / 10000.0, 0.04, 0.40)
			set_value(doc, "roots.split_radius_ratio", new_split)
			adjusted.append("roots.split_radius_ratio")

	var bough_r := float(get_value(doc, "skeleton.bough_radius_ratio", lookup))
	var twig_r := float(get_value(doc, "skeleton.twig_radius_ratio", lookup))
	var widest := maxf(bough_r, twig_r)
	var under := float(get_value(doc, "collar.under", lookup))
	if under * widest > 0.92:
		if changed_path == "collar.under":
			var cap_r := clampf(floor((0.92 / under) * 10000.0) / 10000.0, 0.20, 0.70)
			if bough_r > cap_r:
				set_value(doc, "skeleton.bough_radius_ratio", cap_r)
				adjusted.append("skeleton.bough_radius_ratio")
			if twig_r > cap_r:
				set_value(doc, "skeleton.twig_radius_ratio", cap_r)
				adjusted.append("skeleton.twig_radius_ratio")
		else:
			var cap_u := clampf(floor((0.92 / widest) * 10000.0) / 10000.0, 1.30, 2.50)
			set_value(doc, "collar.under", cap_u)
			adjusted.append("collar.under")

	var tex_px := int(get_value(doc, "bark.texture_px", lookup))
	var tile_m := float(get_value(doc, "bark.tile_m", lookup))
	if float(tex_px) / tile_m < 256.0:
		if changed_path == "bark.texture_px":
			var cap_tile := clampf(floor((float(tex_px) / 256.0) * 1000.0) / 1000.0, 0.25, 32.0)
			set_value(doc, "bark.tile_m", cap_tile)
			adjusted.append("bark.tile_m")
		else:
			var min_px := clampi(int(ceil(tile_m * 256.0)), 256, 8192)
			set_value(doc, "bark.texture_px", min_px)
			adjusted.append("bark.texture_px")

	for key in ["age", "height_scale"]:
		var max_limit := 1.00 if key == "age" else 1.50
		var min_limit := 0.01 if key == "age" else 0.02
		if changed_path.begins_with("stage_curve.") and changed_path.ends_with("." + key):
			var edited_idx := int(changed_path.split(".")[1])
			for i in range(edited_idx + 1, 4):
				var prev_v := float(get_value(doc, "stage_curve.%d.%s" % [i - 1, key], lookup))
				var cur_v := float(get_value(doc, "stage_curve.%d.%s" % [i, key], lookup))
				if cur_v <= prev_v + 0.004:
					var raised := minf(max_limit - float(3 - i) * 0.01, snappedf(prev_v + 0.01, 0.001))
					set_value(doc, "stage_curve.%d.%s" % [i, key], raised)
					adjusted.append("stage_curve.%d.%s" % [i, key])
			for i in range(edited_idx - 1, -1, -1):
				var next_v := float(get_value(doc, "stage_curve.%d.%s" % [i + 1, key], lookup))
				var cur_v := float(get_value(doc, "stage_curve.%d.%s" % [i, key], lookup))
				if cur_v >= next_v - 0.004:
					var lowered := maxf(min_limit + float(i) * 0.01, snappedf(next_v - 0.01, 0.001))
					set_value(doc, "stage_curve.%d.%s" % [i, key], lowered)
					adjusted.append("stage_curve.%d.%s" % [i, key])

	return adjusted


static func _enforce_pair(
	doc: Dictionary,
	min_path: String,
	max_path: String,
	gap: float,
	is_int: bool,
	changed_path: String,
	lookup: Dictionary,
	adjusted: PackedStringArray
) -> void:
	var lo := float(get_value(doc, min_path, lookup))
	var hi := float(get_value(doc, max_path, lookup))
	if hi >= lo + gap - 1e-6:
		return
	var min_spec: Dictionary = lookup[min_path]
	var max_spec: Dictionary = lookup[max_path]
	if changed_path == max_path:
		var next_lo := clampf(hi - gap, float(min_spec["min"]), float(min_spec["max"]))
		set_value(doc, min_path, int(round(next_lo)) if is_int else snappedf(next_lo, 0.0001))
		adjusted.append(min_path)
	else:
		var next_hi := clampf(lo + gap, float(max_spec["min"]), float(max_spec["max"]))
		set_value(doc, max_path, int(round(next_hi)) if is_int else snappedf(next_hi, 0.0001))
		adjusted.append(max_path)


static func _raw_lookup(doc: Dictionary, path: String) -> Variant:
	if path.begins_with("stage_curve."):
		var parts := path.split(".")
		var idx := int(parts[1])
		var key := parts[2]
		var arr: Variant = doc.get("stage_curve")
		if arr is Array and idx >= 0 and idx < (arr as Array).size():
			var item: Variant = (arr as Array)[idx]
			if item is Dictionary and (item as Dictionary).has(key):
				return (item as Dictionary)[key]
		return null
	var cursor: Variant = doc
	for seg in path.split("."):
		if not (cursor is Dictionary) or not (cursor as Dictionary).has(seg):
			return null
		cursor = (cursor as Dictionary)[seg]
	return cursor


static func stringify_species(doc: Dictionary) -> String:
	var copy := doc.duplicate(true)
	copy["format_version"] = FORMAT_VERSION
	return _serialize_value(copy, "", 0) + "\n"


static func save_species_file(path: String, doc: Dictionary) -> Error:
	var dir_path := path.get_base_dir()
	if not dir_path.is_empty() and not DirAccess.dir_exists_absolute(dir_path):
		var mk_err := DirAccess.make_dir_recursive_absolute(dir_path)
		if mk_err != OK:
			return mk_err
	var text := stringify_species(doc)
	var file := FileAccess.open(path, FileAccess.WRITE)
	if file == null:
		return FileAccess.get_open_error()
	file.store_string(text)
	file.close()
	return OK


static func _serialize_value(val: Variant, path: String, indent: int) -> String:
	if val == null:
		return "null"
	if val is bool:
		return "true" if val else "false"
	if val is String:
		return JSON.stringify(val)
	if val is int:
		return "%d" % val
	if val is float:
		if WHOLE_NUMBER_PATHS.has(path):
			return "%d" % int(round(val))
		return _format_float(val)
	if val is Array:
		var arr := val as Array
		if arr.is_empty():
			return "[]"
		if path == "roots.main_length_ratio":
			var inline_parts := PackedStringArray()
			for item in arr:
				inline_parts.append(_serialize_value(item, "", indent))
			return "[%s]" % ", ".join(inline_parts)
		var pad := "  ".repeat(indent + 1)
		var close_pad := "  ".repeat(indent)
		var lines := PackedStringArray()
		for i in arr.size():
			var child_path := "stage_curve[]" if path == "stage_curve" else "%s[%d]" % [path, i]
			lines.append(pad + _serialize_value(arr[i], child_path, indent + 1))
		return "[\n%s\n%s]" % [",\n".join(lines), close_pad]
	if val is Dictionary:
		var dict := val as Dictionary
		if dict.is_empty():
			return "{}"
		var keys := _ordered_keys(dict, path)
		var pad := "  ".repeat(indent + 1)
		var close_pad := "  ".repeat(indent)
		var lines := PackedStringArray()
		for key in keys:
			var child_path := key if path.is_empty() else (key if path == "stage_curve[]" else "%s.%s" % [path, key])
			lines.append("%s%s: %s" % [pad, JSON.stringify(key), _serialize_value(dict[key], child_path, indent + 1)])
		return "{\n%s\n%s}" % [",\n".join(lines), close_pad]
	return JSON.stringify(val)


static func _ordered_keys(dict: Dictionary, path: String) -> Array[String]:
	var preferred: Array = []
	if path.is_empty():
		preferred = TOP_KEY_ORDER
	elif path == "stage_curve[]":
		preferred = SECTION_KEY_ORDERS["stage_point"]
	elif SECTION_KEY_ORDERS.has(path):
		preferred = SECTION_KEY_ORDERS[path]
	var out: Array[String] = []
	for k in preferred:
		if dict.has(k):
			out.append(str(k))
	var extras: Array[String] = []
	for k in dict.keys():
		var ks := str(k)
		if not out.has(ks):
			extras.append(ks)
	extras.sort()
	out.append_array(extras)
	return out


static func _format_float(v: float) -> String:
	var clean := snappedf(v, 0.000001)
	if is_zero_approx(clean):
		return "0.0"
	if is_equal_approx(clean, round(clean)):
		return "%.1f" % round(clean)
	var text := "%.6f" % clean
	while text.ends_with("0"):
		text = text.left(text.length() - 1)
	if text.ends_with("."):
		text += "0"
	return text
