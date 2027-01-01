//! `docs/OZELLIKLER.md` is where one looks for what the engine has: each name in it is one the engine has, and
//! each component a scene can hold is in it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn sources(dir: &Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).expect("a folder of sources") {
        let path = entry.expect("its entry").path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(std::fs::read_to_string(&path).expect("a source"));
        }
    }
}

/// What is public in the engine's crates, by name: types, functions, fields, modules, and the crates themselves.
fn public() -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(root().join("crates")).expect("crates/") {
        let krate = entry.expect("a crate").path();
        names.insert(krate.file_name().unwrap().to_string_lossy().into_owned());
        if krate.join("src").is_dir() {
            sources(&krate.join("src"), &mut files);
        }
    }
    let word = |s: &str| -> String {
        s.chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect()
    };
    for line in files.iter().flat_map(|f| f.lines()) {
        let Some(mut rest) = line.trim_start().strip_prefix("pub ") else {
            continue;
        };
        for before in [
            "const ", "async ", "unsafe ", "fn ", "struct ", "enum ", "trait ", "mod ", "type ",
        ] {
            rest = rest.strip_prefix(before).unwrap_or(rest);
        }
        names.insert(word(rest));
    }
    names
}

fn listed() -> Vec<String> {
    let text = std::fs::read_to_string(root().join("docs/OZELLIKLER.md")).expect("the list");
    let rows = text.lines().filter(|l| l.starts_with('|'));
    rows.filter_map(|row| row.split('|').nth(2).map(str::to_owned))
        .flat_map(|cell| {
            let quoted = cell.split('`').skip(1).step_by(2).map(str::to_owned);
            quoted.collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn every_name_in_the_list_is_the_engines() {
    let (public, listed) = (public(), listed());
    assert!(
        listed.len() > 150,
        "{} names read: the list is not read",
        listed.len()
    );
    let gone: Vec<&String> = (listed.iter())
        .filter(|name| !name.split("::").all(|part| public.contains(part)))
        .collect();
    assert!(
        gone.is_empty(),
        "docs/OZELLIKLER.md names what the engine has not: {gone:?}"
    );
}

/// What the list leaves out on purpose: parts of a feature it names by another.
const PARTS: &[&str] = &[
    "PosedLive",     // of a crowd
    "GltfClipEdits", // of a glTF model, kept by the editor
    "FluidState",    // the solver's own
    "DecalDesc",     // what `Decal`, `LodGroup` and `CameraTarget` are saved as
    "LodGroupDesc",
    "CameraTargetDesc",
];

#[test]
fn every_component_a_scene_holds_is_in_the_list() {
    let registry = root().join("crates/gizmo-app/src/scene_registry.rs");
    let registry = std::fs::read_to_string(registry).expect("the scene's registry");
    let text = std::fs::read_to_string(root().join("docs/OZELLIKLER.md")).expect("the list");
    let names: Vec<&str> = (registry.split("reg_or_warn!(").skip(1))
        .filter_map(|call| call.split('"').nth(1))
        .collect();
    assert!(names.len() > 20, "{names:?}: the registry is not read");
    let missing: Vec<&&str> = (names.iter())
        .filter(|n| !text.contains(&format!("{n}`")) && !PARTS.contains(n))
        .collect();
    assert!(
        missing.is_empty(),
        "components docs/OZELLIKLER.md does not name: {missing:?}"
    );
}
