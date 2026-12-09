# Tree Crafter

Tree Crafter is a Godot 4.8 editor plugin for designing procedural trees, plus the Rust command-line
baker that builds them. You edit a species file with sliders, the baker turns it into glTF meshes,
and the plugin shows the result in a live 3D preview.

![World tree at 150 m in the Tree Crafter workspace](docs/images/editor-world-tree.png)

The baker covers everything from a 1 m shrub to a 300 m giant. A species describes how a tree
grows, not a fixed mesh, so the same file gives you a sapling, a mature tree and an ancient one, and
every seed gives a different variant. Output is deterministic: the same species, height, stage and
seed always produce the same bytes.

What a bake gives you:

- Bark meshes at three levels of detail, with welded branch collars so a limb grows out of its
  parent instead of poking through it
- Leaf-cluster prototypes and per-tree instance buffers laid out for `MultiMesh`
- Sway weights and phases for every limb and leaf cluster, so a wind shader can move bark and leaves
  together
- A shadow proxy for the canopy and a merged far-distance crown for LOD2
- Trunk and root collision, an occluder for wide trunks
- Optionally, surface roots that follow the terrain and a ground height delta that raises the soil
  around them

| Weeping willow, 80 m | Redwood, 80 m |
| --- | --- |
| ![Weeping willow](docs/images/editor-weeping-willow.png) | ![Redwood conifer](docs/images/editor-redwood-conifer.png) |

## Quick start

You need Rust 1.89 or newer and Godot 4.8.

```bash
git clone https://github.com/HonorCodes/tree-crafter.git
cd tree-crafter/tree-baker
cargo build --release
```

Then open the repository folder as a project in Godot 4.8. The plugin is already enabled in
`project.godot`. Click **Trees** in the editor's top bar, pick a species from the dropdown and the
first preview bakes on its own.

The plugin looks for the baker in this order:

1. The `TREE_BAKER_BIN` environment variable
2. `$CARGO_TARGET_DIR/release/tree-baker`
3. `tree-baker/target/release/tree-baker` inside the project
4. `bin/tree-baker` inside the project
5. Anything called `tree-baker` on your `PATH`

If none of those exist, open **Paths** and either point it at a binary or press
**Build Baker (Release)**, which runs `cargo build --release` for you. The paths you set are saved
per project.

### Using it in your own project

Copy `addons/tree_crafter` into your project's `addons/` folder and enable **Tree Crafter** under
**Project > Project Settings > Plugins**. Put the `tree-baker` binary on your `PATH` (or set
`TREE_BAKER_BIN`), then use **Paths** to choose a species folder and, if you want, a budget file.
Without a budget file the plugin writes a built-in one.

## The workspace

The workspace's left column holds every species parameter, grouped into seven sections:

| Section | What it controls |
| --- | --- |
| Trunk & Allometry | Habit (spreading or excurrent), reference height, number of trunks, taper, gnarl, knots, burls, merged stems, and how the trunk thickens as the tree gets taller |
| Root Flare & Arches | Basal flare, buttress lobes and flutes, twisted buttress ridges, swamp knees, root sockets, root reach and how much of each root is buried |
| Primary & Secondary Branches | Scaffold limbs, co-dominant leaders, split levels, boughs, twigs and branch collars |
| Canopy & Leaves | The leaf-cluster kit (droop, openness, card size), instance density and placement, shadow mass, baked cards for small trees |
| Ground Displacement | The root plate, trunk mound, root ridges and soil cover stamped into the terrain |
| Bark & Leaf Palette | Bark and foliage palettes, bark texture resolution and tile length, mesh and card detail |
| Growth Stage Curve | Age, height scale, slenderness, bough share and gnarl for sapling, young, mature and ancient |

Each control has a reset button, and the filter box at the top narrows the list by name. The
preview card above the viewport sets the seed, the growth stage and the height, with shortcuts for
30, 80, 150 and 260 m. **Roots & Ground** runs the full site bake on a flat test terrain so you can
see the surface roots. **Fast Draft** uses a lighter budget, which helps when you are tuning big
trees: the baker runs on the CPU, and a 150 m world tree can take half a minute or more even in draft. **To 3D Scene** copies the current tree into the scene you have open.

The **Wind** slider runs from calm to storm. The shaders behind it are in
`addons/tree_crafter/shaders/`, and `tree_wind.gdshaderinc` is a working example of how to read the
sway data in your own project.

Saving also runs `tree-baker validate` on the file. The plugin writes species JSON in the same
canonical form the baker reads, so a file saved from the editor bakes to identical bytes from the
command line.

## Presets

`species/` has five species to start from:

- `meadow-oak`: a broad, low-branching oak
- `meadow-shrub`: a 2.5 m shrub
- `redwood-conifer`: a single-leader conifer that sheds its lower limbs as it grows
- `weeping-willow`: hanging curtains of branchlets, a drooping canopy and knee roots
- `world-tree`: a giant whose trunk widens and buttresses as it gets taller

`tree-baker/fixtures/species/` holds the smaller test species the baker's tests use.

## The baker on its own

The baker works without Godot. Every command prints one line of JSON. From the repository root,
with `tree-baker` on your `PATH`:

```bash
# One tree body
tree-baker body --species species/meadow-oak.json --height 24 --stage mature --seed 3 \
    --budget tree-baker/budget.json --out-dir oak-body

# A tile of placed trees, with roots and ground raise on a terrain patch
tree-baker bake --ops tile.json --species-dir species --budget tree-baker/budget.json \
    --out-dir tile-out --terrain terrain.hpch

# Check files without baking
tree-baker validate --species species/world-tree.json
```

Trees fall into size classes by height (bush, small, common, giant, landmark, colossus), and
`tree-baker/budget.json` sets the triangle cap and mesh detail for each class. The species format,
the op list, every output file and the two binary containers are documented in
[`tree-baker/FORMAT.md`](tree-baker/FORMAT.md).

## Tests

```bash
cd tree-baker
cargo test --release
```

The plugin has an end-to-end test that drives the workspace, bakes through the plugin, and checks the
result against a direct command-line bake byte for byte:

```bash
godot --headless --path . --import
godot --headless --path . --script res://tests/test_tree_crafter.gd
```

## License

Mozilla Public License 2.0, see [LICENSE](LICENSE). Copyright (c) 2026 Trevor Forbes. The skeleton growth method is adapted from
[ez-tree](https://github.com/dgreenheck/ez-tree) by Daniel Greenheck, which is under the MIT licence; see
[`tree-baker/THIRD_PARTY_NOTICES.md`](tree-baker/THIRD_PARTY_NOTICES.md).
