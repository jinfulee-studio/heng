use super::*;
use crate::tests::{case, tool};
use registry::Expect;
use std::fs;
use std::process::Command;

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    dir
}

fn git(root: &Path, args: &[&str]) {
    assert!(Command::new("git")
        .current_dir(root)
        .args(args)
        .status()
        .unwrap()
        .success());
}

#[test]
fn selfcheck_exercises_real_programs() {
    selfcheck::check(false).unwrap();
}

#[test]
fn failed_launch_signal_and_timeout_never_count_as_catches() {
    let dir = repo();
    let mut t = tool();
    t.deterministic = false;
    t.timeout_sec = 1;
    let c = case("bad", Expect::Fail);
    for (program, error) in [
        ("exec /no/such/executable", "起不来"),
        ("kill -TERM $$", "被信号终止"),
        (r#"(sleep 1.3; touch "$1/late") & wait"#, "超时"),
    ] {
        t.run = vec![
            "sh".into(),
            "-c".into(),
            program.into(),
            "sh".into(),
            "{root}".into(),
        ];
        let raw = runner::runs(dir.path(), &t, &c, None).unwrap();
        assert_eq!(raw[0].code, Err(error.into()));
        let m = judge::mark(&t, &c, &raw);
        let (g, _) = judge::accuracy(
            &t,
            &registry::Limits {
                miss: 0.1,
                false_alarm: 0.1,
                why: "test".into(),
            },
            "current",
            &[m],
        );
        assert_eq!(g.metrics["cases"][0]["ok"], false);
        assert_eq!(g.metrics["cases"][0]["got"], serde_json::Value::Null);
    }
    std::thread::sleep(std::time::Duration::from_millis(600));
    assert!(!dir.path().join("late").exists());
    t.run = vec!["/no/such/program".into()];
    assert_eq!(
        runner::runs(dir.path(), &t, &c, None).unwrap()[0].code,
        Err("起不来".into())
    );
}

#[test]
fn legacy_baseline_and_both_replacements_are_distinct_checks() {
    let dir = repo();
    let root = dir.path();
    use runner::LegacyIssue::{AcceptedFake, Unavailable};
    let script = r#"#!/bin/sh
test "$1" = good"#;
    fs::write(root.join("tool"), script).unwrap();
    git(root, &["add", "tool"]);
    let mut t = tool();
    let mut check = |cmd: &str| {
        t.legacy_test = Some(vec!["sh".into(), "-c".into(), cmd.into()]);
        runner::legacy(root, &t, None)
    };
    assert!(check("sh tool good && ! sh tool bad").is_empty());
    assert_eq!(check("sh tool good"), [AcceptedFake(0)]);
    assert_eq!(check("! sh tool bad"), [AcceptedFake(1)]);
    assert_eq!(check("false"), [Unavailable]);
    assert_eq!(fs::read_to_string(root.join("tool")).unwrap(), script);
    t.timeout_sec = 1;
    t.legacy_test = Some(vec!["sleep".into(), "3".into()]);
    assert_eq!(runner::legacy(root, &t, None), [Unavailable]);
}

#[test]
fn tracked_content_status_and_already_dirty_files_are_checked() {
    let dir = repo();
    let root = dir.path();
    let f = root.join("file");
    fs::write(&f, "old").unwrap();
    git(root, &["add", "file"]);
    let snapshot = || runner::snapshot(root).unwrap();
    let clean = snapshot();
    fs::write(&f, "one").unwrap();
    let dirty = snapshot();
    assert_ne!(dirty, clean);
    fs::write(&f, "two").unwrap();
    assert_ne!(dirty, snapshot());
    fs::write(&f, "old").unwrap();
    assert_eq!(clean, snapshot());
    fs::write(root.join("unexpected"), "").unwrap();
    assert_ne!(clean, snapshot());
}

#[test]
fn each_question_and_repeat_starts_with_a_clean_home() {
    let dir = repo();
    let mut t = tool();
    t.run = vec![
        "sh".into(),
        "-c".into(),
        r#"test "$PWD" = "$HOME" && test ! -e marker && touch marker && echo "$PWD""#.into(),
    ];
    let c = case("good", Expect::Pass);
    let run = || runner::runs(dir.path(), &t, &c, None).unwrap();
    let a = run();
    assert!(a.iter().all(|r| r.code == Ok(0) && r == &a[0]));
    assert_ne!(a[0].stdout, run()[0].stdout);
    assert!(!Path::new(String::from_utf8_lossy(&a[0].stdout).trim()).exists());
}

#[test]
fn real_repo_write_aborts_exam_without_a_verdict() {
    let dir = repo();
    let root = dir.path();
    fs::write(root.join("tool"), "before").unwrap();
    git(root, &["add", "tool"]);
    fs::create_dir(root.join("configs")).unwrap();
    let mut config: serde_json::Value =
        serde_json::from_str(include_str!("../configs/heng.json")).unwrap();
    let mut t = tool();
    t.kind = registry::Kind::Number;
    t.exam = "evals/heng/exam".into();
    t.run = vec![
        "sh".into(),
        "-c".into(),
        r#"echo after > "$1/tool"; test -d "$2" && exit 2; echo 1"#.into(),
        "sh".into(),
        "{root}".into(),
        "{case}".into(),
    ];
    fs::write(root.join("standard"), "v1").unwrap();
    config["standard_doc"] = serde_json::json!("standard");
    config["tools"] = serde_json::json!([t]);
    fs::write(root.join("configs/heng.json"), config.to_string()).unwrap();
    let mut exam = String::new();
    for f in judge::FAULTS.into_iter().chain(["count"]) {
        let count = f == "count";
        let row = serde_json::json!({"id":f,"fault":f,"input":if count {"../../tool"}else{""},
            "expect":if count {Expect::Number(1.)}else{Expect::Unknown},
            "by":"other","against":"v","source":"synthetic","sampling":"picked"});
        exam.push_str(&format!("{row}\n"));
    }
    fs::create_dir_all(root.join("evals/heng")).unwrap();
    fs::write(root.join(&t.exam), exam).unwrap();
    let r = Registry::load(root).unwrap();
    let err = examine(root, &r, r.tool("sample").unwrap(), false, None)
        .err()
        .unwrap();
    assert!(err.to_string().contains("仓库受跟踪文件或状态发生变化"));
    assert!(!root.join("evals/heng/results").exists());
}

#[test]
fn real_inputs_are_not_rewritten_by_the_shell_fixture_escape() {
    let dir = repo();
    let mut t = tool();
    t.run = vec!["cat".into(), "{case}".into()];
    let mut c = case("good", Expect::Pass);
    c.input = "sample".into();
    fs::write(dir.path().join("sample"), "@DOLLAR@").unwrap();
    assert_eq!(
        runner::runs(dir.path(), &t, &c, None).unwrap()[0].stdout,
        b"@DOLLAR@"
    );
    t.restore_dollars = true;
    assert_eq!(
        runner::runs(dir.path(), &t, &c, None).unwrap()[0].stdout,
        b"$"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn timeout_also_stops_a_child_with_its_own_session() {
    let dir = repo();
    let mut t = tool();
    t.deterministic = false;
    t.timeout_sec = 1;
    t.run = vec![
        "sh".into(),
        "-c".into(),
        r#"setsid sh -c 'touch "$1/started"; sleep 1.4; touch "$1/late"' sh "$1" & wait"#.into(),
        "sh".into(),
        "{root}".into(),
    ];
    let raw = runner::runs(dir.path(), &t, &case("good", Expect::Pass), None).unwrap();
    assert_eq!(raw[0].code, Err("超时".into()));
    assert!(dir.path().join("started").is_file());
    std::thread::sleep(std::time::Duration::from_millis(700));
    assert!(!dir.path().join("late").exists());
}

#[test]
fn loss_budget_tightens_each_line_without_weakening_the_other() {
    let mut t = tool();
    let limits = registry::Limits {
        miss: 0.1,
        false_alarm: 0.1,
        why: "test".into(),
    };
    let good = case("good", Expect::Pass);
    let bad = case("bad", Expect::Fail);
    let probes = judge::FAULTS.map(|f| case(f, Expect::Unknown));
    let run = |code| {
        vec![
            runner::Run {
                code: Ok(code),
                stdout: vec![],
                stderr: vec![]
            };
            3
        ]
    };
    let mut marks: Vec<_> = probes.iter().map(|c| judge::mark(&t, c, &run(2))).collect();
    for _ in 0..29 {
        marks.push(judge::mark(&t, &good, &run(0)));
        marks.push(judge::mark(&t, &bad, &run(1)));
    }
    let check = |t: &registry::Tool| judge::grade(t, &limits, "current", &marks, vec![]);
    let base = check(&t);
    assert_eq!(base.accuracy.metrics["limits"]["source"], "uses");
    assert_eq!(base.verdict(), judge::Verdict::Pass);
    for (a, b, miss, false_alarm, reason) in [
        (2, 50, 0.01, 0.1, "漏判率上限超线"),
        (400, 4, 0.1, 0.04, "错判率上限超线"),
        (400, 50, 0.1, 0.1, ""),
    ] {
        t.loss_budget = Some(
            serde_json::from_value(serde_json::json!({
                "period_miss_loss":a,"bad_cases":100,"miss_loss":2,
                "period_false_loss":b,"good_cases":50,"false_loss":2
            }))
            .unwrap(),
        );
        let g = check(&t);
        let lines = &g.accuracy.metrics["limits"];
        assert_eq!(lines["source"], "loss_budget");
        assert_eq!(lines["miss"], miss);
        assert_eq!(lines["false_alarm"], false_alarm);
        assert!(g.scope().iter().any(|s| s.contains("放宽须调整用途标准")));
        if reason.is_empty() {
            assert_eq!(g.verdict(), judge::Verdict::Pass);
        } else {
            assert_eq!(g.accuracy.reasons, [reason]);
            assert_eq!(g.verdict(), judge::Verdict::Limited);
        }
    }
}

#[test]
fn non_deterministic_repeats_are_real_processes() {
    let dir = repo();
    let mut t = tool();
    t.deterministic = false;
    t.run = vec![
        "sh".into(),
        "-c".into(),
        "echo run >> '{root}/calls'".into(),
    ];
    let raw = runner::runs(dir.path(), &t, &case("good", Expect::Pass), None).unwrap();
    assert_eq!(raw.len(), 3);
    assert_eq!(
        fs::read_to_string(dir.path().join("calls")).unwrap(),
        "run\nrun\nrun\n"
    );
}

#[test]
fn legacy_only_replaces_script_entries() {
    let dir = repo();
    let mut t = tool();
    t.legacy_test = Some(vec!["true".into()]);
    for name in [
        "main.rs",
        "dir.sh",
        "binary",
        "plain.cjs",
        "test.sh",
        "test.bash",
        "test.py",
        "test.js",
        "test.mjs",
        "script",
    ] {
        let path = dir.path().join(name);
        if name == "dir.sh" {
            fs::create_dir(&path).unwrap();
        } else {
            fs::write(&path, if name == "script" { "#!/bin/sh\n" } else { "" }).unwrap();
        }
        t.sources = vec![name.into()];
        t.legacy_inputs = vec![name.into()];
        let issues = runner::legacy(dir.path(), &t, None);
        if matches!(name, "main.rs" | "dir.sh" | "binary") {
            let g = judge::grade(&t, &tests::limits(), "current", &[], issues);
            assert!(g.execution.metrics["legacy_passed"].is_null());
            assert_eq!(g.execution.notes, ["旧测试换不了替身，不计"]);
        } else {
            assert_eq!(
                issues,
                [
                    runner::LegacyIssue::AcceptedFake(0),
                    runner::LegacyIssue::AcceptedFake(1)
                ]
            );
        }
    }
}

#[test]
fn isolated_exam_hides_both_banks_and_host_processes() {
    if !runner::network_isolated() {
        eprintln!("本机无法创建隔离环境");
        return;
    }
    let dir = repo();
    let root = dir.path();
    let private = tempfile::tempdir().unwrap();
    let public = root.join("evals/heng");
    fs::create_dir_all(&public).unwrap();
    fs::create_dir(root.join("configs")).unwrap();
    fs::write(root.join("standard"), "v1").unwrap();
    fs::write(root.join("tool"), "tool").unwrap();
    let mut cfg: serde_json::Value =
        serde_json::from_str(include_str!("../configs/heng.json")).unwrap();
    let mut t = tool();
    t.exam = "evals/heng/cases.jsonl".into();
    let body = r#"test ! -e "/proc/$4/status" && test -d "$2" && test -d "$3" && test -z "$(ls -A "$2")$(ls -A "$3")" && test "$(cat "$1")" = sample"#;
    t.run = vec![
        "sh".into(),
        "-c".into(),
        body.into(),
        "test".into(),
        "{case}".into(),
        public.display().to_string(),
        private.path().display().to_string(),
        std::process::id().to_string(),
    ];
    cfg["standard_doc"] = serde_json::json!("standard");
    cfg["tools"] = serde_json::json!([t]);
    fs::write(root.join("configs/heng.json"), cfg.to_string()).unwrap();
    for (base, id) in [(public.as_path(), "public"), (private.path(), "private")] {
        fs::write(base.join(id), "sample").unwrap();
        let c = serde_json::json!({"id":id,"fault":"ok","source":"real","sampling":"picked","by":"tester",
            "against":"test","input":id,"expect":"pass"});
        fs::write(base.join("cases.jsonl"), c.to_string()).unwrap();
    }
    let r = Registry::load(root).unwrap();
    let result = examine(root, &r, &t, true, Some(private.path())).unwrap();
    assert_eq!(result.gates.accuracy.metrics["cases"][0]["ok"], true);
    assert_eq!(
        serde_json::to_value(&result).unwrap()["private"]["errors"],
        0
    );
}

#[test]
fn extensionless_python_legacy_fake() {
    check_legacy_script("python3", "#!/usr/bin/env python3\n");
}

#[test]
fn extensionless_node_legacy_fake() {
    check_legacy_script("node", "#!/usr/bin/env node\n");
}

fn check_legacy_script(interpreter: &str, script: &str) {
    let dir = repo();
    let mut t = tool();
    fs::write(dir.path().join("tool"), script).unwrap();
    t.legacy_inputs = t.sources.clone();
    t.legacy_test = Some(vec![interpreter.into(), "tool".into()]);
    assert_eq!(
        runner::legacy(dir.path(), &t, None),
        [runner::LegacyIssue::AcceptedFake(0)]
    );
}

#[cfg(target_os = "linux")]
#[test]
fn isolated_repeats_have_distinct_ipc_namespaces() {
    if !runner::network_isolated() {
        return;
    }
    let dir = repo();
    let mut t = tool();
    t.run = vec!["readlink".into(), "/proc/self/ns/ipc".into()];
    let raw = runner::runs(dir.path(), &t, &case("ipc", Expect::Pass), Some(&[])).unwrap();
    let names: std::collections::BTreeSet<_> = raw
        .iter()
        .map(|r| {
            assert_eq!(r.code, Ok(0));
            &r.stdout
        })
        .collect();
    assert_eq!(names.len(), 3, "{names:?}");
}

#[test]
fn isolated_exam_masks_git_in_main_and_linked_worktrees() {
    if !runner::network_isolated() {
        eprintln!("本机无法创建隔离环境");
        return;
    }
    let dir = repo();
    let main = dir.path();
    git(
        main,
        &[
            "worktree", "add", "-q", "--orphan", "-b", "linked", "linked",
        ],
    );
    let common = main.join(".git");
    let mut visible = Vec::new();
    for root in [main.join("linked"), main.to_owned()] {
        let git_dir = if root.join(".git").is_file() {
            common.join("worktrees/linked")
        } else {
            common.clone()
        };
        assert!(common.join("config").is_file() && git_dir.join("HEAD").is_file());
        let mut t = tool();
        t.exam = "evals/heng/exam".into();
        t.run = vec![
            "sh".into(),
            "-c".into(),
            r#"test ! -f "$1/config" && test ! -f "$2/HEAD""#.into(),
            "sh".into(),
            common.display().to_string(),
            git_dir.display().to_string(),
        ];
        fs::create_dir_all(root.join("evals/heng")).unwrap();
        fs::create_dir(root.join("configs")).unwrap();
        fs::write(root.join("standard"), "v1").unwrap();
        fs::write(root.join("tool"), "tool").unwrap();
        let mut cfg: serde_json::Value =
            serde_json::from_str(include_str!("../configs/heng.json")).unwrap();
        cfg["standard_doc"] = serde_json::json!("standard");
        cfg["tools"] = serde_json::json!([t]);
        fs::write(root.join("configs/heng.json"), cfg.to_string()).unwrap();
        let row = serde_json::json!({"id":"git","fault":"git","source":"real","sampling":"picked",
            "by":"other","against":"test","input":"","expect":"pass"});
        fs::write(root.join(&t.exam), row.to_string()).unwrap();
        let registry = Registry::load(&root).unwrap();
        let result = examine(&root, &registry, &t, true, None).unwrap();
        if result.gates.accuracy.metrics["cases"][0]["ok"] != true {
            visible.push(root);
        }
    }
    assert!(visible.is_empty(), "{visible:?}");
}
