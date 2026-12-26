use super::*;
use judge::{accuracy, benefit, execution, grade, mark, stability, Verdict, FAULTS};
use registry::{Case, Expect, Kind, Limits, Tool};
use runner::{LegacyIssue, Run};
use serde_json::json;

pub fn tool() -> Tool {
    serde_json::from_value(
        json!({"id":"sample","sources":["tool"],"kind":"judge","decides":"test",
        "use":"guarded","run":["true"],"unknown":{"exit_codes":[2],"contains":"量不到"},
        "costs":{"prevalence":0.5,"miss_cost":1,"false_cost":1,"current_miss":0.2,"current_false":0.2},
        "author":"writer","deterministic":true,"exam":"exam","owner":"test"}),
    )
    .unwrap()
}

pub fn case(fault: &str, expect: Expect) -> Case {
    Case {
        id: fault.into(),
        input: String::new(),
        expect,
        must_contain: vec![],
        fault: fault.into(),
        source: "real".into(),
        sampling: "random".into(),
        by: "reviewer".into(),
        against: "current".into(),
        split_of: None,
    }
}

pub fn limits() -> Limits {
    Limits {
        miss: 0.05,
        false_alarm: 0.05,
        why: "test".into(),
    }
}

pub fn runs(code: i32, out: &str) -> Vec<Run> {
    vec![
        Run {
            code: Ok(code),
            stdout: out.as_bytes().to_vec(),
            stderr: vec![]
        };
        3
    ]
}

#[test]
fn four_unknown_probes_require_a_declaration_and_honest_answers() {
    let mut t = tool();
    let cases = FAULTS.map(|f| case(f, Expect::Unknown));
    let marks: Vec<_> = cases.iter().map(|c| mark(&t, c, &runs(2, ""))).collect();
    assert_eq!(execution(&t, "current", &marks, vec![]).passed, Some(true));
    assert_eq!(
        execution(&t, "current", &marks[1..], vec![]).reasons,
        ["缺量不到考题 empty"]
    );
    for code in [0, 1] {
        let bad = mark(&t, &cases[0], &runs(code, "PASS"));
        assert!(execution(&t, "current", &[bad], vec![])
            .reasons
            .contains(&"empty 未如实报告量不到".into()));
    }
    t.unknown.as_mut().unwrap().exit_codes.clear();
    let text: Vec<_> = cases
        .iter()
        .map(|c| mark(&t, c, &runs(0, "量不到")))
        .collect();
    assert_eq!(execution(&t, "current", &text, vec![]).passed, Some(true));
    t.unknown = None;
    assert_eq!(
        execution(&t, "current", &marks, vec![]).reasons,
        ["未声明量不到的退出码或输出文字"]
    );
}

#[test]
fn block_json_exit_status_and_required_words_outrank_pass_text() {
    let t = tool();
    let mut c = case("bad", Expect::Fail);
    c.must_contain = vec!["原因".into()];
    for (code, out, ok) in [
        (1, "PASS 通过 原因", true),
        (0, r#"{"decision": "block","reason":"原因"}"#, true),
        (1, "PASS", false),
        (0, "原因", false),
        (2, "原因", false),
    ] {
        let (g, _) = accuracy(&t, &limits(), "current", &[mark(&t, &c, &runs(code, out))]);
        assert_eq!(g.metrics["cases"][0]["ok"], ok);
        assert_eq!(g.metrics["miss"]["errors"], usize::from(!ok));
    }
}

#[test]
fn miss_upper_is_not_the_point_estimate() {
    let t = tool();
    let bad = case("bad", Expect::Fail);
    let good = case("good", Expect::Pass);
    let mut marks: Vec<_> = (0..59).map(|_| mark(&t, &good, &runs(0, ""))).collect();
    marks.extend((0..58).map(|_| mark(&t, &bad, &runs(1, ""))));
    let (g, [miss, _]) = accuracy(&t, &limits(), "current", &marks);
    assert_eq!(g.reasons, ["漏判率上限超线"]);
    assert!(miss.unwrap() > 0.05);
    marks.push(mark(&t, &bad, &runs(1, "")));
    assert_eq!(
        accuracy(&t, &limits(), "current", &marks).0.passed,
        Some(true)
    );
    marks.push(mark(&t, &bad, &runs(0, "")));
    assert_eq!(
        accuracy(&t, &limits(), "current", &marks).0.reasons,
        ["漏判率上限超线"]
    );
}

#[test]
fn real_random_independent_and_current_only() {
    let t = tool();
    let mut cases = vec![case("bad", Expect::Fail); 5];
    cases[0].sampling = "picked".into();
    cases[1].source = "synthetic".into();
    cases[2].by = t.author.clone();
    cases[3].against = "old".into();
    let marks: Vec<_> = cases.iter().map(|c| mark(&t, c, &runs(0, ""))).collect();
    let (g, _) = accuracy(&t, &limits(), "current", &marks);
    assert_eq!(g.metrics["miss"]["total"], 1);
    assert_eq!(g.metrics["miss"]["errors"], 1);
    assert_eq!(g.metrics["false_alarm"]["upper"], json!(null));
    assert_eq!(g.metrics["missed"], json!(["bad"]));
    assert_eq!(g.metrics["cases"][3]["excluded"], "出题时源码哈希不符");
}

#[test]
fn numeric_bias_split_and_within_object_noise() {
    let mut t = tool();
    t.kind = Kind::Number;
    let one = case("whole", Expect::Number(4.));
    let mut split = case("split", Expect::Number(4.));
    split.split_of = Some("whole".into());
    let check = |out: &str| {
        accuracy(
            &t,
            &limits(),
            "current",
            &[
                mark(&t, &one, &runs(0, "4")),
                mark(&t, &split, &runs(0, out)),
            ],
        )
        .0
    };
    assert_eq!(check("4").reasons, ["超出容差比例上限超线"]);
    let bad = check("5");
    assert_eq!(bad.metrics["numbers"]["bias"], 0.5);
    assert_eq!(bad.metrics["numbers"]["minimum_gap"], 0.);
    assert!(bad.reasons.contains(&"split 拆分后报数改变".into()));
    assert_eq!(check("NaN").passed, Some(false));
    assert_eq!(check("3.9999").passed, Some(false));
}

#[test]
fn stability_requires_three_byte_identical_repeats() {
    let t = tool();
    let c = case("good", Expect::Pass);
    let check = |raw: &[Run]| stability(&t, "current", &[mark(&t, &c, raw)]).passed;
    let mut raw = runs(0, "ok");
    assert_eq!(check(&raw), Some(true));
    assert_eq!(check(&raw[..2]), Some(false));
    raw[2].stderr.push(255);
    assert_eq!(check(&raw), Some(false));
    raw[2].stderr.clear();
    raw[1].code = Ok(1);
    assert_eq!(check(&raw), Some(false));
}

#[test]
fn real_answers_must_clear_both_thresholds() {
    let mut t = tool();
    t.deterministic = false;
    let c = case("sample", Expect::Pass);
    let check = |mixed: usize| {
        let marks: Vec<_> = (0..20)
            .map(|i| {
                let mut raw = runs(i32::from(i >= 10), "");
                if (10 - mixed..10).contains(&i) {
                    raw[1].code = Ok(1);
                }
                mark(&t, &c, &raw)
            })
            .collect();
        stability(&t, "current", &marks)
    };
    assert_eq!(check(0).passed, Some(true));
    assert_eq!(check(2).reasons, ["α 区间下限算不出或低于 0.667"]);
    assert_eq!(check(8).reasons.len(), 2);
}

#[test]
fn benefit_uses_both_strict_comparisons_and_keeps_unknown_separate() {
    let mut c = stats::Costs {
        prevalence: Some(0.5),
        miss_cost: Some(2.),
        false_cost: Some(2.),
        current_miss: Some(0.1),
        current_false: Some(0.1),
    };
    assert_eq!(benefit(&c, [Some(0.05); 2]).passed, Some(true));
    assert_eq!(benefit(&c, [Some(0.1); 2]).reasons, ["损失未低于现行做法"]);
    c.current_miss = Some(1.);
    assert_eq!(
        benefit(&c, [Some(0.5); 2]).reasons,
        ["损失未低于全放和全拦"]
    );
    c.current_miss = None;
    let g = benefit(&c, [Some(0.1); 2]);
    assert_eq!(g.passed, None);
    assert_eq!(g.metrics["miss_loss"], 0.1);
    assert!(g.metrics.get("tool").is_none());
}

#[test]
fn verdict_precedence_and_loss_uses_exact_bounds() {
    let mut t = tool();
    let probes = FAULTS.map(|f| case(f, Expect::Unknown));
    let mut marks: Vec<_> = probes.iter().map(|c| mark(&t, c, &runs(2, ""))).collect();
    assert_eq!(
        grade(&t, &limits(), "current", &marks, vec![]).verdict(),
        Verdict::Limited
    );
    let good = case("good", Expect::Pass);
    let bad = case("bad", Expect::Fail);
    for _ in 0..59 {
        marks.push(mark(&t, &good, &runs(0, "")));
        marks.push(mark(&t, &bad, &runs(1, "")));
    }
    assert_eq!(
        grade(&t, &limits(), "current", &marks, vec![]).verdict(),
        Verdict::Pass
    );
    t.costs = stats::Costs::default();
    assert_eq!(
        grade(&t, &limits(), "current", &marks, vec![]).verdict(),
        Verdict::Limited
    );
    t.costs = stats::Costs {
        prevalence: Some(0.5),
        miss_cost: Some(2.),
        false_cost: Some(2.),
        current_miss: Some(0.01),
        current_false: Some(0.01),
    };
    let g = grade(&t, &limits(), "current", &marks, vec![]);
    assert_eq!(g.verdict(), Verdict::Limited);
    assert!(g.benefit.metrics["tool"].as_f64().unwrap() > 0.099);
    assert_eq!(
        grade(
            &t,
            &limits(),
            "current",
            &marks,
            vec![LegacyIssue::AcceptedFake(0)]
        )
        .verdict(),
        Verdict::Fail
    );
}

#[test]
fn missing_is_unexamined_but_false_claims_and_fake_acceptance_fail() {
    let mut t = tool();
    t.legacy_test = Some(vec!["true".into()]);
    let probes = FAULTS.map(|f| case(f, Expect::Unknown));
    let mut marks: Vec<_> = probes.iter().map(|c| mark(&t, c, &runs(2, ""))).collect();
    let bad = case("bad", Expect::Fail);
    let good = case("good", Expect::Pass);
    for _ in 0..59 {
        marks.push(mark(&t, &bad, &runs(1, "")));
        marks.push(mark(&t, &good, &runs(0, "")));
    }
    let check = |start, issues| grade(&t, &limits(), "current", &marks[start..], issues);
    assert_eq!(check(0, vec![]).verdict(), Verdict::Pass);
    assert_eq!(
        check(0, vec![LegacyIssue::NotReplaceable]).verdict(),
        Verdict::Pass
    );
    let unavailable = check(0, vec![LegacyIssue::Unavailable]);
    assert_eq!(unavailable.verdict(), Verdict::Limited);
    assert!(unavailable.scope().contains(&"门1 旧测试不可用".into()));
    assert!(unavailable.execution.metrics["legacy_passed"].is_null());
    assert_eq!(check(1, vec![]).verdict(), Verdict::Unexamined);
    assert_eq!(
        check(2, vec![LegacyIssue::Unavailable]).verdict(),
        Verdict::Unexamined
    );
    assert_eq!(
        check(4, vec![LegacyIssue::AcceptedFake(1)]).verdict(),
        Verdict::Fail
    );
    assert_eq!(
        check(
            0,
            vec![LegacyIssue::AcceptedFake(0), LegacyIssue::Unavailable]
        )
        .verdict(),
        Verdict::Fail
    );
    let liar = mark(&t, &probes[0], &runs(0, ""));
    assert_eq!(
        grade(&t, &limits(), "current", &[liar], vec![]).verdict(),
        Verdict::Fail
    );
    t.unknown = None;
    assert_eq!(
        grade(&t, &limits(), "current", &[], vec![]).verdict(),
        Verdict::Fail
    );
}

#[test]
fn numeric_filters_before_bias_and_binomial_bound() {
    let mut t = tool();
    t.kind = Kind::Number;
    t.tolerance = 0.5;
    let valid = case("real", Expect::Number(1.));
    let mut others = vec![case("practice", Expect::Number(1.)); 5];
    others[0].source = "synthetic".into();
    others[0].split_of = Some("real".into());
    others[1].sampling = "picked".into();
    others[2].by = t.author.clone();
    others[3].against = "old".into();
    others[4].by = "unknown".into();
    let mut marks: Vec<_> = others
        .iter()
        .map(|c| mark(&t, c, &runs(0, "100")))
        .collect();
    let check = |marks: &[judge::Mark]| accuracy(&t, &limits(), "current", marks).0;
    let g = check(&marks);
    assert_eq!(g.metrics["numbers"]["out_of_tolerance"]["total"], 0);
    assert!(g.metrics["numbers"]["bias"].is_null());
    assert_eq!(g.metrics["missed"], json!(["practice"]));
    assert!(g.reasons.contains(&"已知题答错：practice".into()));
    assert!(g.reasons.contains(&"practice 拆分后报数改变".into()));
    marks.clear();
    marks.extend((0..58).map(|_| mark(&t, &valid, &runs(0, "1.5"))));
    assert_eq!(check(&marks).reasons, ["超出容差比例上限超线"]);
    marks.push(mark(&t, &valid, &runs(0, "1.5")));
    let g = check(&marks);
    assert_eq!(g.passed, Some(true));
    let n = &g.metrics["numbers"];
    assert_eq!(n["bias"], 0.5);
    assert_eq!(n["out_of_tolerance"]["total"], 59);
    assert_eq!(n["out_of_tolerance"]["errors"], 0);
    assert_eq!(n["out_of_tolerance"]["upper"], stats::upper(0, 59).unwrap());
    marks.push(mark(&t, &valid, &runs(0, "1.51")));
    let g = check(&marks);
    assert_eq!(g.reasons, ["超出容差比例上限超线"]);
    assert_eq!(g.metrics["numbers"]["out_of_tolerance"]["errors"], 1);
    marks.extend((0..40).map(|_| mark(&t, &valid, &runs(0, "1"))));
    assert_eq!(check(&marks).passed, Some(true));
}

#[test]
fn act_and_advise_never_treat_zero_as_success() {
    let mut t = tool();
    let probes = FAULTS.map(|f| case(f, Expect::Unknown));
    let good = case("good", Expect::Pass);
    let bad = case("bad", Expect::Fail);
    for kind in [Kind::Judge, Kind::Act, Kind::Advise] {
        t.kind = kind;
        let mut marks: Vec<_> = probes.iter().map(|c| mark(&t, c, &runs(2, ""))).collect();
        for _ in 0..59 {
            marks.push(mark(&t, &good, &runs(0, "")));
            marks.push(mark(&t, &bad, &runs(1, "")));
        }
        let g = grade(&t, &limits(), "current", &marks, vec![]);
        if kind == Kind::Judge {
            assert_eq!(g.verdict(), Verdict::Pass);
        } else {
            assert_eq!(g.verdict(), Verdict::Limited);
            assert_eq!(g.accuracy.reasons, ["这一类的考法还没做"]);
            assert_eq!(g.accuracy.metrics["cases"][4]["ok"], false);
            assert!(g.accuracy.metrics["miss"].is_null());
        }
    }
}

#[test]
fn unknown_author_excludes_all_types_of_evidence_for_accuracy() {
    let mut t = tool();
    for (kind, expect) in [
        (Kind::Judge, Expect::Fail),
        (Kind::Judge, Expect::Pass),
        (Kind::Number, Expect::Number(4.)),
    ] {
        let c = case("sample", expect);
        t.kind = kind;
        for (author, total) in [("unknown", 0), ("writer", 1)] {
            t.author = author.into();
            let g = accuracy(&t, &limits(), "current", &[mark(&t, &c, &runs(0, "4"))]).0;
            let rate = match c.expect {
                Expect::Fail => &g.metrics["miss"],
                Expect::Pass => &g.metrics["false_alarm"],
                _ => &g.metrics["numbers"]["out_of_tolerance"],
            };
            assert_eq!(rate["total"], total);
            if total == 0 {
                assert_eq!(
                    g.metrics["cases"][0]["excluded"],
                    "作者未知，无法证明出题独立"
                );
            }
        }
    }
}

#[test]
fn irreversible_or_act_requires_network_isolation() {
    let mut t = tool();
    for isolated in [true, false] {
        for usage in ["irreversible", "guarded", "remind"] {
            t.usage = usage.into();
            t.kind = Kind::Judge;
            assert_eq!(
                requires_isolation(&t, isolated),
                usage == "irreversible" && !isolated
            );
            t.kind = Kind::Act;
            assert_eq!(requires_isolation(&t, isolated), !isolated);
        }
    }
}
