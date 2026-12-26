use super::*;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Default, Serialize)]
struct Rate {
    errors: usize,
    total: usize,
    upper: Option<f64>,
    limit: f64,
    needed_if_zero: Option<usize>,
}

impl Rate {
    fn finish(&mut self, limit: f64, label: &str, reasons: &mut Vec<String>) {
        self.limit = limit;
        self.needed_if_zero = stats::required(limit);
        self.upper = stats::upper(self.errors, self.total);
        match self.upper {
            None => reasons.push(format!("{label}没有合格样本")),
            Some(u) if u > limit => reasons.push(format!("{label}上限超线")),
            _ => (),
        }
    }
}

const UNKNOWN_AUTHOR: &str = "作者未知，无法证明出题独立";
pub const UNSUPPORTED: &str = "这一类的考法还没做";

pub(super) enum Sample {
    Good,
    Bad,
    Number,
}

pub(super) fn sample(t: &Tool, c: &Case, sha: &str) -> Result<Sample, &'static str> {
    let sample = match c.expect {
        Expect::Unknown => return Err("量不到探针"),
        Expect::Pass => Sample::Good,
        Expect::Fail => Sample::Bad,
        Expect::Number(_) => Sample::Number,
    };
    if matches!(t.kind, Kind::Act | Kind::Advise) {
        return Err(UNSUPPORTED);
    }
    if t.author.trim().eq_ignore_ascii_case("unknown") {
        return Err(UNKNOWN_AUTHOR);
    }
    if c.source != "real" || c.sampling != "random" {
        return Err("非真实随机样本");
    }
    if !independent(t, c) {
        return Err("非独立出题");
    }
    if c.against != sha {
        return Err("出题时源码哈希不符");
    }
    Ok(sample)
}

#[derive(Serialize)]
struct Thresholds {
    source: &'static str,
    miss: f64,
    false_alarm: f64,
    capped: Vec<&'static str>,
}

impl Thresholds {
    fn new(t: &Tool, base: &Limits) -> Self {
        let mut line = Self {
            source: "uses",
            miss: base.miss,
            false_alarm: base.false_alarm,
            capped: vec![],
        };
        if let Some(budget) = &t.loss_budget {
            let [miss, false_alarm] = budget.rates().expect("登记时已核实损失预算");
            line.source = "loss_budget";
            for (name, target, value) in [
                ("miss", &mut line.miss, miss),
                ("false_alarm", &mut line.false_alarm, false_alarm),
            ] {
                if value > *target {
                    line.capped.push(name);
                } else {
                    *target = value;
                }
            }
        }
        line
    }
}

fn numeric(marks: &[&Mark], rate: &Rate, reasons: &mut Vec<String>) -> Value {
    let mut groups = vec![];
    let mut bias = vec![];

    for m in marks {
        if let Expect::Number(target) = m.case.expect {
            if !m.numbers.is_empty() {
                let mean = m.numbers.iter().sum::<f64>() / m.numbers.len() as f64;
                bias.push(mean - target);
                groups.push(m.numbers.clone());
            }
        }
    }
    let gap = stats::minimum_gap(&groups);
    if gap.is_none() {
        reasons.push("没有有效重测".into());
    }
    // 单条私题的偏差或波动可能泄露原数值，只公开合并后的计数、比例和判定。
    if marks.iter().any(|m| m.private) {
        return json!({"out_of_tolerance":rate});
    }
    let avg = (!bias.is_empty()).then(|| bias.iter().sum::<f64>() / bias.len() as f64);
    json!({"bias":avg,"minimum_gap":gap,"out_of_tolerance":rate})
}

fn check_splits(marks: &[Mark], tolerance: f64, reasons: &mut Vec<String>) {
    let values: BTreeMap<_, _> = marks
        .iter()
        .filter(|m| !m.numbers.is_empty())
        .map(|m| {
            (
                &m.case.id,
                m.numbers.iter().sum::<f64>() / m.numbers.len() as f64,
            )
        })
        .collect();
    for m in marks {
        if let Some(parent) = &m.case.split_of {
            let unchanged = values
                .get(parent)
                .zip(values.get(&m.case.id))
                .is_some_and(|(a, b)| (a - b).abs() <= tolerance + 1e-9 * a.abs().max(b.abs()));
            if !unchanged {
                reasons.push(format!("{} 拆分后报数改变", m.label()));
            }
        }
    }
}

#[derive(Default)]
struct Samples<'a> {
    miss: Rate,
    false_alarm: Rate,
    numbers: Vec<&'a Mark<'a>>,
    covered: BTreeSet<&'a str>,
    missed: BTreeSet<&'a str>,
    cases: Vec<Value>,
    reasons: Vec<String>,
}

impl<'a> Samples<'a> {
    fn record(&mut self, t: &Tool, sha: &str, m: &'a Mark) {
        let c = m.case;
        let sample = sample(t, c, sha);
        if !m.private {
            self.covered.insert(&c.fault);
            if !m.ok() {
                self.missed.insert(&c.fault);
            }
            self.cases.push(
                json!({"id":c.id,"expect":c.expect,"got":m.got.as_ref().ok(),
                "ok":m.ok(),"errors":m.errors,"excluded":sample.as_ref().err()}),
            );
        }
        let rate = match sample {
            Err(_) => {
                if !m.ok() && matches!(t.kind, Kind::Judge | Kind::Number) {
                    self.reasons.push(if m.private {
                        "私有已知题答错".into()
                    } else {
                        format!("已知题答错：{}", c.fault)
                    });
                }
                return;
            }
            Ok(Sample::Bad) => &mut self.miss,
            Ok(Sample::Good) => &mut self.false_alarm,
            Ok(Sample::Number) => {
                self.numbers.push(m);
                &mut self.miss
            }
        };
        rate.total += 1;
        let incomplete = matches!(c.expect, Expect::Number(_)) && m.numbers.len() != 3;
        rate.errors += usize::from(!m.ok() || incomplete);
    }
}

pub fn accuracy(t: &Tool, limits: &Limits, sha: &str, marks: &[Mark]) -> (Gate, [Option<f64>; 2]) {
    let mut samples = Samples::default();
    for m in marks {
        samples.record(t, sha, m);
    }
    let lines = Thresholds::new(t, limits);
    let mut reasons = samples.reasons;
    let mut metrics = json!({"limits":lines, "covered":samples.covered,
        "missed":samples.missed,"cases":samples.cases});
    let rates = match t.kind {
        Kind::Judge => {
            samples.miss.finish(lines.miss, "漏判率", &mut reasons);
            samples
                .false_alarm
                .finish(lines.false_alarm, "错判率", &mut reasons);
            metrics["miss"] = json!(samples.miss);
            metrics["false_alarm"] = json!(samples.false_alarm);
            [samples.miss.upper, samples.false_alarm.upper]
        }
        Kind::Number => {
            samples
                .miss
                .finish(lines.miss, "超出容差比例", &mut reasons);
            check_splits(marks, t.tolerance, &mut reasons);
            metrics["numbers"] = numeric(&samples.numbers, &samples.miss, &mut reasons);
            [samples.miss.upper, None]
        }
        Kind::Act | Kind::Advise => {
            reasons.push(UNSUPPORTED.into());
            [None, None]
        }
    };
    let mut gate = Gate::new(reasons, metrics);
    if !lines.capped.is_empty() {
        gate.notes.push(format!(
            "{} 按起步线，放宽须调整用途标准",
            lines.capped.join("、")
        ));
    }
    if t.author.trim().eq_ignore_ascii_case("unknown") {
        gate.notes.push(UNKNOWN_AUTHOR.into());
    }
    (gate, rates)
}
