//! A step is the same on every operating system only while nothing in it asks the platform's C
//! library for a sine: glibc's and Windows' differ in the last bit. This holds the crates a step
//! runs through to `gizmo_math::portable`. It reads their source, so it catches the call on the
//! machine it was written on, where the results would agree.

use std::path::{Path, PathBuf};

/// Methods of `f32` and of glam's that reach the platform's library.
const ASKS_THE_PLATFORM: [&str; 22] = [
    ".sin(",
    ".cos(",
    ".sin_cos(",
    ".tan(",
    ".asin(",
    ".acos(",
    ".atan(",
    ".atan2(",
    ".sinh(",
    ".cosh(",
    ".tanh(",
    ".exp(",
    ".exp2(",
    ".ln(",
    ".log2(",
    ".log10(",
    ".powf(",
    ".hypot(",
    ".cbrt(",
    ".slerp(",
    ".to_axis_angle(",
    ".to_euler(",
];
const BUILDS_WITH_IT: [&str; 9] = [
    "f32::atan2(",
    "f32::sin(",
    "f32::cos(",
    "f32::exp(",
    "Quat::from_axis_angle(",
    "Quat::from_scaled_axis(",
    "Quat::from_rotation_",
    "Quat::from_euler(",
    "Mat3::from_rotation_",
];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir)
        .expect("a source directory")
        .flatten()
    {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn a_step_asks_the_platform_for_no_function() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for name in ["core", "rigid", "dynamics", "soft"] {
        sources(
            &crates.join(format!("gizmo-physics-{name}/src")),
            &mut files,
        );
    }
    files.extend(["sea.rs", "rng.rs"].map(|f| crates.join("gizmo-math/src").join(f)));
    assert!(files.len() > 40, "only {} files found", files.len());
    let mut found = Vec::new();
    for file in files {
        if file.components().any(|c| c.as_os_str() == "tests") || file.ends_with("tests.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&file).expect("a source file");
        // A file's unit tests are its end.
        let text = (text.match_indices("\n#[cfg(test)]"))
            .find(|(at, _)| {
                text[*at..]
                    .lines()
                    .skip(2)
                    .take(3)
                    .any(|l| l.starts_with("mod "))
            })
            .map_or(text.as_str(), |(at, _)| &text[..at]);
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            if (ASKS_THE_PLATFORM.iter().chain(&BUILDS_WITH_IT)).any(|call| code.contains(call)) {
                found.push(format!("{}:{}: {}", file.display(), n + 1, code.trim()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "use gizmo_math::portable:\n{}",
        found.join("\n")
    );
}
