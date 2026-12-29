//! A scene or prefab file that is not there is the caller's to hear of, and no error of the engine's; one that is
//! there and cannot be read is both. (In a process of its own: the log's count of errors is one for all.)

use gizmo_core::logger::{errors_logged, install_console_subscriber};
use gizmo_scene::SceneData;

#[test]
fn a_missing_file_is_answered_and_not_logged_as_an_error() {
    install_console_subscriber();
    let mut world = gizmo_core::World::new();
    let registry = gizmo_core::registry::ComponentRegistry::new();
    let folder = std::env::temp_dir().join(format!("gizmo-missing-scene-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let path = |name: &str| folder.join(name).to_string_lossy().into_owned();

    let missing = SceneData::load_into(&path("none.scene"), &mut world, &registry);
    assert!(missing.is_err());
    let missing = SceneData::load_prefab(&path("none.prefab"), None, &mut world, &registry);
    assert!(missing.is_err());
    assert_eq!(errors_logged(), Some(0), "asking for it is no fault");

    std::fs::write(path("broken.scene"), "not a scene (").expect("written");
    let broken = SceneData::load_into(&path("broken.scene"), &mut world, &registry);
    assert!(broken.is_err());
    assert_eq!(errors_logged(), Some(1), "a broken one is");

    std::fs::write(path("broken.prefab"), "not a prefab (").expect("written");
    let broken = SceneData::load_prefab(&path("broken.prefab"), None, &mut world, &registry);
    std::fs::remove_dir_all(&folder).expect("cleaned up");
    assert!(broken.is_err());
    assert_eq!(errors_logged(), Some(2), "and a broken prefab");
}
