//! 无输入输出副作用。所有比例均用 [0,1]，无分母时不报告估计。
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const TAIL: f64 = 0.05;

/// 按周期可承受损失反推单次差错率。分母无效时拒绝登记。
pub fn allowed_rate(period: f64, cases: u64, loss: f64) -> Option<f64> {
    let total = cases as f64 * loss;
    if !period.is_finite() || period <= 0. || !total.is_finite() || total <= 0. {
        return None;
    }
    Some((period / total).clamp(f64::MIN_POSITIVE, 1.0_f64.next_down()))
}

pub fn required(limit: f64) -> Option<usize> {
    (limit > 0. && limit < 1.).then(|| (TAIL.ln() / (-limit).ln_1p()).ceil() as usize)
}

/// 反解 P(X ≤ k | n,p) = .05。对数域递推避免大样本下从 P(0) 开始就下溢。
pub fn upper(k: usize, n: usize) -> Option<f64> {
    if n == 0 || k > n {
        return None;
    }
    if k == n {
        return Some(1.);
    }
    if k == 0 {
        return Some(-(TAIL.ln() / n as f64).exp_m1());
    }
    let (mut lo, mut hi) = (k as f64 / n as f64, 1.);
    for _ in 0..60 {
        let p = (lo + hi) / 2.;
        if p == hi || p == lo {
            break;
        }
        let odds = p.ln() - (-p).ln_1p();
        let mut term = n as f64 * (-p).ln_1p();
        let mut sum = term;
        for i in 1..=k {
            term += ((n - i + 1) as f64 / i as f64).ln() + odds;
            sum = sum.max(term) + (-(sum - term).abs()).exp().ln_1p();
        }
        if sum > TAIL.ln() {
            lo = p;
        } else {
            hi = p;
        }
    }
    Some(hi)
}

/// 每行一个对象。少于两个有效标注的对象没有可配对信息，连边际计数也不计。
fn nominal<'a>(rows: impl Iterator<Item = &'a Vec<Option<String>>>) -> Option<f64> {
    let mut totals = BTreeMap::new();
    let (mut observed, mut n) = (0., 0.);
    for row in rows {
        let mut counts = BTreeMap::new();
        let mut m = 0.;
        for label in row.iter().flatten() {
            *counts.entry(label).or_insert(0.) += 1.;
            m += 1.;
        }
        if m < 2. {
            continue;
        }
        n += m;
        for (label, count) in counts {
            *totals.entry(label).or_insert(0.) += count;
            observed += count * (m - count) / (m - 1.);
        }
    }
    let expected: f64 = totals.values().map(|c| c * (n - c)).sum();
    if expected > 0. {
        Some(1. - observed * (n - 1.) / expected)
    } else {
        None
    }
}

pub fn alpha(rows: &[Vec<Option<String>>]) -> Option<f64> {
    nominal(rows.iter())
}

/// 整行有放回抽样。双侧 95% 百分位区间的左端，退化抽样超过左尾时不出下限。
pub fn bootstrap_lower(rows: &[Vec<Option<String>>]) -> Option<f64> {
    alpha(rows)?;
    let rows: Vec<_> = rows
        .iter()
        .filter(|r| r.iter().flatten().count() >= 2)
        .collect();
    let mut seed = 0x48454e47_u64;
    let mut samples = Vec::new();
    for _ in 0..2000 {
        let draw = (0..rows.len()).map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            rows[(seed % rows.len() as u64) as usize]
        });
        if let Some(a) = nominal(draw) {
            samples.push(a);
        }
    }
    samples.sort_by(f64::total_cmp);
    let index = 49usize.checked_sub(2000 - samples.len())?;
    samples.get(index).copied()
}

/// 组内离差平方和除以合并自由度，允许各组重测次数不同。
pub fn minimum_gap(groups: &[Vec<f64>]) -> Option<f64> {
    let (mut ss, mut df) = (0., 0);
    for g in groups.iter().filter(|g| g.len() > 1) {
        let avg = g.iter().sum::<f64>() / g.len() as f64;
        ss += g.iter().map(|x| (x - avg).powi(2)).sum::<f64>();
        df += g.len() - 1;
    }
    (df > 0 && ss.is_finite()).then(|| 1.96 * (2. * (ss / df as f64)).sqrt())
}

#[derive(Clone, Default, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Costs {
    pub prevalence: Option<f64>,
    pub miss_cost: Option<f64>,
    pub false_cost: Option<f64>,
    pub current_miss: Option<f64>,
    pub current_false: Option<f64>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Loss {
    pub current: f64,
    pub allow_all: f64,
    pub block_all: f64,
    pub tool: f64,
}

impl Costs {
    pub fn valid(&self) -> bool {
        [self.prevalence, self.current_miss, self.current_false]
            .into_iter()
            .flatten()
            .all(|p| (0.0..=1.).contains(&p))
            && [self.miss_cost, self.false_cost]
                .into_iter()
                .flatten()
                .all(|x| x.is_finite() && x >= 0.)
    }

    pub fn parts(&self, miss_upper: Option<f64>, false_upper: Option<f64>) -> [Option<f64>; 2] {
        let miss = self
            .prevalence
            .zip(self.miss_cost)
            .zip(miss_upper)
            .map(|((p, c), u)| p * c * u);
        let false_alarm = self
            .prevalence
            .zip(self.false_cost)
            .zip(false_upper)
            .map(|((p, c), u)| (1. - p) * c * u);
        [miss, false_alarm]
    }

    pub fn compare(&self, miss_upper: Option<f64>, false_upper: Option<f64>) -> Option<Loss> {
        if !self.valid() {
            return None;
        }
        let allow_all = self.prevalence? * self.miss_cost?;
        let block_all = (1. - self.prevalence?) * self.false_cost?;
        let [miss, false_alarm] = self.parts(miss_upper, false_upper);
        Some(Loss {
            current: allow_all * self.current_miss? + block_all * self.current_false?,
            allow_all,
            block_all,
            tool: miss? + false_alarm?,
        })
    }
}
