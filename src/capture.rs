//! Only aggregate elapsed time and counts. Never store arguments, outputs or questions.
use crate::{
    acceptance, examine, receipt,
    registry::{Kind, Registry},
    selfcheck,
};
use anyhow::{ensure, Result};
use serde_json::json;
use std::{
    cell::Cell,
    path::Path,
    time::{Duration, Instant},
};

pub(super) type Totals = [(Duration, u64); 3];
thread_local! {static ACTIVE: Cell<Option<Totals>> = const { Cell::new(None) };}

pub(super) fn worker<F: FnOnce() -> Result<()>>(f: F) -> impl FnOnce() -> Result<Option<Totals>> {
    let enabled = ACTIVE.with(|v| v.get().is_some());
    move || {
        ACTIVE.with(|v| v.set(enabled.then(Totals::default)));
        let result = f();
        let totals = ACTIVE.with(Cell::take);
        result.map(|_| totals)
    }
}

pub(super) fn collect(child: Option<Totals>) {
    if let Some(child) = child {
        ACTIVE.with(|v| {
            if let Some(mut t) = v.get() {
                for ((us, n), (elapsed, count)) in t.iter_mut().zip(child) {
                    *us += elapsed;
                    *n += count;
                }
                v.set(Some(t));
            }
        });
    }
}

pub(super) struct Span(usize, Instant);
pub(super) fn span(i: usize) -> Option<Span> {
    ACTIVE.with(|v| v.get().map(|_| Span(i, Instant::now())))
}
impl Drop for Span {
    fn drop(&mut self) {
        ACTIVE.with(|v| {
            if let Some(mut t) = v.get() {
                t[self.0].0 += self.1.elapsed();
                t[self.0].1 += 1;
                v.set(Some(t));
            }
        });
    }
}

pub(super) fn run(
    root: &Path,
    r: &Registry,
    id: Option<&str>,
    rounds: u16,
    isolated: bool,
) -> Result<u8> {
    ensure!(isolated, "自动测量需要断网");
    let engine = acceptance::engine_digest()?;
    let tool = id.map(|name| r.tool(name)).transpose()?;
    let (digest, expected) = if let Some(t) = tool {
        ensure!(
            matches!(t.kind, Kind::Judge | Kind::Number) && t.usage != "irreversible",
            "只支持可逆的判断或计数工具"
        );
        let status = receipt::status(root, r, t, None)?;
        (
            acceptance::tool_digest(&engine, &status, None)?,
            Some(status.classification.evidence_sha256),
        )
    } else {
        (engine, None)
    };
    let mut times: [Vec<u128>; 4] = Default::default();
    let mut counts = vec![];
    let mut verdicts = vec![];
    for _ in 0..rounds {
        ACTIVE.with(|v| v.set(Some(Totals::default())));
        let start = Instant::now();
        let result = selfcheck::check(true).and_then(|_| {
            if let Some(t) = tool {
                ACTIVE.with(|v| v.set(Some(Totals::default())));
                let exam = examine(root, r, t, true, None)?;
                ensure!(
                    Some(&exam.classification.evidence_sha256) == expected.as_ref(),
                    "取证期间版本变化"
                );
                Ok(exam.verdict)
            } else {
                Ok(crate::judge::Verdict::Pass)
            }
        });
        let elapsed = start.elapsed();
        let totals = ACTIVE.with(Cell::take).unwrap();
        verdicts.push(result?);
        ensure!(
            totals.iter().all(|(d, n)| *n > 0 && d.as_micros() > 0),
            "缺分层计时"
        );
        times[0].push(elapsed.as_micros());
        counts.push(totals.map(|(_, n)| n));
        for (i, (duration, _)) in totals.into_iter().enumerate() {
            times[i + 1].push(duration.as_micros());
        }
    }
    let layers = ["global", "module", "component", "atom"]
        .into_iter()
        .zip(times)
        .map(|(layer, raw)| {
            let mut sorted = raw.clone();
            sorted.sort_unstable();
            let rank = |p: usize| sorted[(sorted.len() * p).div_ceil(100) - 1];
            json!({"layer":layer,"raw_us":raw,"p50_us":rank(50),"p95_us":rank(95)})
        })
        .collect::<Vec<_>>();
    println!(
        "{}",
        json!({"subject":id.unwrap_or("@heng"),"candidate_sha256":digest,"rounds":rounds,
        "verdicts":verdicts,"layers":layers,"calls":counts,"scope":"exam-driver","isolated":true})
    );
    Ok(0)
}

#[test]
fn worker_timings_are_added_to_the_calling_thread() {
    ACTIVE.with(|v| v.set(Some(Totals::default())));
    for _ in 0..2 {
        collect(
            std::thread::spawn(worker(|| {
                let _timer = span(1);
                Ok(())
            }))
            .join()
            .unwrap()
            .unwrap(),
        );
    }
    assert_eq!(ACTIVE.with(Cell::take).unwrap()[1].1, 2);
}
