//! 在只放有示例文件的新 Git 仓库中验证使用说明。
#![cfg(unix)]

use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn demo() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let bank = "evals/heng/demo";
    fs::create_dir_all(root.join(bank)).unwrap();
    for file in ["configs/heng.json", "docs/standard.md", "examples/check.sh"] {
        let dest = root.join(file);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(file, dest).unwrap();
    }
    for entry in fs::read_dir(bank).unwrap() {
        let file = entry.unwrap().path();
        fs::copy(&file, root.join(&file)).unwrap();
    }
    for args in [["init", "-q"], ["add", "."]] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(root)
            .status()
            .unwrap()
            .success());
    }
    tmp
}

fn heng(root: &Path, args: &[&str], expected: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_heng"))
        .arg("--root")
        .arg(root)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(expected), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn synthetic_demo_never_proves_production_accuracy_and_edits_expire_it() {
    let tmp = demo();
    let root = tmp.path();
    let status = ["status"];
    let before = heng(root, &status, 1);
    assert_eq!(before[0]["verdict"], "unexamined");

    let report = heng(root, &["exam", "demo"], 0);
    assert_eq!(report["verdict"], "limited");
    assert_eq!(report["classification"]["layer"], "module");
    assert_eq!(report["classification"]["visibility"], "pending");
    assert_eq!(report["classification"]["publication_authorized"], false);
    assert_eq!(report["source_sha256"], before[0]["source_sha256"]);
    assert_eq!(report["gates"]["execution"]["passed"], true);
    assert_eq!(report["gates"]["stability"]["passed"], true);
    let metrics = &report["gates"]["accuracy"]["metrics"];
    let cases = metrics["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 6);
    assert!(cases.iter().all(|case| case["ok"] == true));
    for rate in ["miss", "false_alarm"] {
        assert_eq!(metrics[rate]["total"], 0);
        assert!(metrics[rate]["upper"].is_null());
    }

    let saved = root.join("evals/heng/results/demo.json");
    let bytes = fs::read(&saved).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), report);
    assert_eq!(heng(root, &status, 0)[0]["verdict"], "limited");

    fs::write(root.join("examples/check.sh"), "exit 0\n").unwrap();
    let expired = heng(root, &status, 1);
    assert_eq!(expired[0]["verdict"], "unexamined");
    assert_ne!(expired[0]["source_sha256"], report["source_sha256"]);
    assert_eq!(fs::read(saved).unwrap(), bytes);
}

#[test]
fn unsupported_schema_returns_an_error_without_creating_receipts() {
    let tmp = demo();
    let config = tmp.path().join("configs/heng.json");
    let invalid = fs::read_to_string(&config)
        .unwrap()
        .replace("heng/v1", "heng/v0");
    fs::write(config, invalid).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_heng"))
        .current_dir(tmp.path())
        .args(["status", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(!tmp.path().join("evals/heng/results").exists());
}

#[test]
fn classify_before_registration_does_not_run_commands_or_write_a_receipt() {
    let tmp = tempfile::tempdir().unwrap();
    let facts = tmp.path().join("facts.json");
    fs::write(&facts, r#"{"independent_use":false,"single_operation":true,"parent":"library","independent_test":true,"private_history":true}"#).unwrap();
    let args = ["classify", "--facts", facts.to_str().unwrap()];
    let out = heng(tmp.path(), &args, 0);
    assert_eq!(out["layer"], "atom");
    assert_eq!(out["visibility"], "private");
    let text = Command::new(env!("CARGO_BIN_EXE_heng"))
        .current_dir(tmp.path())
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains("最小颗粒 / 私有") && text.contains("不自动公开"));
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
}

#[test]
fn review_covers_current_sources_policy_and_facts_but_does_not_change_quality() {
    let tmp = demo();
    let root = tmp.path();
    let path = root.join("configs/heng.json");
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let write = |cfg: &Value| fs::write(&path, cfg.to_string()).unwrap();
    let classify = || heng(root, &["classify", "demo"], 0);
    cfg["tools"][0]["facts"]["redistribution_allowed"] = true.into();
    cfg["tools"][0]["facts"]["dependency_licenses_verified"] = true.into();
    write(&cfg);
    let requested = classify();
    assert_eq!(requested["visibility"], "pending");
    cfg["tools"][0]["facts"]["independent_review"] = true.into();
    write(&cfg);
    assert_eq!(
        classify()["missing"],
        serde_json::json!(["reviewed_sha256"])
    );
    cfg["tools"][0]["facts"]["reviewed_sha256"] = requested["evidence_sha256"].clone();
    write(&cfg);
    let approved = classify();
    assert_eq!(approved["visibility"], "public_candidate");
    assert_eq!(approved["publication_authorized"], false);
    assert_eq!(heng(root, &["classify"], 0)[0]["classification"], approved);
    let report = heng(root, &["exam", "demo"], 0);
    assert_eq!(report["verdict"], "limited");
    assert_eq!(report["classification"], approved);
    let status = heng(root, &["status"], 0);
    assert_eq!(status[0]["classification_current"], true);
    assert_eq!(status[0]["classification"], approved);

    let mut changed = cfg.clone();
    changed["tools"][0]["facts"]["private_rules"] = true.into();
    write(&changed);
    let status = heng(root, &["status"], 0);
    assert_eq!(status[0]["verdict"], "limited");
    assert_eq!(status[0]["classification_current"], false);
    assert_eq!(status[0]["classification"]["visibility"], "private");
    changed = cfg.clone();
    changed["standard_version"] = 2.into();
    write(&changed);
    assert_eq!(classify()["visibility"], "pending");
    write(&cfg);
    fs::write(root.join("examples/check.sh"), "exit 0\n").unwrap();
    let status = heng(root, &["status"], 1);
    assert_eq!(status[0]["classification_current"], false);
    assert_eq!(status[0]["classification"]["visibility"], "pending");
    assert_eq!(status[0]["verdict"], "unexamined");
    assert!(!classify()["conflicts"].as_array().unwrap().is_empty());
}

#[test]
fn old_registrations_and_receipts_are_read_but_never_assume_publicity() {
    let tmp = demo();
    let root = tmp.path();
    let path = root.join("configs/heng.json");
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let tool = cfg["tools"][0].as_object_mut().unwrap();
    tool.remove("facts");
    let owner = tool.remove("owner").unwrap();
    tool.insert("owner_thread".into(), owner);
    fs::write(path, cfg.to_string()).unwrap();
    let mut report = heng(root, &["exam", "demo"], 0);
    assert_eq!(report["classification"]["layer"], "insufficient_evidence");
    let path = root.join("evals/heng/results/demo.json");
    report.as_object_mut().unwrap().remove("classification");
    for old in [
        None,
        Some(serde_json::json!({"visibility":"public_candidate","policy_version":0})),
    ] {
        if let Some(c) = old {
            report["classification"] = c;
        }
        fs::write(&path, report.to_string()).unwrap();
        let row = &heng(root, &["status"], 0)[0];
        assert_eq!(row["classification_current"], false);
        assert_eq!(row["classification"]["visibility"], "pending");
        assert_eq!(row["verdict"], "limited");
    }
}

#[test]
fn batch_keeps_order_duplicates_and_unknowns() {
    let tmp = demo();
    let input = tmp.path().join("input.json");
    let args = ["classify", "--batch", input.to_str().unwrap()];
    fs::write(&input, r#"[{},{"private_history":true},{}]"#).unwrap();
    let rows = heng(tmp.path(), &args, 0);
    assert_eq!(rows.as_array().unwrap().len(), 3);
    assert_eq!(rows[0], rows[2]);
    assert_eq!(rows[0]["visibility"], "pending");
    assert_eq!(rows[1]["visibility"], "private");
    for invalid in ["[]", r#"[{},{"bad":false}]"#] {
        fs::write(&input, invalid).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_heng"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(result.stdout.is_empty());
    }
}

#[test]
fn acceptance_requires_engine_and_tool_and_never_runs_the_tool() {
    let tmp = demo();
    let r = heng(tmp.path(), &["accept", "demo"], 1);
    assert_eq!(r["accepted"], false);
    assert_eq!(r["improved"], false);
    assert_eq!(r["subjects"][0]["subject"], "@heng");
    assert_eq!(r["subjects"][1]["subject"], "demo");
    assert!(!tmp.path().join("evals/heng/results").exists());
}

#[test]
fn public_exam_is_not_a_private_exam() {
    let tmp = demo();
    let root = tmp.path();
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(heng(root, &["exam", "demo"], 0)["verdict"], "limited");
    let private = dir.path().to_str().unwrap();
    let status = heng(root, &["status", "--private", private], 0);
    assert_eq!(status[0]["verdict"], "limited");
    let result = heng(root, &["accept", "demo", "--private", private], 1);
    assert_eq!(result["subjects"][1]["quality"], "unverified");
}

#[test]
fn capture_requires_isolation_and_never_saves_a_receipt() {
    let tmp = demo();
    let out = Command::new(env!("CARGO_BIN_EXE_heng"))
        .current_dir(tmp.path())
        .args(["capture", "demo", "--rounds", "1"])
        .output()
        .unwrap();
    assert!(!tmp.path().join("evals/heng/results").exists());
    if out.status.code() == Some(2) {
        assert!(String::from_utf8_lossy(&out.stderr).contains("自动测量需要断网"));
        return;
    }
    assert!(out.status.success());
    let data: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(data["verdicts"][0], "limited");
    assert_eq!(data["layers"].as_array().unwrap().len(), 4);
    assert_eq!(data["calls"][0][0], 1);
    for layer in data["layers"].as_array().unwrap() {
        assert_eq!(layer["raw_us"][0], layer["p95_us"]);
        assert_eq!(layer["p50_us"], layer["p95_us"]);
    }
}

#[test]
fn engine_only_needs_evidence_but_no_registration_or_git() {
    let tmp = tempfile::tempdir().unwrap();
    let r = heng(tmp.path(), &["accept", "--engine-only"], 1);
    assert_eq!(r["scope"], "engine_only");
    assert_eq!(r["engine_accepted"], false);
    assert_eq!(r["subjects"].as_array().unwrap().len(), 1);
    assert_eq!(r["subjects"][0]["subject"], "@heng");
    assert!(r["subjects"][0]["candidate_sha256"].as_str().unwrap().len() == 64);
    for args in [vec!["demo"], vec!["--private", "."]] {
        let result = Command::new(env!("CARGO_BIN_EXE_heng"))
            .current_dir(tmp.path())
            .args(["accept", "--engine-only"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2));
    }
}
