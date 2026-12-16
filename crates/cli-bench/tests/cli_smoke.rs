use std::fs;
use std::process::Command;

use tempfile::TempDir;

#[test]
fn cli_bench_exits_zero_and_reports_core_health() {
    let output = Command::new(env!("CARGO_BIN_EXE_cli-bench"))
        .output()
        .expect("failed to execute cli-bench binary");

    assert!(
        output.status.success(),
        "cli-bench exited with non-zero status: {:?}, stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("stdout must be valid UTF-8");
    assert!(
        stdout.contains("core-fs:ok"),
        "expected stdout to contain 'core-fs:ok', got: {stdout}"
    );
    assert!(
        stdout.contains("core-net:ok"),
        "expected stdout to contain 'core-net:ok', got: {stdout}"
    );

    let parsed: serde_json::Value =
        serde_json::from_str(&stdout).expect("stdout must be valid JSON");
    assert_eq!(parsed["core_fs_ping"], "core-fs:ok");
    assert_eq!(parsed["core_net_ping"], "core-net:ok");
    assert!(parsed["engine_info"]["cpu_cores"].as_u64().unwrap_or(0) >= 1);
}

#[test]
fn cli_bench_scan_json_outputs_valid_scan_result() {
    let tmp = TempDir::new().expect("create temp dir");
    fs::create_dir(tmp.path().join("sub")).expect("create sub");
    fs::write(tmp.path().join("a.txt"), "hello").expect("write a.txt");
    fs::write(tmp.path().join("sub/b.txt"), "world").expect("write b.txt");

    let output = Command::new(env!("CARGO_BIN_EXE_cli-bench"))
        .args(["scan", tmp.path().to_str().unwrap(), "--json"])
        .output()
        .expect("failed to execute cli-bench scan --json");

    assert!(
        output.status.success(),
        "cli-bench scan failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("stdout must be valid UTF-8");
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout).expect("scan --json stdout must be valid JSON");
    assert_eq!(parsed["total_files"], 2);
    assert_eq!(parsed["total_dirs"], 1);
    assert_eq!(parsed["errors_skipped"], 0);
    assert_eq!(parsed["entries"].as_array().map(Vec::len), Some(3));
}

#[test]
fn cli_bench_copy_json_copies_files_and_outputs_valid_report() {
    let src = TempDir::new().expect("create src");
    let dst = TempDir::new().expect("create dst");

    fs::create_dir(src.path().join("nested")).expect("create nested");
    fs::write(src.path().join("one.txt"), "1111").expect("write one");
    fs::write(src.path().join("nested/two.txt"), "222222").expect("write two");

    let output = Command::new(env!("CARGO_BIN_EXE_cli-bench"))
        .args([
            "copy",
            src.path().to_str().unwrap(),
            dst.path().to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("failed to execute cli-bench copy --json");

    assert!(
        output.status.success(),
        "cli-bench copy failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("stdout must be valid UTF-8");
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout).expect("copy --json stdout must be valid JSON");
    assert_eq!(parsed["files_copied"], 2);
    assert_eq!(parsed["dirs_created"], 1);
    assert_eq!(parsed["bytes_copied"], 10);
    assert_eq!(parsed["cancelled"], false);
    assert!(dst.path().join("nested/two.txt").exists());
}

#[test]
fn cli_bench_copy_ignore_skips_gitignored_entries() {
    let src = TempDir::new().expect("create src");
    let dst = TempDir::new().expect("create dst");

    fs::write(src.path().join(".gitignore"), "dist/\n*.log\n").expect("write .gitignore");
    fs::create_dir(src.path().join("src")).expect("create src");
    fs::create_dir(src.path().join("dist")).expect("create dist");
    fs::write(src.path().join("src/main.rs"), "fn main() {}").expect("write main.rs");
    fs::write(src.path().join("src/app.log"), "ignored").expect("write app.log");
    fs::write(src.path().join("dist/bundle.js"), "ignored").expect("write bundle.js");

    let output = Command::new(env!("CARGO_BIN_EXE_cli-bench"))
        .args([
            "copy",
            src.path().to_str().unwrap(),
            dst.path().to_str().unwrap(),
            "--ignore",
            "--json",
        ])
        .output()
        .expect("failed to execute cli-bench copy --ignore --json");

    assert!(
        output.status.success(),
        "cli-bench copy --ignore failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("stdout must be valid UTF-8");
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout).expect("copy --ignore --json stdout must be valid JSON");
    assert_eq!(parsed["files_copied"], 2); // .gitignore + src/main.rs
    assert!(dst.path().join("src/main.rs").exists());
    assert!(!dst.path().join("dist").exists());
    assert!(!dst.path().join("src/app.log").exists());
}
