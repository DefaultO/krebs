use std::process::Command;

#[test]
fn periodic_reports_keep_all_measured_ticks() {
    for ticks in ["4", "5"] {
        let out = Command::new(env!("CARGO_BIN_EXE_krebs"))
            .args(["bench", "--world", "1x1", "--bots", "1", "--warmup", "1", "--ticks", ticks, "--report-every", "2"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{text}\n{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(text.lines().filter(|line| line.starts_with("every ")).count(), 2, "{text}");
        assert!(text.contains(&format!("measured: {ticks} ticks in ")), "{text}");
    }
}
