use std::fs;
use std::process::Command;

#[test]
fn forced_import_preserves_the_legacy_database() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("import-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let legacy = dir.join("db.json");
    let original = r#"{"collections":[]}"#;
    fs::write(&legacy, original).unwrap();
    let import = |source: &str, force: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_krebs"));
        cmd.current_dir(&dir).args(["import", source, "--data", "."]);
        if force {
            cmd.arg("--force");
        }
        cmd.output().unwrap()
    };

    assert_eq!(import("db.json", false).status.code(), Some(2));
    fs::write(dir.join("bad.json"), "{").unwrap();
    for source in ["missing.json", "bad.json"] {
        assert_eq!(import(source, true).status.code(), Some(2));
        assert_eq!(fs::read_to_string(&legacy).unwrap(), original);
        assert!(!dir.join("world.bin").exists());
    }

    let out = import("db.json", true);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(dir.join("world.bin").is_file());
    assert_eq!(fs::read_to_string(&legacy).unwrap(), original);

    let other = r#"{"collections":[{"name":"env","data":[{"$loki":1,"databaseVersion":9,"data":{"gameTime":47}}]}]}"#;
    fs::write(dir.join("other.json"), other).unwrap();
    assert!(import("other.json", true).status.success());
    let opts = engine::loki::ImportOpts { seed: 1, profile: engine::policy::Profile::Private, now_ms: 1, nominal_tick_ms: 1000 };
    let (world, _) = engine::persist::load(&dir, &opts).unwrap().unwrap();
    assert_eq!(world.time, 47);
    assert_eq!(fs::read_to_string(&legacy).unwrap(), original);
    fs::remove_dir_all(dir).unwrap();
}
