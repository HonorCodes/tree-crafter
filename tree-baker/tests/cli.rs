mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use support::{crate_dir, field, fixture_path, items, number, text};
use tree_baker::json::JsonValue;
use tree_baker::sha256::sha256_hex;

const BAKER: &str = env!("CARGO_BIN_EXE_tree-baker");
const BODY_FOLDER_FILES: [&str; 5] = [
    ".tree-baker-output",
    "body.json",
    "body_lod0.glb",
    "body_lod1.glb",
    "body_lod2.glb",
];

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, text).unwrap();
        path
    }

    fn entries(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn budget_path() -> PathBuf {
    crate_dir().join("budget.json")
}

fn species_dir() -> PathBuf {
    crate_dir().join("fixtures/species")
}

fn run(args: &[&str]) -> Output {
    Command::new(BAKER).args(args).output().unwrap()
}

fn error_code(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let parsed = JsonValue::parse(stderr.trim())
        .unwrap_or_else(|e| panic!("stderr is not JSON ({e}): {stderr}"));
    text(&parsed, "code").to_string()
}

fn placement(index: usize, extra: &str) -> String {
    format!(
        "{{\"id\": \"t{index}\", \"species\": \"fixture-light\", \"stage\": \"mature\", \"variant\": 0, \"seed\": {index}, \"position\": [{}, {}], \"yaw_deg\": 0, \"scale\": 1.0{extra}}}",
        (index % 64) * 40,
        (index / 64) * 40
    )
}

fn ops(placements: &[String]) -> String {
    format!(
        "{{\"format_version\": 1, \"tile\": \"fixture_0_0\", \"placements\": [{}]}}",
        placements.join(", ")
    )
}

fn root_run(points: usize) -> String {
    let list: Vec<String> = (0..points).map(|i| format!("[{i}, 0]")).collect();
    format!(", \"root_runs\": [[{}]]", list.join(", "))
}

fn digests(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let relative = path.strip_prefix(dir).unwrap().display().to_string();
                out.insert(relative, sha256_hex(&fs::read(&path).unwrap()));
            }
        }
    }
    out
}

fn bake_args<'a>(
    ops: &'a Path,
    out: &'a Path,
    budget: &'a Path,
    species: &'a Path,
) -> Vec<&'a str> {
    vec![
        "bake",
        "--ops",
        ops.to_str().unwrap(),
        "--species-dir",
        species.to_str().unwrap(),
        "--budget",
        budget.to_str().unwrap(),
        "--out-dir",
        out.to_str().unwrap(),
    ]
}

#[test]
fn malformed_or_oversized_input_exits_non_zero_and_writes_nothing() {
    let scratch = Scratch::new("limits");
    let (budget, species) = (budget_path(), species_dir());
    let out = scratch.path("out");

    let whole = fs::read_to_string(fixture_path("fixture-pine")).unwrap();
    let cut = scratch.write("fixture-light.json", &whole[..whole.len() / 2]);
    let truncated = run(&[
        "body",
        "--species",
        cut.to_str().unwrap(),
        "--budget",
        budget.to_str().unwrap(),
        "--out-dir",
        out.to_str().unwrap(),
    ]);
    assert_eq!(truncated.status.code(), Some(2));
    assert_eq!(error_code(&truncated), "INVALID_SPEC");
    fs::remove_file(&cut).unwrap();

    let crowded: Vec<String> = (0..4097).map(|i| placement(i, "")).collect();
    let crowded_ops = scratch.write("crowded.json", &ops(&crowded));
    let over_tile = run(&bake_args(&crowded_ops, &out, &budget, &species));
    assert_eq!(over_tile.status.code(), Some(2));
    assert_eq!(error_code(&over_tile), "LIMIT_EXCEEDED");

    let long_ops = scratch.write("long.json", &ops(&[placement(0, &root_run(257))]));
    let over_run = run(&bake_args(&long_ops, &out, &budget, &species));
    assert_eq!(over_run.status.code(), Some(2));
    assert_eq!(error_code(&over_run), "LIMIT_EXCEEDED");

    let truncated_ops = scratch.write("cut-ops.json", &ops(&[placement(0, "")])[..80]);
    let cut_ops = run(&bake_args(&truncated_ops, &out, &budget, &species));
    assert_eq!(cut_ops.status.code(), Some(2));

    assert_eq!(
        scratch.entries(),
        ["crowded.json", "cut-ops.json", "long.json"],
        "no output folder and no staging folder is left"
    );

    let full: Vec<String> = (0..4096).map(|i| placement(i, "")).collect();
    let at_tile_limit = scratch.write("full.json", &ops(&full));
    assert!(
        run(&["validate", "--ops", at_tile_limit.to_str().unwrap()])
            .status
            .success()
    );
    let at_run_limit = scratch.write("run256.json", &ops(&[placement(0, &root_run(256))]));
    assert!(
        run(&["validate", "--ops", at_run_limit.to_str().unwrap()])
            .status
            .success()
    );
}

#[test]
fn a_device_that_reports_no_size_is_read_only_to_the_limit() {
    let endless = run(&["validate", "--species", "/dev/zero"]);
    assert_eq!(endless.status.code(), Some(2));
    assert_eq!(error_code(&endless), "LIMIT_EXCEEDED");
}

fn body_args<'a>(out: &'a Path, budget: &'a Path, species: &'a Path) -> Vec<&'a str> {
    vec![
        "body",
        "--species",
        species.to_str().unwrap(),
        "--budget",
        budget.to_str().unwrap(),
        "--out-dir",
        out.to_str().unwrap(),
    ]
}

#[test]
fn a_bake_replaces_only_an_empty_folder_or_an_earlier_bake() {
    let scratch = Scratch::new("foreign");
    let (budget, species) = (budget_path(), fixture_path("fixture-light"));
    let foreign = scratch.path("world-data");
    fs::create_dir_all(foreign.join("sub")).unwrap();
    fs::write(foreign.join("notes.txt"), "keep").unwrap();
    fs::write(foreign.join("sub/data.bin"), [1u8, 2, 3]).unwrap();
    let before = digests(&foreign);

    let refused = run(&body_args(&foreign, &budget, &species));
    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(error_code(&refused), "IO");
    assert_eq!(digests(&foreign), before, "the folder is as it was");
    assert_eq!(
        scratch.entries(),
        ["world-data"],
        "nothing is left beside it"
    );

    let empty = scratch.path("empty");
    fs::create_dir(&empty).unwrap();
    assert!(run(&body_args(&empty, &budget, &species)).status.success());
    let first = digests(&empty);
    assert!(first.contains_key("body.json"));
    assert!(run(&body_args(&empty, &budget, &species)).status.success());
    assert_eq!(digests(&empty), first, "an earlier bake is replaced");

    let late = scratch.path("late");
    let mut staged = tree_baker::StagedOutput::begin(&late).unwrap();
    staged.write("body.json", b"{}").unwrap();
    fs::create_dir(&late).unwrap();
    fs::write(late.join("notes.txt"), "written while the bake ran").unwrap();
    assert_eq!(
        staged.commit().err().map(|e| e.code),
        Some(tree_baker::ErrorCode::Io)
    );
    assert_eq!(
        fs::read_to_string(late.join("notes.txt")).unwrap(),
        "written while the bake ran"
    );
    assert_eq!(
        scratch.entries(),
        ["empty", "late", "world-data"],
        "the refused bake leaves no staging folder and no lock file"
    );
}

#[test]
fn one_bake_at_a_time_writes_an_output_folder() {
    let scratch = Scratch::new("lock");
    let out = scratch.path("out");
    let stale = scratch.path(".out.tree-baker-stage.1");
    fs::create_dir(&stale).unwrap();
    fs::write(stale.join("half.glb"), "partial").unwrap();
    let neighbour = scratch.path(".out.tree-baker-stage.7.tree-baker-stage.1");
    fs::create_dir(&neighbour).unwrap();

    let first = tree_baker::StagedOutput::begin(&out).unwrap();
    assert!(
        !stale.exists(),
        "a staging folder of a stopped bake is removed, also when its process number is alive"
    );
    assert!(
        neighbour.exists(),
        "the staging folder of the output 'out.tree-baker-stage.7' is not this bake's to remove"
    );
    fs::remove_dir(&neighbour).unwrap();
    let second = tree_baker::StagedOutput::begin(&out);
    assert_eq!(
        second.err().map(|e| e.code),
        Some(tree_baker::ErrorCode::Io),
        "a second bake of the same folder is refused while the first runs"
    );
    drop(first);
    let third = tree_baker::StagedOutput::begin(&out).unwrap();
    third.commit().unwrap();
    assert_eq!(
        scratch.entries(),
        ["out"],
        "no lock or staging file is left"
    );
}

#[test]
fn an_op_list_bakes_each_body_once_and_lists_every_placement() {
    let scratch = Scratch::new("bake");
    let (budget, species) = (budget_path(), species_dir());
    let out = scratch.path("out");
    let list = ops(&[
        placement(0, ""),
        placement(1, ""),
        placement(
            2,
            ", \"blend\": {\"species\": \"fixture-plain\", \"weight\": 0.5}, \"height_m\": 30",
        ),
    ]);
    let ops_path = scratch.write("ops.json", &list);
    let done = run(&bake_args(&ops_path, &out, &budget, &species));
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );

    let library = JsonValue::parse(&fs::read_to_string(out.join("library.json")).unwrap()).unwrap();
    assert_eq!(text(&library, "ops_sha256"), sha256_hex(list.as_bytes()));
    let bodies = items(&library, "bodies");
    assert_eq!(bodies.len(), 2, "two placements share one body");
    let placements = items(&library, "placements");
    assert_eq!(placements.len(), 3);
    assert_eq!(text(&placements[0], "body"), text(&placements[1], "body"));
    assert_ne!(text(&placements[0], "body"), text(&placements[2], "body"));
    for body in bodies {
        let dir = out.join(text(body, "dir"));
        let manifest =
            JsonValue::parse(&fs::read_to_string(dir.join("body.json")).unwrap()).unwrap();
        assert_eq!(text(&manifest, "format"), "tree-baker-body");
        assert_eq!(number(&manifest, "format_version"), 2.0);
        for lod in items(&manifest, "lods") {
            let bytes = fs::read(dir.join(text(lod, "file"))).unwrap();
            assert_eq!(text(lod, "sha256"), sha256_hex(&bytes));
            assert!(number(lod, "triangles") > 0.0);
        }
        let canopy = field(&manifest, "canopy");
        for proto in items(canopy, "prototypes") {
            let lod0_bytes = fs::read(out.join(text(proto, "lod0_file"))).unwrap();
            let lod1_bytes = fs::read(out.join(text(proto, "lod1_file"))).unwrap();
            assert_eq!(text(proto, "lod0_sha256"), sha256_hex(&lod0_bytes));
            assert_eq!(text(proto, "lod1_sha256"), sha256_hex(&lod1_bytes));
        }
        for inst in items(canopy, "instances") {
            let bytes = fs::read(dir.join(text(inst, "file"))).unwrap();
            assert_eq!(text(inst, "sha256"), sha256_hex(&bytes));
            assert_eq!(bytes.len(), number(inst, "count") as usize * 64);
        }
    }
    let hybrid = JsonValue::parse(
        &fs::read_to_string(out.join(text(&placements[2], "body")).parent().map_or_else(
            || {
                out.join("bodies")
                    .join(text(&placements[2], "body"))
                    .join("body.json")
            },
            |_| {
                out.join("bodies")
                    .join(text(&placements[2], "body"))
                    .join("body.json")
            },
        ))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        text(&hybrid, "species_id"),
        "fixture-light+fixture-plain+w0500"
    );
    assert_eq!(field(&hybrid, "mature_height_m").as_f64(), Some(30.0));
}

#[test]
fn a_bake_that_is_killed_leaves_the_previous_output_unchanged() {
    let scratch = Scratch::new("kill");
    let budget = budget_path();
    let out = scratch.path("out");
    let species = fixture_path("fixture-oak");
    let body = |height: &str| {
        let mut command = Command::new(BAKER);
        command
            .args(["body", "--species", species.to_str().unwrap(), "--budget"])
            .arg(&budget)
            .args(["--height", height, "--out-dir"])
            .arg(&out)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    };
    assert!(body("20").status().unwrap().success());
    let before = digests(&out);
    for required in BODY_FOLDER_FILES {
        assert!(before.contains_key(required), "missing {required}");
    }
    assert!(
        before
            .keys()
            .any(|k| k.starts_with("canopy_") && k.ends_with(".bin")),
        "missing canopy instance files: {:?}",
        before.keys().collect::<Vec<_>>()
    );
    assert!(
        before
            .keys()
            .any(|k| k.starts_with("clusters/") && k.ends_with("_lod0.glb")),
        "missing shared prototype meshes: {:?}",
        before.keys().collect::<Vec<_>>()
    );

    let mut second = body("250").spawn().unwrap();
    let prefix = ".out.tree-baker-stage.";
    let started = Instant::now();
    while !scratch
        .entries()
        .iter()
        .any(|name| name.starts_with(prefix))
    {
        assert!(
            started.elapsed() < Duration::from_secs(60) && second.try_wait().unwrap().is_none(),
            "the second bake never opened its staging folder"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        second.try_wait().unwrap().is_none(),
        "the second bake must still run when it is stopped"
    );
    second.kill().unwrap();
    assert!(!second.wait().unwrap().success());
    assert_eq!(digests(&out), before, "the previous output changed");
    assert!(
        scratch
            .entries()
            .iter()
            .any(|name| name.starts_with(prefix)),
        "the stopped bake leaves its staging folder beside the output, not in it"
    );

    assert!(body("20").status().unwrap().success());
    assert_eq!(
        digests(&out),
        before,
        "a later bake of the same request restores the same bytes"
    );
    assert_eq!(
        scratch.entries(),
        ["out"],
        "a stale staging folder is removed by the next bake"
    );
}

#[test]
fn the_fixture_bake_succeeds_in_a_network_namespace_with_no_route() {
    let scratch = Scratch::new("offline");
    let out = scratch.path("out");
    let wrappers: [&[&str]; 3] = [
        &["unshare", "--user", "--map-root-user", "--net"],
        &["unshare", "--net"],
        &["sudo", "-n", "unshare", "--net"],
    ];
    let isolated = |tail: &[&str]| -> Option<(Vec<String>, Output)> {
        wrappers.iter().find_map(|wrapper| {
            let line: Vec<String> = wrapper
                .iter()
                .chain(tail.iter())
                .map(|s| s.to_string())
                .collect();
            let output = Command::new(&line[0]).args(&line[1..]).output().ok()?;
            output
                .status
                .success()
                .then(|| (wrapper.iter().map(|s| s.to_string()).collect(), output))
        })
    };
    let Some((wrapper, listing)) = isolated(&["cat", "/proc/net/route"]) else {
        panic!(
            "this test needs `unshare --net` (as the user, as root, or through sudo) to make a network namespace"
        );
    };
    let routes = |table: &str| {
        table
            .lines()
            .skip(1)
            .filter(|line| !line.trim().is_empty())
            .count()
    };
    assert_eq!(
        routes(&String::from_utf8_lossy(&listing.stdout)),
        0,
        "the namespace must have no route, so that no packet can leave it"
    );
    assert!(
        routes(&fs::read_to_string("/proc/net/route").unwrap()) >= 1,
        "the route table outside the namespace must show a route, or the listing proves nothing"
    );

    let baked = Command::new(&wrapper[0])
        .args(&wrapper[1..])
        .args([BAKER, "body", "--species"])
        .arg(fixture_path("fixture-light"))
        .arg("--budget")
        .arg(budget_path())
        .arg("--out-dir")
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        baked.status.success(),
        "{}",
        String::from_utf8_lossy(&baked.stderr)
    );
    let written = digests(&out);
    for required in BODY_FOLDER_FILES {
        assert!(written.contains_key(required), "missing {required}");
    }
    assert!(
        written
            .keys()
            .any(|k| k.starts_with("clusters/") && k.ends_with("_lod0.glb")),
        "missing shared prototype meshes"
    );
    assert!(
        written
            .keys()
            .any(|k| k.starts_with("canopy_") && k.ends_with(".bin")),
        "missing canopy instance files"
    );
}
