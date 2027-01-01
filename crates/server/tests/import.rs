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
    let out = Command::new(env!("CARGO_BIN_EXE_krebs"))
        .current_dir(&dir).args(["import", "db.json", "--data", ".", "--force=false"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("use --force without a value"));
    assert!(!dir.join("world.bin").exists());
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

#[test]
fn new_requires_force_for_worlds_without_a_spec() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("new-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::create_dir(dir.join("legacy")).unwrap();
    fs::write(dir.join("legacy/db.json"), r#"{"collections":[]}"#).unwrap();
    let krebs = env!("CARGO_BIN_EXE_krebs");
    let out = Command::new(krebs).current_dir(&dir).args(["import", "legacy/db.json", "--data", "imported"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    fs::create_dir(dir.join("backup")).unwrap();
    fs::copy(dir.join("imported/world.bin"), dir.join("backup/world.bin.prev")).unwrap();

    let new = |data: &str, force: bool| {
        let mut cmd = Command::new(krebs);
        cmd.current_dir(&dir).args(["new", "--world", "1x1", "--data", data]);
        if force {
            cmd.arg("--force");
        }
        cmd.output().unwrap()
    };
    for (data, file) in [("imported", "world.bin"), ("backup", "world.bin.prev"), ("legacy", "db.json")] {
        let path = dir.join(data).join(file);
        let before = fs::read(&path).unwrap();
        let out = new(data, false);
        let error = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{data}: {error}");
        assert!(error.contains("holds a world (use --force to replace it)"), "{data}: {error}");
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::read_dir(dir.join(data)).unwrap().count(), 1);
    }

    let out = new("imported", true);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(dir.join("imported/world.json").is_file());
    assert_ne!(fs::read(dir.join("imported/world.bin")).unwrap(), fs::read(dir.join("backup/world.bin.prev")).unwrap());
    fs::remove_dir_all(dir).unwrap();
}
