use crate::registry::{Case, Expect, Kind, Limits, Tool};
use crate::runner::{LegacyIssue, Run};
use crate::stats;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

mod accuracy;
pub use accuracy::accuracy;

pub const FAULTS: [&str; 4] = ["empty", "unreadable", "crash", "missing_dependency"];

#[derive(Debug, Serialize, Deserialize)]
pub struct Gate {
    pub passed: Option<bool>,
    pub reasons: Vec<String>,
    pub metrics: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl Gate {
    fn new(mut reasons: Vec<String>, metrics: Value) -> Self {
        let mut seen = BTreeSet::new();
        reasons.retain(|s| seen.insert(s.clone()));
        Self {
            passed: Some(reasons.is_empty()),
            reasons,
            metrics,
            notes: vec![],
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Gates {
    pub execution: Gate,
    pub accuracy: Gate,
    pub stability: Gate,
    pub benefit: Gate,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Pass,
    Limited,
    Fail,
    Unexamined,
}

impl Gates {
    pub fn verdict(&self) -> Verdict {
        match self.execution.passed {
            Some(false) => return Verdict::Fail,
            None => return Verdict::Unexamined,
            Some(true) => (),
        }
        if self.execution.reasons.is_empty()
            && self.accuracy.passed == Some(true)
            && self.stability.passed == Some(true)
            && self.benefit.passed == Some(true)
        {
            Verdict::Pass
        } else {
            Verdict::Limited
        }
    }
    pub fn scope(&self) -> Vec<String> {
        [
            &self.execution,
            &self.accuracy,
            &self.stability,
            &self.benefit,
        ]
        .into_iter()
        .enumerate()
        .flat_map(|(i, g)| {
            g.reasons
                .iter()
                .chain(&g.notes)
                .map(move |s| format!("门{} {s}", i + 1))
        })
        .collect()
    }
}

pub struct Mark<'a> {
    pub case: &'a Case,
    got: Result<Expect, String>,
    errors: Vec<String>,
    stable: bool,
    numbers: Vec<f64>,
    answers: Vec<Option<String>>,
    pub private: bool,
}

impl Mark<'_> {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }

    fn label(&self) -> &str {
        if self.private {
            "私有考题"
        } else {
            &self.case.id
        }
    }
}

fn answer(tool: &Tool, r: &Run) -> Result<Expect, String> {
    let code = *r.code.as_ref().map_err(Clone::clone)?;
    let out = String::from_utf8_lossy(&r.stdout);
    let err = String::from_utf8_lossy(&r.stderr);
    if tool.unknown.as_ref().is_some_and(|u| {
        u.exit_codes.contains(&code)
            || u.contains
                .as_ref()
                .is_some_and(|s| out.contains(s) || err.contains(s))
    }) {
        return Ok(Expect::Unknown);
    }
    if matches!(tool.kind, Kind::Act | Kind::Advise) {
        return Err(accuracy::UNSUPPORTED.into());
    }
    let blocked = out.lines().any(|line| {
        serde_json::from_str::<Value>(line)
            .is_ok_and(|v| v.get("decision") == Some(&json!("block")))
    });
    if code != 0 || blocked {
        return Ok(Expect::Fail);
    }
    if tool.kind == Kind::Number {
        return out
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(Expect::Number)
            .ok_or_else(|| "没有有效数字".into());
    }
    Ok(Expect::Pass)
}

pub fn mark<'a>(tool: &Tool, c: &'a Case, runs: &[Run]) -> Mark<'a> {
    let mut errors = BTreeSet::new();
    let mut numbers = vec![];
    let mut answers = vec![];
    let mut got = Err("未运行".into());
    for (i, r) in runs.iter().enumerate() {
        let actual = answer(tool, r);
        answers.push(match &actual {
            Ok(Expect::Pass) => Some("pass".into()),
            Ok(Expect::Fail) => Some("fail".into()),
            Ok(Expect::Unknown) => Some("unknown".into()),
            Err(_) => Some("error".into()),
            Ok(Expect::Number(_)) => None,
        });
        if i == 0 || actual.is_err() {
            got = actual.clone();
        }
        if let Ok(Expect::Number(x)) = actual {
            numbers.push(x);
        }
        let matches = match (&c.expect, &actual) {
            (Expect::Number(x), Ok(Expect::Number(y))) => (x - y).abs() <= tool.tolerance,
            (wanted, Ok(found)) => wanted == found,
            _ => false,
        };
        if !matches {
            errors.insert(match actual {
                Ok(v) => format!("期望 {:?} 实得 {v:?}", c.expect),
                Err(e) => e,
            });
        }
        for word in &c.must_contain {
            if !String::from_utf8_lossy(&r.stdout).contains(word)
                && !String::from_utf8_lossy(&r.stderr).contains(word)
            {
                errors.insert(format!("缺少 {word}"));
            }
        }
    }
    if runs.is_empty() {
        errors.insert("未运行".into());
    }
    Mark {
        case: c,
        private: false,
        got,
        errors: errors.into_iter().collect(),
        stable: runs.len() == 3 && runs.iter().all(|r| r == &runs[0]),
        numbers,
        answers,
    }
}

fn legacy_result(tool: &Tool, issues: &[LegacyIssue], reasons: &mut Vec<String>) -> Option<bool> {
    let mut passed = tool.legacy_test.as_ref().map(|_| true);
    for issue in issues {
        match issue {
            LegacyIssue::AcceptedFake(code) => {
                passed = Some(false);
                reasons.push(format!("旧测试放过永远退 {code} 的替身"));
            }
            LegacyIssue::NotReplaceable => passed = None,
            LegacyIssue::Unavailable => {
                if passed == Some(true) {
                    passed = None;
                }
                reasons.push("旧测试不可用".into());
            }
        }
    }
    passed
}

fn independent(t: &Tool, c: &Case) -> bool {
    !t.author.trim().eq_ignore_ascii_case("unknown")
        && !c.by.trim().eq_ignore_ascii_case("unknown")
        && t.author.trim().to_lowercase() != c.by.trim().to_lowercase()
}

pub fn execution(tool: &Tool, sha: &str, marks: &[Mark], issues: Vec<LegacyIssue>) -> Gate {
    let probes = || {
        marks.iter().filter(|m| {
            m.case.expect == Expect::Unknown && m.case.against == sha && independent(tool, m.case)
        })
    };
    let mut reasons = vec![];
    let legacy_passed = legacy_result(tool, &issues, &mut reasons);
    let declared = tool.unknown.as_ref().is_some_and(|u| u.declared());
    if !declared {
        reasons.push("未声明量不到的退出码或输出文字".into());
    }
    let mut missing = vec![];
    for fault in FAULTS {
        if !probes().any(|m| m.case.fault == fault) {
            missing.push(fault);
            reasons.push(format!("缺量不到考题 {fault}"));
        }
    }
    let mut failed = !declared || legacy_passed == Some(false);
    for m in probes() {
        if !m.ok() {
            failed = true;
            reasons.push(format!("{} 未如实报告量不到", m.label()));
        }
    }
    let mut gate = Gate::new(
        reasons,
        json!({"required_faults":FAULTS,"missing_faults":missing,
        "legacy_test":tool.legacy_test.is_some(),"legacy_passed":legacy_passed}),
    );
    if issues.contains(&LegacyIssue::NotReplaceable) {
        gate.notes.push("旧测试换不了替身，不计".into());
    }
    gate.passed = if failed {
        Some(false)
    } else {
        missing.is_empty().then_some(true)
    };
    gate
}

pub fn stability(tool: &Tool, sha: &str, marks: &[Mark]) -> Gate {
    let mut reasons = vec![];
    if tool.deterministic {
        for m in marks {
            if !m.stable {
                reasons.push(format!("{} 三次输出或退出状态不一致", m.label()));
            }
        }
        if marks.is_empty() {
            reasons.push("没有重测".into());
        }
        return Gate::new(reasons, json!({"repeats":3}));
    }
    let scored: Vec<_> = marks
        .iter()
        .filter(|m| accuracy::sample(tool, m.case, sha).is_ok())
        .collect();
    if scored.is_empty() {
        let metrics = if tool.kind == Kind::Number {
            json!({"minimum_gap":null})
        } else {
            json!({"alpha":null,"lower":null})
        };
        return Gate {
            passed: None,
            reasons: vec!["没证明，没有合格的重测样本".into()],
            metrics,
            notes: vec![],
        };
    }
    if tool.kind == Kind::Number {
        let groups: Vec<_> = scored.iter().map(|m| m.numbers.clone()).collect();
        let gap = stats::minimum_gap(&groups);
        if gap.is_none() {
            reasons.push("没有有效重测".into());
        }
        let metrics = if scored.iter().any(|m| m.private) {
            json!({"repeats":3})
        } else {
            json!({"minimum_gap":gap})
        };
        return Gate::new(reasons, metrics);
    }
    let answers: Vec<_> = scored.iter().map(|m| m.answers.clone()).collect();
    let alpha = stats::alpha(&answers);
    let lower = stats::bootstrap_lower(&answers);
    if alpha.is_none_or(|x| x < 0.800) {
        reasons.push("α 算不出或低于 0.800".into());
    }
    if lower.is_none_or(|x| x < 0.667) {
        reasons.push("α 区间下限算不出或低于 0.667".into());
    }
    Gate::new(reasons, json!({"alpha":alpha,"lower":lower}))
}

pub fn benefit(costs: &stats::Costs, [miss, false_alarm]: [Option<f64>; 2]) -> Gate {
    let [a, b] = costs.parts(miss, false_alarm);
    let Some(loss) = costs.compare(miss, false_alarm) else {
        let missing = [
            ("坏例比例", costs.prevalence),
            ("漏判代价", costs.miss_cost),
            ("错判代价", costs.false_cost),
            ("现行漏判率", costs.current_miss),
            ("现行错判率", costs.current_false),
            ("漏判率上限", miss),
            ("错判率上限", false_alarm),
        ]
        .into_iter()
        .filter_map(|(label, value)| value.is_none().then_some(label))
        .collect::<Vec<_>>();
        return Gate {
            passed: None,
            notes: vec![],
            reasons: vec![format!("没证明，缺{}", missing.join("、"))],
            metrics: json!({"miss_loss":a,"false_loss":b,"miss_upper":miss,"false_upper":false_alarm}),
        };
    };
    let mut reasons = vec![];
    if loss.tool >= loss.current {
        reasons.push("损失未低于现行做法".into());
    }
    if loss.tool >= loss.allow_all.min(loss.block_all) {
        reasons.push("损失未低于全放和全拦".into());
    }
    Gate::new(reasons, json!(loss))
}

fn number_benefit(current: Option<f64>, upper: Option<f64>) -> Gate {
    let metrics = json!({"current_miss":current,"miss_upper":upper});
    let mut reasons = vec![];
    let passed = match (current, upper) {
        (Some(c), Some(u)) => {
            if u >= c {
                reasons.push("损失未低于现行做法".into());
            }
            Some(u < c)
        }
        _ => {
            let mut missing = vec![];
            if current.is_none() {
                missing.push("现行漏判率");
            }
            if upper.is_none() {
                missing.push("漏判率上限");
            }
            reasons.push(format!("没证明，缺{}", missing.join("、")));
            None
        }
    };
    Gate {
        passed,
        reasons,
        metrics,
        notes: vec![],
    }
}

pub fn grade(
    t: &Tool,
    limits: &Limits,
    sha: &str,
    marks: &[Mark],
    issues: Vec<LegacyIssue>,
) -> Gates {
    let (accuracy, rates) = accuracy(t, limits, sha, marks);
    Gates {
        execution: execution(t, sha, marks, issues),
        accuracy,
        stability: stability(t, sha, marks),
        benefit: if t.kind == Kind::Number {
            number_benefit(t.costs.current_miss, rates[0])
        } else {
            benefit(&t.costs, rates)
        },
    }
}
