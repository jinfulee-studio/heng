use super::*;
use crate::tests::{case, limits, runs, tool};
use judge::{accuracy, grade, mark, stability, Verdict, FAULTS};
use registry::{Expect, Kind};
use serde_json::json;

#[test]
fn known_misses_block_even_with_room_for_random_errors() {
    let mut t = tool();
    let bad = case("bad", Expect::Fail);
    let good = case("good", Expect::Pass);
    let mut known = vec![case("incident", Expect::Fail); 4];
    known[0].sampling = "picked".into();
    known[1].source = "synthetic".into();
    known[2].by = t.author.clone();
    known[3].against = "old".into();
    let mut marks: Vec<_> = (0..100)
        .flat_map(|_| [mark(&t, &good, &runs(0, "")), mark(&t, &bad, &runs(1, ""))])
        .collect();
    marks.push(mark(&t, &bad, &runs(0, "")));
    assert_eq!(
        accuracy(&t, &limits(), "current", &marks).0.passed,
        Some(true)
    );
    for c in &known {
        marks.push(mark(&t, c, &runs(0, "")));
        let g = accuracy(&t, &limits(), "current", &marks).0;
        assert_eq!(g.reasons, ["已知题答错：incident"]);
        assert_eq!(g.metrics["miss"]["total"], 101);
        assert_eq!(g.metrics["miss"]["errors"], 1);
        marks.pop();
    }
    t.author = "unknown".into();
    let g = accuracy(&t, &limits(), "current", &marks).0;
    assert!(g.reasons.contains(&"已知题答错：bad".into()));
    assert_eq!(g.metrics["miss"]["total"], 0);
}

#[test]
fn number_requires_strict_improvement_and_required_words() {
    let mut t = tool();
    t.kind = Kind::Number;
    let valid = case("n", Expect::Number(2.));
    let probes = FAULTS.map(|f| case(f, Expect::Unknown));
    let mut marks: Vec<_> = probes.iter().map(|c| mark(&t, c, &runs(2, ""))).collect();
    marks.extend((0..59).map(|_| mark(&t, &valid, &runs(0, "2"))));
    let check =
        |t: &registry::Tool, marks: &[judge::Mark]| grade(t, &limits(), "current", marks, vec![]);
    let upper = stats::upper(0, 59).unwrap();
    for (current, passed) in [
        (None, None),
        (Some(upper), Some(false)),
        (Some(upper.next_up()), Some(true)),
    ] {
        t.costs.current_miss = current;
        let g = check(&t, &marks);
        assert_eq!(g.benefit.passed, passed);
        assert_eq!(
            g.verdict(),
            if passed == Some(true) {
                Verdict::Pass
            } else {
                Verdict::Limited
            }
        );
    }
    let mut c = valid.clone();
    c.must_contain.push("单位".into());
    c.sampling = "picked".into();
    marks.push(mark(&t, &c, &runs(0, "2")));
    let g = check(&t, &marks);
    assert_eq!(g.accuracy.reasons, ["已知题答错：n"]);
    assert_eq!(g.verdict(), Verdict::Limited);
    marks.pop();
    let mut c = c.clone();
    c.sampling = "random".into();
    marks.push(mark(&t, &c, &runs(0, "2")));
    assert_eq!(
        check(&t, &marks).accuracy.metrics["numbers"]["out_of_tolerance"]["errors"],
        1
    );
}

#[test]
fn execution_uses_only_current_independent_unknown_probes() {
    let mut t = tool();
    let mut probes = FAULTS.map(|f| case(f, Expect::Unknown));
    let check = |t: &registry::Tool, cases: &[registry::Case]| {
        let marks: Vec<_> = cases
            .iter()
            .map(|c| {
                mark(
                    t,
                    c,
                    &runs(if c.expect == Expect::Unknown { 2 } else { 0 }, ""),
                )
            })
            .collect();
        grade(t, &limits(), "current", &marks, vec![]).verdict()
    };
    for i in 0..4 {
        probes[i].by = t.author.clone();
        assert_eq!(check(&t, &probes), Verdict::Unexamined);
        probes[i].by = "unknown".into();
        probes[i].against = "stale".into();
        assert_eq!(check(&t, &probes), Verdict::Unexamined);
        probes[i].against = "current".into();
        probes[i].by = "reviewer".into();
    }
    t.author = " UNKNOWN ".into();
    assert_eq!(check(&t, &probes), Verdict::Unexamined);
    t.author = "writer".into();
    for expect in [Expect::Pass, Expect::Fail] {
        probes[0].expect = expect;
        assert_eq!(check(&t, &probes), Verdict::Unexamined);
    }
}

#[test]
fn author_normalized_for_both_gates() {
    let mut t = tool();
    t.author = "  TÖÖL ".into();
    let mut c = case("empty", Expect::Pass);
    c.by = " tööl\t".into();
    let g = accuracy(&t, &limits(), "current", &[mark(&t, &c, &runs(0, ""))]).0;
    assert_eq!(g.metrics["false_alarm"]["total"], 0);
    c.expect = Expect::Unknown;
    let g = grade(
        &t,
        &limits(),
        "current",
        &[mark(&t, &c, &runs(0, ""))],
        vec![],
    );
    assert!(g.execution.reasons.contains(&"缺量不到考题 empty".into()));
    assert_eq!(g.verdict(), Verdict::Unexamined);
}

#[test]
fn excluded_splits_use_absolute_plus_relative_tolerance() {
    let mut t = tool();
    t.kind = Kind::Number;
    t.tolerance = 0.5;
    let mut whole = case("base", Expect::Number(100.));
    whole.source = "synthetic".into();
    let mut split = case("part", Expect::Number(100.));
    split.split_of = Some(whole.id.clone());
    split.sampling = "picked".into();
    for (out, changed) in [
        ("100.5", false),
        ("100.50000009", false),
        ("100.5000002", true),
        ("nan", true),
    ] {
        let g = accuracy(
            &t,
            &limits(),
            "current",
            &[
                mark(&t, &whole, &runs(0, "100")),
                mark(&t, &split, &runs(0, out)),
            ],
        )
        .0;
        assert_eq!(
            g.reasons.contains(&"part 拆分后报数改变".into()),
            changed,
            "{out}"
        );
    }
}

#[test]
fn alpha_uses_four_outcomes_and_ignores_probes() {
    let mut t = tool();
    t.deterministic = false;
    let c = case("answer", Expect::Pass);
    let probe = case("empty", Expect::Unknown);
    let mut marks = vec![mark(&t, &c, &runs(0, "")), mark(&t, &probe, &runs(2, ""))];
    let g = stability(&t, "current", &marks);
    assert!(g.metrics["alpha"].is_null());
    assert_ne!(g.passed, Some(true));
    let mut raw = runs(1, "");
    raw[1].code = Ok(2);
    raw[2].code = Err("超时".into());
    marks.push(mark(&t, &c, &raw));
    // 3+1+1+1，观察分歧 3，随机分歧 24/5。
    assert_eq!(
        stability(&t, "current", &marks).metrics["alpha"],
        json!(0.375)
    );
    t.kind = Kind::Number;
    let num = case("n", Expect::Number(2.));
    let mut numbers = runs(0, "2");
    numbers[1].stdout = b"3".to_vec();
    assert_eq!(
        stability(&t, "current", &[mark(&t, &num, &numbers)]).passed,
        Some(true)
    );
}

#[test]
fn wrong_unknown_limits_even_when_execution_ignores_it() {
    for kind in [Kind::Judge, Kind::Number] {
        let mut t = tool();
        t.kind = kind;
        let probes = FAULTS.map(|f| case(f, Expect::Unknown));
        let mut own = case("crash", Expect::Unknown);
        own.id = "own".into();
        own.by = t.author.clone();
        let mut stale = case("crash", Expect::Unknown);
        stale.id = "stale".into();
        stale.against = "old".into();
        let good = case("good", Expect::Pass);
        let bad = case("bad", Expect::Fail);
        let number = case("n", Expect::Number(2.));
        let mut marks: Vec<_> = probes.iter().map(|c| mark(&t, c, &runs(2, ""))).collect();
        for _ in 0..100 {
            if t.kind == Kind::Number {
                marks.push(mark(&t, &number, &runs(0, "2")));
            } else {
                marks.push(mark(&t, &good, &runs(0, "")));
                marks.push(mark(&t, &bad, &runs(1, "")));
            }
        }
        let check = |marks: &[judge::Mark]| grade(&t, &limits(), "current", marks, vec![]);
        assert_eq!(check(&marks).verdict(), Verdict::Pass);
        for c in [&own, &stale] {
            marks.push(mark(&t, c, &runs(0, "2")));
            let g = check(&marks);
            assert_eq!(g.verdict(), Verdict::Limited);
            assert_eq!(g.accuracy.reasons, ["已知题答错：crash"]);
            marks.pop();
        }
    }
}

#[test]
fn unisolated_perfect_exam_is_limited() {
    let t = tool();
    let good = case("good", Expect::Pass);
    let bad = case("bad", Expect::Fail);
    let probes = FAULTS.map(|f| case(f, Expect::Unknown));
    let mut marks: Vec<_> = probes.iter().map(|c| mark(&t, c, &runs(2, ""))).collect();
    for _ in 0..59 {
        marks.push(mark(&t, &good, &runs(0, "")));
        marks.push(mark(&t, &bad, &runs(1, "")));
    }
    let gates = grade(&t, &limits(), "current", &marks, vec![]);
    assert_eq!(gates.verdict(), Verdict::Pass);
    let version = Version {
        tool_id: t.id,
        source_sha256: "current".into(),
        exam_sha256: "exam".into(),
        registration_sha256: "policy".into(),
        standard_version: 1,
    };
    let receipt = Receipt::new(version, gates, false, None, None).unwrap();
    assert_eq!(receipt.verdict, Verdict::Limited);
    assert_eq!(receipt.gates.execution.reasons, ["没隔离，工具看得到考题"]);
    assert_eq!(receipt.gates.verdict(), receipt.verdict);
}

#[test]
fn alpha_requires_rate_eligible_cases() {
    let mut t = tool();
    t.deterministic = false;
    let mut cases = vec![case("answer", Expect::Pass); 5];
    cases[0].source = "synthetic".into();
    cases[1].sampling = "picked".into();
    cases[2].by = t.author.clone();
    cases[3].against = "old".into();
    cases[4].by = " Unknown ".into();
    let mut marks: Vec<_> = cases
        .iter()
        .cycle()
        .take(20)
        .enumerate()
        .map(|(i, c)| mark(&t, c, &runs((i % 2) as i32, "")))
        .collect();
    let check = |m: &[judge::Mark]| grade(&t, &limits(), "current", m, vec![]).stability;
    let g = check(&marks);
    assert_eq!(g.passed, None, "{g:?}");
    assert!(g.metrics["alpha"].is_null() && g.metrics["lower"].is_null());
    assert!(g.reasons.iter().any(|s| s.contains("没证明")));
    let valid = case("valid", Expect::Pass);
    let mut raw = runs(0, "");
    raw[1].code = Ok(1);
    marks.push(mark(&t, &valid, &raw));
    assert_eq!(check(&marks).metrics, check(&marks[20..]).metrics);
    t.kind = Kind::Number;
    let mut n = case("number", Expect::Number(2.));
    n.source = "synthetic".into();
    let g = grade(
        &t,
        &limits(),
        "current",
        &[mark(&t, &n, &runs(0, "2"))],
        vec![],
    );
    assert_eq!(g.stability.passed, None);
    assert!(g.stability.metrics["minimum_gap"].is_null());
    assert!(g.stability.reasons.iter().any(|s| s.contains("没证明")));
}

#[test]
fn unknown_identity_cannot_supply_probes() {
    for (author, by) in [
        ("writer", " Unknown "),
        (" UNKNOWN ", "other"),
        ("unknown", "unknown"),
    ] {
        let mut t = tool();
        t.author = author.into();
        let mut probes = FAULTS.map(|f| case(f, Expect::Unknown));
        probes[0].by = by.into();
        let marks: Vec<_> = probes.iter().map(|c| mark(&t, c, &runs(2, ""))).collect();
        let g = grade(&t, &limits(), "current", &marks, vec![]);
        assert_eq!(g.verdict(), Verdict::Unexamined);
        assert!(g.execution.reasons.contains(&"缺量不到考题 empty".into()));
    }
}

#[test]
fn private_faults_absent_from_coverage_and_reasons() {
    let t = tool();
    let mut public = case("public", Expect::Fail);
    public.sampling = "picked".into();
    let mut marks = vec![mark(&t, &public, &runs(0, ""))];
    let mut hidden = ["empty", "crash", "unreadable"].map(|f| case(f, Expect::Fail));
    for c in &mut hidden {
        c.sampling = "picked".into();
        let mut m = mark(&t, c, &runs(0, ""));
        m.private = true;
        marks.push(m);
    }
    let g = accuracy(&t, &limits(), "current", &marks).0;
    assert_eq!(g.metrics["covered"], json!(["public"]));
    assert_eq!(g.metrics["missed"], json!(["public"]));
    assert_eq!(
        g.reasons
            .iter()
            .filter(|s| s.contains("已知题答错"))
            .collect::<Vec<_>>(),
        ["已知题答错：public", "私有已知题答错"]
    );
}

#[test]
fn numeric_retests_share_rate_samples_but_determinism_checks_all() {
    let mut t = tool();
    t.kind = Kind::Number;
    t.deterministic = false;
    let valid = case("valid", Expect::Number(2.));
    let mut excluded = vec![valid.clone(); 5];
    excluded[0].sampling = "picked".into();
    excluded[1].source = "synthetic".into();
    excluded[2].against = "old".into();
    excluded[3].by = t.author.clone();
    excluded[4].by = "unknown".into();
    let mut noisy = runs(0, "2");
    noisy[1].stdout = b"9".to_vec();
    let mut marks = vec![mark(&t, &valid, &runs(0, "2"))];
    marks.extend(excluded.iter().map(|c| mark(&t, c, &noisy)));
    let g = grade(&t, &limits(), "current", &marks, vec![]);
    assert_eq!(
        g.accuracy.metrics["numbers"]["out_of_tolerance"]["total"],
        1
    );
    assert_eq!(g.stability.metrics["minimum_gap"], 0.);
    t.deterministic = true;
    assert_eq!(stability(&t, "current", &marks).passed, Some(false));
}

fn legacy_script(name: &str, body: &str, interpreter: &str) -> Vec<runner::LegacyIssue> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(name), body).unwrap();
    let mut t = tool();
    t.sources = vec![name.into()];
    t.legacy_inputs = t.sources.clone();
    t.legacy_test = Some(vec![interpreter.into(), name.into()]);
    runner::legacy(dir.path(), &t, None)
}

#[test]
fn unsupported_shebang_never_uses_extension_or_shell() {
    for header in [
        "#!/bin/php",
        "#!/usr/bin/env lua",
        "#!/usr/bin/env -S python3",
    ] {
        assert_eq!(
            legacy_script("tool.sh", header, "sh"),
            [runner::LegacyIssue::NotReplaceable],
            "{header}"
        );
    }
    assert_eq!(
        legacy_script("tool.txt", "", "sh"),
        [runner::LegacyIssue::NotReplaceable]
    );
}

#[test]
fn shebang_overrides_extension() {
    assert_eq!(
        legacy_script("tool.sh", "#!/usr/bin/env python3\n", "python3"),
        [runner::LegacyIssue::AcceptedFake(0)]
    );
}

#[test]
fn cjs_without_shebang_uses_node() {
    assert_eq!(
        legacy_script("tool.cjs", "process.exit(0)", "node"),
        [runner::LegacyIssue::AcceptedFake(0)]
    );
}

#[test]
fn supported_interpreters_and_plain_extensions() {
    for (interpreter, names, extensions) in [
        ("sh", &["sh", "bash", "dash"][..], &["sh", "bash"][..]),
        ("python3", &["python", "python3.12"][..], &["py"][..]),
        ("node", &["node", "nodejs"][..], &["js", "mjs", "cjs"][..]),
    ] {
        for name in names {
            for prefix in ["#!/usr/bin/", "#!/usr/bin/env "] {
                let header = format!("{prefix}{name}\n");
                assert_eq!(
                    legacy_script("tool", &header, interpreter),
                    [runner::LegacyIssue::AcceptedFake(0)],
                    "{header}"
                );
            }
        }
        for ext in extensions {
            assert_eq!(
                legacy_script(&format!("tool.{ext}"), "\n", interpreter),
                [runner::LegacyIssue::AcceptedFake(0)],
                "{ext}"
            );
        }
    }
}
