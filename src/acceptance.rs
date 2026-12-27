//! 单独的综合准入。四门成绩和分类保持原义，成本节省不能抵销功能或品质回退。
use crate::{
    classification::Layer,
    private, receipt,
    registry::{inside, Registry},
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    functional: bool,
    quality_pass: bool,
    quality_bp: u64,
    interactions: u64,
    hops: u64,
    retries: u64,
    p50_us: u64,
    p95_us: u64,
    input_tokens: u64,
    cached_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
    code_lines: u64,
    interfaces: u64,
    dependencies: u64,
    maintenance_edits: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cell {
    // 人群、功能、场景、层级。每层按该场景涉及的全部实现计。
    key: [String; 4],
    #[serde(deserialize_with = "measurement")]
    sample: Option<Sample>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    baseline_sha256: String,
    candidate_sha256: String,
    cells: Vec<Cell>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Baseline {
    version: String,
    roles: Vec<String>,
    functions: Vec<String>,
    scenarios: Vec<String>,
    cells: Vec<Cell>,
}

fn measurement<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Sample>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Reading {
        Full(Sample),
        Empty(BTreeMap<String, ()>),
        Null,
    }
    match Reading::deserialize(d)? {
        Reading::Full(sample) => Ok(Some(sample)),
        Reading::Null => Ok(None),
        Reading::Empty(fields) if fields.len() == 16 => Ok(None),
        Reading::Empty(_) => Err(serde::de::Error::custom("缺测字段不完整")),
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Review {
    baseline_sha256: String,
    candidate_file_sha256: String,
    #[serde(default)]
    stops: Vec<Stop>,
    #[serde(default)]
    costs: Vec<Cost>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stop {
    key: [String; 3],
    expected_exit: i32,
    baseline_runs: Vec<Observation>,
    candidate_runs: Vec<Observation>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    exit_code: i32,
    calls: [u64; 4],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cost {
    key: [String; 4],
    metric: String,
    reason: String,
    without: Sample,
}
impl Sample {
    fn valid(&self) -> bool {
        self.quality_bp <= 10000 && self.p50_us > 0 && self.p95_us >= self.p50_us
    }
    fn meets(&self, before: &Self) -> bool {
        self.functional && self.quality_pass && self.quality_bp >= before.quality_bp
    }
}

#[derive(Serialize, PartialEq, Debug, Copy, Clone)]
#[serde(rename_all = "snake_case")]
enum State {
    Pass,
    Fail,
    MissingEvidence,
    NotApplicable,
}
#[derive(Serialize)]
struct Finding {
    index: usize,
    layer: String,
    status: State,
}
#[derive(Serialize)]
struct Assessment<'a> {
    subject: &'a str,
    candidate_sha256: String,
    quality: &'a str,
    status: State,
    cells: Vec<Finding>,
    necessary_costs: Vec<String>,
    compared: usize,
    global_gain: bool,
    improvements: Vec<String>,
    issues: Vec<String>,
}

impl Assessment<'_> {
    fn check(&mut self, bytes: &[u8], raw: &[u8], review: Option<&[u8]>) -> Result<()> {
        let candidate: Candidate = parse(raw)?;
        let review = if let Some(data) = review {
            let r: Review =
                serde_json::from_slice(data).map_err(|_| anyhow::anyhow!("独立复核格式错误"))?;
            ensure!(
                r.baseline_sha256 == candidate.baseline_sha256
                    && r.candidate_file_sha256 == format!("{:x}", Sha256::digest(raw)),
                "复核版本不符"
            );
            r
        } else {
            Review::default()
        };
        ensure!(
            candidate.candidate_sha256 == self.candidate_sha256,
            "版本不符"
        );
        ensure!(
            candidate.baseline_sha256 == format!("{:x}", Sha256::digest(bytes)),
            "基线已变"
        );
        let matrix: Baseline = parse(bytes)?;
        ensure!(!matrix.version.trim().is_empty(), "缺基线版本");
        let axes = [
            matrix.roles,
            matrix.functions,
            matrix.scenarios,
            ["global", "module", "component", "atom"]
                .map(String::from)
                .to_vec(),
        ];
        let mut total = 1usize;
        for axis in &axes {
            ensure!(
                !axis.is_empty()
                    && axis.iter().all(|x| !x.trim().is_empty() && x.trim() == x)
                    && axis.iter().collect::<BTreeSet<_>>().len() == axis.len(),
                "维度为空或重复"
            );
            total = total
                .checked_mul(axis.len())
                .ok_or_else(|| anyhow::anyhow!("矩阵过大"))?;
        }
        ensure!(
            matrix.cells.len() == total && candidate.cells.len() == total,
            "矩阵应有 {total} 项"
        );
        let mut seen = BTreeSet::new();
        let mut reached = BTreeMap::new();
        for stop in review.stops {
            ensure!(
                (0..=255).contains(&stop.expected_exit)
                    && !stop.baseline_runs.is_empty()
                    && !stop.candidate_runs.is_empty(),
                "缺终止实测"
            );
            let mask = stop.baseline_runs[0].calls.map(|n| n > 0);
            ensure!(
                mask[0]
                    && !mask[3]
                    && !mask.windows(2).any(|p| p == [false, true])
                    && stop
                        .baseline_runs
                        .iter()
                        .chain(&stop.candidate_runs)
                        .all(|run| run.exit_code == stop.expected_exit
                            && run.calls.map(|n| n > 0) == mask)
                    && reached.insert(stop.key, mask).is_none(),
                "终止位置或结果不一致"
            );
        }
        let mut costs = BTreeMap::new();
        for cost in &review.costs {
            ensure!(
                costs
                    .insert((&cost.key, cost.metric.as_str()), cost)
                    .is_none(),
                "复核指标重复"
            );
        }
        let mut gains = BTreeSet::new();
        let mut pending = vec![];
        for (index, (c, next)) in matrix.cells.iter().zip(&candidate.cells).enumerate() {
            ensure!(c.key == next.key, "第 {} 项场景不符", index + 1);
            ensure!(
                axes.iter().zip(&c.key).all(|(axis, k)| axis.contains(k)) && seen.insert(&c.key),
                "第 {} 项越界或重复",
                index + 1
            );
            let layer = axes[3].iter().position(|x| x == &c.key[3]).unwrap();
            let scenario = &c.key[..3];
            let label = format!("{}#{}", c.key[3], index + 1);
            self.cells.push(Finding {
                index: index + 1,
                layer: c.key[3].clone(),
                status: State::Pass,
            });
            let finding = &mut self.cells[index];
            let skipped = reached.get(scenario).is_some_and(|mask| !mask[layer]);
            let (Some(before), Some(after)) = (&c.sample, &next.sample) else {
                if skipped && c.sample.is_none() && next.sample.is_none() {
                    finding.status = State::NotApplicable;
                } else {
                    finding.status = State::MissingEvidence;
                    self.issues.push(format!("{label} 缺测量或终止证据"));
                }
                continue;
            };
            if skipped || !before.valid() || !after.valid() {
                finding.status = State::MissingEvidence;
                self.issues
                    .push(format!("{label} 读数无效或与调用记录冲突"));
                continue;
            }
            if !before.functional || !before.quality_pass || !after.meets(before) {
                finding.status = State::Fail;
                self.issues.push(format!("{label} 功能或品质未达标"));
            }
            macro_rules! compare {
                ($($field:ident),*) => { $(
                    if before.$field != after.$field {
                        let delta = format!("{label} {} {}→{}",stringify!($field),before.$field,after.$field);
                        if after.$field>before.$field {
                            let justified=layer!=0 && costs.remove(&(&c.key,stringify!($field))).is_some_and(|cost|
                                !cost.reason.trim().is_empty() && cost.without.valid()
                                && cost.without.$field<=before.$field && !cost.without.meets(before));
                            if justified {
                                pending.push((index,scenario,delta));
                            } else {
                                if matches!(stringify!($field),"p50_us"|"p95_us") && finding.status!=State::Fail {
                                    finding.status=State::MissingEvidence;
                                    self.issues.push(format!("{delta} 未证明无时延回退"));
                                }else{
                                    finding.status=State::Fail;
                                    self.issues.push(delta);
                                }
                            }
                        } else {
                            if layer==0 {gains.insert(scenario);}
                            self.improvements.push(delta);
                        }
                    }
                )* };
            }
            compare!(
                interactions,
                hops,
                retries,
                p50_us,
                p95_us,
                input_tokens,
                cached_tokens,
                output_tokens,
                reasoning_tokens,
                code_lines,
                interfaces,
                dependencies,
                maintenance_edits
            );
            self.compared += 1;
        }
        ensure!(
            costs.is_empty()
                && reached
                    .keys()
                    .all(|k| axes.iter().zip(k).all(|(axis, name)| axis.contains(name))),
            "复核项目未匹配"
        );
        self.global_gain = !gains.is_empty();
        for (i, scenario, delta) in pending {
            if gains.contains(scenario) {
                self.necessary_costs.push(delta);
            } else {
                self.cells[i].status = State::Fail;
                self.issues.push(format!("{delta} 缺同场景全局收益"));
            }
        }
        Ok(())
    }
}

// 测量值可能包含误填的原文。只报位置，不转发反序列化器的错误消息。
fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let shape: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!("矩阵格式错误"))?;
    ensure!(
        shape
            .get("cells")
            .and_then(|v| v.as_array())
            .is_some_and(|rows| rows.iter().all(|row| row
                .get("sample")
                .is_some_and(|s| s.is_object() || s.is_null()))),
        "矩阵必须按字段名填写"
    );
    drop(shape);
    serde_json::from_slice(bytes)
        .map_err(|e| anyhow::anyhow!("矩阵格式错误，第 {} 行第 {} 列", e.line(), e.column()))
}

fn assess<'a>(root: &Path, subject: &'a str, digest: String, quality: &'a str) -> Assessment<'a> {
    let mut row = Assessment {
        subject,
        candidate_sha256: digest,
        quality,
        status: State::MissingEvidence,
        cells: vec![],
        necessary_costs: vec![],
        compared: 0,
        global_gain: false,
        improvements: vec![],
        issues: vec![],
    };
    if quality != "pass" {
        row.issues.push("质量未通过或证据失效".into());
    }
    let read = |folder: &str| -> Result<Vec<u8>> {
        let file = root
            .join("evals/heng/optimization")
            .join(folder)
            .join(format!("{subject}.json"));
        ensure!(file.is_file(), "缺全维矩阵 {folder}");
        inside(root, &file)
            .and_then(|path| Ok(fs::read(path)?))
            .map_err(|_| anyhow::anyhow!("无法读取矩阵 {folder}"))
    };
    let result = (|| {
        let path = root
            .join("evals/heng/optimization/review")
            .join(format!("{subject}.json"));
        let review = if path
            .try_exists()
            .map_err(|_| anyhow::anyhow!("无法检查独立复核"))?
        {
            Some(read("review")?)
        } else {
            None
        };
        row.check(&read("baseline")?, &read("candidate")?, review.as_deref())
    })();
    if let Err(e) = result {
        row.issues.push(e.to_string());
    }
    row.status = if quality == "fail" || row.cells.iter().any(|f| f.status == State::Fail) {
        State::Fail
    } else if row.issues.is_empty() {
        State::Pass
    } else {
        State::MissingEvidence
    };
    row
}

pub(super) fn engine_digest() -> Result<String> {
    let mut exe = fs::File::open(std::env::current_exe()?)?;
    let mut h = Sha256::new();
    std::io::copy(&mut exe, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}

pub(super) fn tool_digest(engine: &str, s: &receipt::Status, hash: Option<&str>) -> Result<String> {
    let digest = Sha256::digest(serde_json::to_vec(&(
        engine,
        &s.classification.evidence_sha256,
        hash,
    ))?);
    Ok(format!("{digest:x}"))
}

pub(super) fn run(
    root: &Path,
    registry: Option<&Registry>,
    id: Option<&str>,
    dir: Option<&Path>,
    isolated: bool,
    json: bool,
) -> Result<u8> {
    let scope = if registry.is_some() {
        "joint"
    } else {
        "engine_only"
    };
    let (statuses, hash) = if let Some(r) = registry {
        let tools = match id {
            Some(id) => std::slice::from_ref(r.tool(id)?),
            None => r.tools.as_slice(),
        };
        let hash = dir
            .map(|p| private::directory(root, p))
            .transpose()?
            .map(|(_, hash)| hash);
        let statuses = tools
            .iter()
            .map(|t| receipt::status(root, r, t, hash.as_deref()))
            .collect::<Result<Vec<_>>>()?;
        (statuses, hash)
    } else {
        (vec![], None)
    };
    let engine = engine_digest()?;
    let quality = if !crate::self_test(isolated) {
        "fail"
    } else if !isolated {
        "limited"
    } else {
        "pass"
    };
    let mut rows = vec![assess(root, "@heng", engine.clone(), quality)];
    for s in &statuses {
        let quality = if (hash.is_some() && !s.private_examined)
            || s.note.is_some()
            || !s.current
            || !s.classification_current
            || s.classification.layer == Layer::InsufficientEvidence
        {
            "unverified"
        } else {
            s.verdict.as_str()
        };
        rows.push(assess(
            root,
            &s.tool_id,
            tool_digest(&engine, s, hash.as_deref())?,
            quality,
        ));
    }
    let engine_accepted = rows[0].status == State::Pass;
    let accepted = rows.iter().all(|row| row.status == State::Pass);
    let improved = accepted && rows.iter().any(|row| row.global_gain);
    if json {
        println!(
            "{}",
            serde_json::json!({"scope":scope,"engine_accepted":engine_accepted,"accepted":accepted,"improved":improved,"subjects":rows})
        );
    } else {
        for row in &rows {
            println!(
                "{} {:?} {}  核对 {} 项  {}  {}",
                row.subject,
                row.status,
                row.quality,
                row.compared,
                row.candidate_sha256,
                row.issues.join("、")
            );
        }
        println!(
            "{}",
            if improved {
                "全链路有改善"
            } else if accepted {
                "全链路无退化，未证明整体改善"
            } else {
                "未通过综合验收"
            }
        );
    }
    Ok(u8::from(!accepted))
}

#[cfg(test)]
mod tests;
