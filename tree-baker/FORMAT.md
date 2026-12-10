# Tree baker formats

The tree baker makes tree bodies from species files. A body is the trunk, the boughs, the twigs and
the canopy of one tree variant. Sites reuse a body with their own yaw and a scale from 0.9 to 1.1. The
site phase adds roots, ground and walk data for each site.

## Commands

```bash
tree-baker body --species <file> [--blend <file> --weight <0..1>] [--height <m>] \
                [--stage <sapling|young|mature|ancient> | --age <0..1>] [--seed <n>] \
                --budget <file> --out-dir <dir>
tree-baker bake (--ops <file> | --ops-dir <dir>) --species-dir <dir> --budget <file> --out-dir <dir> \
                [--terrain <hpch> [--masks <file>] [--cave-floors <dir>]]
tree-baker validate [--species <file>] [--ops <file>] [--budget <file>]
```

A command prints one JSON line. On failure the line goes to standard error with a `code`:

| Code | Exit | Cause |
| --- | --- | --- |
| `INVALID_SPEC` | 2 | Malformed JSON, an unknown field, or a value outside its range |
| `LIMIT_EXCEEDED` | 2 | Over 4,096 trees in a tile, over 256 points in a root run, a file over its size limit, or a body that asks for over 1,000,000 leaf cards |
| `BUDGET_EXCEEDED` | 3 | A body over its triangle cap while the budget file has `"enforce": true` |
| `IO` | 1 | A file system failure, another bake that writes the same output folder, or an output folder that holds files that no bake wrote |

A bake writes into a staging folder beside the output folder and swaps the two in one step. A bake
that stops early leaves the output folder as it was. The next bake removes the stale staging folder.

A bake replaces the whole output folder. It writes the empty file `.tree-baker-output` into its
output. It refuses an output folder that holds files and lacks that file. While it runs, a bake
holds a lock on the file `.<folder name>.tree-baker-lock` beside the output folder, and a second
bake of the same folder stops with `IO`.

The baker reads a file only up to its size limit: 256 KB for a species file, 64 KB for a budget
file and 16 MB for an op list.

## Species file (`format_version` 1)

`src/default_species.json` holds every field with its default. A species file states `id` and the
fields that differ. An unknown field is refused, except inside `roots`, `stamps` and `palette`, which
the site phase and the editor read. Lengths are fractions of the tree height unless stated.

| Section | Fields that carry a rule |
| --- | --- |
| top level | `id` is the file name. `default_height_m` is 1 to 320. `trunks` is 1 to 5: with more than one, each stem stands from the ground as its own lobe of one closed trunk surface, and the stems part at a fork. `habit` is `spreading` (the default: an old broadleaf crown that divides low) or `excurrent` (one leader with side boughs, for a conifer). |
| `spread` | Read for the `spreading` habit only. `first_limb_height` is 0.05 to 0.16: the height of the lowest scaffold limb. `crown_spread` is 0.85 to 1.10: the crown width over the tree height. `scaffold_count` is 3 to 8, and `scaffold_radius_ratio` is 0.40 to 0.6 of the bole radius. A scaffold limb is at most 14 base diameters long and at most 0.60 of the height, and a limb of order 2 or 3 is at most 0.5 of its parent: these limits are not species fields. Each scaffold limb is fitted so that its tip ends at 0.95 of the dome shell, and a branchlet is clipped at that shell. `crown_break` (0.3 to 0.6) is the height where the trunk divides into `leaders` (2 to 4) co-dominant stems. `limbs_per_scaffold` is 2 to 8: the limbs of order 2 on a scaffold limb. `branchlets_per_limb` is 2 to 8: the branchlets on a limb of order 2, and 4 keeps the baker's own stations. `split_levels_min` and `split_levels_max` (1 to 3) bound the orders of welded limbs under a scaffold limb: each scaffold limb takes a seeded number in that range, and above 1 its heaviest limb of order 2 carries limbs of its own. `limb_bend` is 0 to 1. A leaf cluster is at most 0.04 of the tree height, up to 4 m at 100 m, and gains 0.02 m for each metre of height above that. Above 75 m the baker multiplies the limbs along a bough, the limbs on a stem and the branchlets by the tree height over 75 m, to 1.6 at most, and the leaf clusters of the budget class by the square of the tree height over the higher of 75 m and the floor of the class. The crown is a dome: a limb above the scaffold limbs and each limb of order 2 stay inside the crown radius up to 0.55 of the height, and inside a radius that falls to half of it at the top. `base_flare` is 0 to 0.3. `buttress_groups` (3 to 5) gathers the root sockets into ridges that rise to the first limb: `ridge_amount`, `ridge_floor` (the share of the amount that is left at the first limb), `ridge_toe`, and `ridge_twist_deg` (10 to 40: the turn of each ridge between the ground and the first limb). A single-stem trunk of 15 m and above with inactive `morph` is at most 1.35 bole radii wide at the ground (raised allometrically when `morph.allometric_flair` is positive): the baker lowers the seeded ridge amounts of a variant, to half at most, until it fits, and refuses a species that still does not fit. `burls` is 0 to 4, drawn where the stage's `gnarl_scale` is over 1.2. `knots` is a dial from 0 to 1: it sets the number and the depth of the knots, rounded swellings of the bark on the trunk below the crown break and on each limb with a radius of 0.3 bole radii or more, at every stage. At 0 the body has no knot and is the same bytes as before the dial. A knot is at least 0.6 of a bark ring spacing wide, so it reads as a swelling, not as a sharp scar. With `trunks` 1, `merged_every` (0 to 6, 0 for never) makes each variant whose seed leaves the remainder 1 a merged base of 2 or 3 stems; `fork_height` (0.05 to 0.16) is where those stems part, and `merged_mass` (1.0 to 1.3) is the cross-section of the merged trunk over that of a single stem of the same height. |
| `skeleton` | `height_to_width` is 9 to 13: the height over the width of the trunk at the ground before the flare. The flare and its lobes add to that width. `bough_length_ratio` is at most 0.35. `split_length_ratio` is at most 0.5: the length of a twig over the length of its bough. |
| `flare` | The basal flare, the buttress lobes toward each root socket, the flutes, and `skirt`: how far the trunk continues under the ground, in trunk radii. |
| `collar` | `under` is 1.3 or more and `top` is under 1.3: the collar radius over the child radius on the underside and on the top. |
| `canopy` | `kit` (`prototypes` 3 to 8, `droop`, `openness`, `card_size`) and scatter settings (`instance_density`, `instance_radius_min`/`max` in 0.012 to 0.04 of tree height, `instance_scale_min`/`max` in 0.75 to 1.3, `inward_falloff`). `mass_ratio` scales the merged shadow-proxy and LOD2 lobe hulls. |
| `bark` | `tile_m` is the length of one texture repeat. `texture_px / tile_m` must be 256 or more. |
| `detail` | Multipliers on the mesh and card counts of the class preset. |
| `morph` | Seven dials in 0 to 1 (all 0 by default, keeping existing species byte-identical): `allometric_flair` widens the bole, basal flare and buttress ridges with `smoothstep(28, 240, height_m)`; `self_prune` lifts the lowest limbs upward on tall trees; `vertical_wave` adds 3D out-of-plane vertical S-curves and crooked elbows; `weeping` adds pendulous hanging branchlet curtains and downward-draped elongated canopy instances; `swamp_knees` raises stilt buttresses and marsh-knee arches along outer roots; `extra_tiers` adds upper bough tiers as height grows; `crown_arch` adds mid-span gravity sag with phototropic tip lift and a domed upper crown envelope. |
| `roots` | `main_count` root sockets with `base_radius_ratio` (0.5 or more) of the trunk radius. `body_root_length`, in trunk widths, is the length of the short roots that a tree under 15 m carries in its body. Optional `branch_reach_ratio` (0.8 to 2.2) sets main-root target reach from `branch_reach_m`; `buttress_height_ratio` (0 to 2.5) scales how high curved root-to-trunk buttress collars sweep up the trunk wall. |
| `stage_curve` | Four points: `age`, `height_scale`, `slenderness`, `bough_fraction`, `gnarl_scale`. Age and height rise from stage to stage. |

`--height` is the height of the mature tree, from 1 m to 320 m. The stage scales it, and the scaled
height must not be over 320 m. For a tree of 15 m or more with inactive `morph`, the baker keeps the
height at 9 to 13 trunk widths, whatever the stage's `slenderness` asks for; when
`morph.allometric_flair` is positive, the bole widens allometrically down to 5.2 height-to-width on
colossal trees.

The baker rounds the height to 0.1 m, an age to 0.001 and a blend weight to 0.001. The body key
holds the rounded values, so one key names one body.

A hybrid blends two species by a weight. Each number is `a * (1 - w) + b * w`. A whole-number field
is then rounded. A text value comes from the species that the weight favours. Weight 0 gives the
bytes of the first species. Two valid species give a valid hybrid at each weight: where the blended
collar would wrap its parent, the baker makes `collar.under` smaller, and the value stays between
the two source values. Where the rounded `bark.texture_px` would give under 256 texels per metre,
the baker makes it larger.

## Budget file (`format_version` 2)

`budget.json` lists the size classes from the lowest. A height between two classes takes the class
below. Each class has `body_lod0_triangles` and `roots_lod0_triangles`, which together are the
proposed cap of the spec, and a `detail` preset: bark ring/stride/weld settings plus
`canopy_instances` (target leaf-cluster instance count at LOD0), `canopy_prototypes` (1 to 4
prototypes used per body), `shadow_proxy_triangles` (LOD0 `canopy_shadow` budget, capped at 8,000
and 15% of `body_lod0_triangles`) and `lod2_mass_triangles` (LOD2 merged `canopy_mass` budget).
`weld_junctions` chooses the junction: `true` opens the parent and stitches the child's collar in,
so the bark is one closed surface; `false` lets the limbs pass through each other and blends the
child's normals into the parent's. LOD1 and LOD2 never weld. With `"enforce": false` a body over
its cap bakes and its manifest carries a warning.

## Op list (`format_version` 1)

One file is one tile.

```json
{
  "format_version": 1,
  "tile": "tile_0_0",
  "placements": [
    {
      "id": "t0001",
      "species": "meadow-oak",
      "blend": { "species": "weeping-willow", "weight": 0.25 },
      "stage": "mature",
      "height_m": 72,
      "variant": 0,
      "seed": 41,
      "position": [120.0, -64.0],
      "yaw_deg": 30,
      "scale": 1.0,
      "root_runs": [[[121.0, -64.0], [130.0, -60.0]]]
    }
  ]
}
```

`blend`, `height_m` and `root_runs` are optional. `variant` picks the body (it is the body's seed).
`seed` is for the site phase. Placements with the same species, stage, height and variant share one
body.

## Output

`body` writes one body folder and any shared `clusters/` prototype meshes at the output root.
`bake` writes `clusters/` at the output root, `library.json`, and `bodies/<key>/` for each body.

| File | Content |
| --- | --- |
| `clusters/<prototype id>_lod0.glb`, `_lod1.glb` | Shared unit-radius leaf-cluster prototype meshes at the output root, written once per used prototype id. One node `leaf_cluster`, material `tree_leaf_cards`, `COLOR_0` wind/phase/variation/flutter data. |
| `body_lod0.glb`, `body_lod1.glb`, `body_lod2.glb` | glTF 2.0. LOD1 total triangles (mesh plus instances) are at most half and LOD2 at most a quarter of LOD0. |
| `canopy_<prototype id>.bin` | One headerless binary instance buffer per body and used prototype (trees of 15 m and above only). 16 little-endian 32-bit floats (64 bytes) per instance: three rows of the 3x4 body-space transform (basis X, Y, Z components then origin for each row), followed by 4 custom floats (`xy` = signed octahedral unit proxy normal in instance space in `-1` to `1` with `(0, 0)` reserved as the uninstanced sentinel, `z` = parent limb sway weight in `0` to `1`, `w` = `floor(variation * 31 + 0.5) + clamp(phase, 0, 0.999) * 0.9375`). Ordered most important (outer and upper) first so the first `lod1_count` and `lod2_count` records are the LOD1 and LOD2 prefixes. Matches Godot's `MultiMesh.buffer` with custom data on and colours off. |
| `body.json` | The body manifest (`format` `tree-baker-body`, `format_version` 2). |
| `library.json` | The bodies of a tile, the body of each placement, and the SHA-256 of the op list. |
| `.tree-baker-output` | An empty file that marks the folder as the output of a bake. |

For a tree of 15 m and above, `body_lod0.glb` and `body_lod1.glb` carry two nodes: `bark`
(`tree_bark`) and `canopy_shadow` (`tree_canopy_shadow`, shadow-casting proxy only, never visible;
at most 8,000 triangles and 15% of the class cap at LOD0, half of LOD0 at LOD1). `body_lod2.glb`
carries `bark` and `canopy_mass` (`tree_canopy_mass`, tight shadow-only lobe hulls built from the
LOD1 prefix) while visible foliage draws the `lod2_count` MultiMesh prefix with the LOD1 prototype.
A small tree (4 m to under 15 m) bakes the kit into `leaf_cards` on `body_lod0.glb`,
`body_lod1.glb` and `body_lod2.glb` (with scaled outer/upper LOD1 clusters at LOD2) and writes no
instance files. A bush (under 4 m) has one node, `bush`, with at most two surfaces
(`tree_bush_opaque` and `tree_leaf_cards`) across all three LODs and no instance files. A loader
replaces the materials by name. Leaf cards
cast no shadow.

Each surface has `POSITION`, `NORMAL`, `TEXCOORD_0`, `COLOR_0` and indices. Indices are 16-bit, and
32-bit when the surface has over 65,535 vertices. `COLOR_0` holds data, never light. The sway phase is a share of one sway cycle: it wraps, so 0
and 255 are neighbouring phases, and a shader must use it as an angle (`phase * TAU`):

| Surface | Red | Green | Blue | Alpha |
| --- | --- | --- | --- | --- |
| Bark | Sway weight | Sway phase | Junction blend mask: 1 on the junction line, 0 past the blend band (0.5 m or more). The trunk has the same mask around each root socket | 255 |
| Shadow proxy / LOD2 mass | Sway weight | Sway phase | Lobe variation | 0 |
| Leaf cards in a body | Sway weight of the parent limb | Sway phase of the parent limb | Card variation | Flutter: 0 on the held edge, 255 on the free edge |
| Leaf-cluster prototype | Distance from the cluster centre | Card flutter phase | Card variation | Flutter: 0 on the held edge, 255 on the free edge |

Bark UVs keep one texture scale on every limb. V is the length along the limb over `tile_m`. U wraps
a whole number of times around the limb: the number that brings one wrap closest to `tile_m` at the
thick end of the limb. Prototype vertices puff normals outward from the prototype's own centre, and
each instance carries a proxy normal pointing away from the crown's shading centre.

`body.json` (`format_version` 2) holds: the class and height, `trunk_base_radius_m`, `stems`,
`branch_reach_m`, `first_limb_height_m`, `trunk_profile` (the trunk surface as numbers: taper,
flare, lobes, flutes), `root_sockets` (azimuth, direction, base radius, point), `limbs` (kind,
ordinal, parent, path), `junctions` (child, parent, point, axis, child radius, welded), `lods`
(file, SHA-256, total `triangles` including instanced triangles, `mesh_triangles`,
`instance_triangles`, vertex count and per-surface stats), `canopy` (`prototypes` with id, LOD0 and
LOD1 files, SHA-256 and triangle counts; `instances` with prototype, file, SHA-256, `count`,
`lod1_count` and `lod2_count`; `aabb`; `eye`; `sun_direction`; `shading_centre`; `shadow_proxy_area_ratio`;
`sky_openings`; `sky_opening_share`; `leaf_reference_coverage`), `budget`, `dropped_limbs`,
`warnings`, and `species_resolved`: the species with every default filled in.

`dropped_limbs` counts the planned stems, scaffold limbs and heavy limbs that found no place on
their parent, and the limbs that the bark could not weld. On a spreading tree, a limb of order 2
and a light fill limb of the upper crown are placed only where a collar fits, and one that finds no
room is not counted.

A root socket is where a main root of the site joins the body. The root leaves the trunk at
`point`, which lies on the trunk surface at ground level, along the horizontal `direction`, with
the radius `base_radius_m`. On a body that takes site roots (`site_roots` is true), the trunk's
blend mask is 1 within 1.5 root radii of that axis. It falls to 0 over 0.5 m or one root radius,
the larger.

`warnings` holds one line for each of these: a body over its triangle cap, a limb that the baker
left out because it could not weld it, and (for trees of 15 m and above) a shadow proxy whose
outline from the sun covers outside 0.85 to 1.15 of the leaf-cluster canopy outline. A warning
does not stop a bake.

## The site phase

`src/site.rs` holds the seam. `bake_ops` validates the op list, bakes each body once, writes the
library and calls `SitePhase::bake_sites` with a `SiteContext`: the op list, and for each placement,
in file order, its species, its baked body and its body folder. The site phase writes into the same staged output,
so bodies and site files reach the output folder in one step. `NoSitePhase` writes nothing.

`--terrain` turns the site phase on (`TreeSitePhase` in `src/tiles.rs`). Without it, `bake` writes
bodies only. `--ops-dir`, `--masks` and `--cave-floors` need `--terrain`. A tree of 15 m or more
needs the terrain for its roots and raise, and a bake refuses one whose trunk zone plus 8 m reaches
past the terrain patch edge. With `--terrain`, `--ops` bakes as a single tile through the same path as
`--ops-dir`.

## Site output

### Inputs

| Flag | Content |
| --- | --- |
| `--terrain` | The base terrain as `HPCH` v1 on a 2 m lattice: spacing 2.0 m, origin on a multiple of 2 m. Sample `(i, j)` lies at world `(2i, 2j)`. Another lattice is refused. |
| `--ops-dir` | Every `*.json` file of the folder, in name order, is one tile. Placement ids are unique across the tiles. At most 64 tiles. |
| `--masks` | Exclusion cells (format `tree-baker-masks` v1): `rects` of `[x0, z0, x1, z1]`, `paths` of `{points, half_width_m}` for roads and rivers, and single `cells` of `[x, z]`. The masks and cave cells together may hold at most 16,000,000 cells (`LIMIT_EXCEEDED`). |
| `--cave-floors` | A folder of cave `SPAN` sectors. Each 1 m cell that holds a cave span or a terrain cutout is excluded, and no tree span may go there. |

### Solve

A tile is a unit of input only. The bake solves every placement of every tile in one pass. Its output
is keyed by world (terrain region, 128 m sector, tree id), so it does not depend on where tile borders
fall.

- Order: colossus, landmark, giant, common, then placement id inside a class. File order changes nothing.
- XZ paths: each tree's roots are solved from its own sockets, its own roots and the exclusion cells.
  A tree that is added or removed never moves another tree's roots.
- Heights: two roots of different trees that would come within 0.5 m above the ground are kept apart
  by height. The later root in solve order burrows, or the earlier one where the later root is still
  within its trunk junction. A root inside another tree's trunk zone (trunk radius plus 2.5 widest
  socket radii) burrows. A burrow under another tree's root is a crossing.
- Root height: `y = plate + off + lift`. The plate is the base ground plus the root-plate, trunk and
  ridge stamps. `off` is the burial offset. `lift` is the sweep into the flare, the join to the socket
  and an arch.
- Arches: a main root arches only where the base terrain falls 1.5 m or more under the middle of a span
  of 8 m to 10 m ahead of it, below the mean of the two ends of that span. `arches` is the most arches
  of one tree.
- Root mesh: a main root starts inside the trunk along curved multi-ring buttress leads up the trunk
  wall, and a child root starts inside its parent along a parent-tangent-blended lead. Each surface
  point takes a 360-degree smooth union with the exact flared trunk surface and every other root of
  the same tree, blending area-weighted welded normals into the parent surface gradient and setting the
  triplanar blend mask across every root-to-trunk and root-to-root weld. Every root emits one unbroken
  continuous tube ending in a closed underground dive tip.

The species `roots` section adds (defaults in brackets): `split_radius_ratio` (0.12),
`bury_radius_ratio` (0.03), `main_length_ratio` ([0.85, 1.1] of the tree height, inside 0.5 to 1.2),
optional `branch_reach_ratio` (none, inside 0.8 to 2.2 of `branch_reach_m`), `buttress_height_ratio`
(0.0, inside 0.0 to 2.5 of socket base radius), `buried_share` (0.5) and `arches` (2). The `stamps` section adds `plate_height_ratio` (0.05, inside 0.03
to 0.08), `plate_width_ratio` (0.6), `trunk_height_ratio` (0.5), `trunk_width_ratio` (4.5),
`shoulder_ratio` (0.5), `ridge_ratio` (1.5, inside 0 to 2.5), `cover_m` (0.15), `min_half_width_m`
(4.0, the least allowed) and
`burrow_factor` (1.45). Ratios of length are of the trunk radius unless stated.

### Ground raise

| Stamp | Layer | Amplitude |
| --- | --- | --- |
| Root plate | Plate | `plate_height_ratio` x the tree height, half-width `plate_width_ratio` x the root spread |
| Trunk | Plate | `trunk_height_ratio` x the trunk radius, half-width `trunk_width_ratio` x the trunk radius |
| Cover | Roots | 1.3 x (root top over the plate + `cover_m`) over each buried sample, x `burrow_factor` at a crossing |
| Shoulder | Roots | `shoulder_ratio` x the radius beside each exposed sample of radius 0.3 m or more |
| Ridge | Ridge | `ridge_ratio` x the radius under each exposed sample of radius 0.3 m or more outside an arch, half-width 5 amplitudes or more |
| Mound | Ridge | The largest ridge amplitude at a socket, under the trunk, half-width the trunk radius plus 5 amplitudes |

Each stamp is a raised cosine with a half-width of at least `min_half_width_m`, 3.2 root radii and 2.25
amplitudes. Within a tree, the plate stamps add, and the ridge stamps and the root stamps take the
maximum. Across trees, each layer is the largest value plus 0.6 times the rest. The plate is finished
first. The ridge layer is limited by slope on top of it and then added to it, so the roots ride on the
ridges. The root layer sits on that sum. The total is capped at 16.0 m. It is zero at each lattice sample whose bilinear surface reaches
an excluded cell (any cell of the lattice squares around the sample), so the raised ground over an
excluded cell is the base ground. It is lowered (never raised) until no sample whose base slope is 40
degrees or less is steeper than 40 degrees by central differences, and no facet between two
neighbouring samples whose base facet is 40 degrees or less is steeper than 40 degrees.

`ground/delta_<rx>_<rz>.hpch` holds the raise of one Terrain3D region of 1,024 samples (2,048 m),
cropped to the samples it changes, as `HPCH` v1 on the 2 m lattice. It is the only written form of the
raise. A loader adds it to the region heights after every other height edit. Root heights, spans
and collision use base plus delta with the bilinear arithmetic of the terrain sampler.

### Site files

| File | Content |
| --- | --- |
| `sites/<id>/site.json` | `origin` (the trunk centre on the plate), `yaw_deg`, `scale` and the body folder. The body goes at `origin`, turned by the yaw about +Y and scaled. |
| `sites/<id>/roots_lod0.glb` to `roots_lod2.glb` | One node `roots`, material `tree_bark`, relative to `origin` in world axes. LOD1 halves the sides and rings; LOD2 keeps the thick roots only. Each root is one continuous tube ending in an underground dive tip. COLOR_0: red and green 0, blue the junction blend mask (1 at a root's base, falling to 0 across the smooth-union weld band), alpha 255. |
| `sites/<id>/roots.json` | Each root's path (`tree-baker-roots` v1): parent root and sample, depth, main socket, base radius, the parent's radius before the split, target length, why it ends, arch, and samples of `[x, y, z, r, s, off, lift, flags]` in world space. Flags: 1 buried, 2 burrow, 4 crossing, 8 arch. |
| `sites/<id>/root_collision.glb` | Node `root_collision`: a 6-sided tube along each exposed run of radius 0.5 m or more, relative to `origin`. |
| `sites/<id>/moss_anchors.json` | Anchors for moss and leaf dressing on up-facing exposed root tops, about every 3 m, relative to `origin`. |
| `bodies/<key>/trunk_collision.glb` | Node `trunk_collision`: an 8-sided prism along each trunk, in body space. Not for a bush. |
| `bodies/<key>/occluder.glb` | Node `occluder`: a 6-sided prism inside each trunk of radius 2.0 m or more. |
| `trunk_mask.json` | Each trunk of radius 2.0 m or more at the ground, as a world disc, for walkability masks. |
| `spans/sector_<x>_<z>.span` | Tree walk spans (below). |
| `report.json` | The bake report (below). |
| `timing.json` | `bake_ms` and the SHA-256 of each op-list file as read. The only file that differs between two bakes of the same input; it is in no digest list. |

A site bake writes `library.json` with a `tiles` list of `{tile, ops_sha256}` in place of `tile` and
`ops_sha256`, and its placements sorted by id. `ops_sha256` is the digest of the tile's canonical form
(`canonical_ops` in `src/tiles.rs`: the placements sorted by id, every field written one way), so file
order and formatting do not change it.

### Walk spans

Tree spans are `SPAN` v1 sectors of 128 x 128 cells of 1 m, in their own folder, never mixed with cave
sectors. Each cell that holds a span carries `CELL_FLAG_TREE_ROOTS` (bit 1) and never
`CELL_FLAG_TERRAIN_CUTOUT`. A cell gets spans where a root of radius 0.5 m or more stands with its top
0.5 m or more over the raised ground: where its top line crosses the cell, or where the cell centre
lies under the root. In a flagged cell every air gap is a span, and the terrain is no implicit
foothold:

- A ground span from the raised ground to the underside of the lowest root, when there is a gap.
- A span from each root top to the underside of the next root above, or to open sky.

Each span has `floor_id` 0 and no flag: a root top is open sky, not a cave. The floor of a root top is
the top of the nearest point of that root. Roots that overlap in height in one cell, or leave less than
0.01 m between them, merge into one. A root whose top is less than 0.5 m over the ground, or whose radius
is under 0.5 m, makes no span: it is a bump within the step height.
Where a cell's ground lies inside a root, the cell has no ground span, so no body can stand there.
No span goes into a cave cell.

### Bake report

`report.json` (`tree-baker-bake-report` v1) holds `file_sha256` for every file the bake wrote before
it, `bodies` (triangles for each LOD, collision files), `sites` (main root count, base
radius and length of each main root, root count, root triangles for each LOD against the class cap,
the buried share of main-root samples, the clearance and clear width of each arch, the XZ path digest,
warnings), `ground` (largest raise, delta patches, burrowed samples), `spans` (sectors, cells, ground
gap cells, spans, refused cave cells) and `warnings`. It is byte-identical for one input. The bake time
is in `timing.json` beside it.

## Binary containers

Both containers are little-endian.

`HPCH` v1 is a height patch: the 4 bytes `HPCH`, a `u32` version (1), `f32` origin X and Z in
metres, `f32` spacing in metres, `u32` columns and `u32` rows (2 to 4,096 each), then
`columns * rows` `f32` heights, row-major by Z (`z * columns + x`). `--terrain` also accepts a raw
1024 x 1024 `f32` region at the origin with 2 m spacing.

`SPAN` v1 is one 128 m sector of 1 m cells: the 4 bytes `SPAN`, a `u32` version (1), `i32` sector X
and Z, `f32` origin X and Z, `f32` cell size, `u16` columns and rows, and a `u32` span count. Then
one 8-byte header per cell (`u32` first span, `u16` span count, `u16` cell flags), then one 16-byte
record per span (`f32` floor, `f32` ceiling, `f32` slope in degrees, `u8` floor id, `u8` flags,
`u16` reserved, zero).
