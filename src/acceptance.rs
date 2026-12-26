//! 单独的综合准入。四门成绩和分类保持原义，任何节省都不能抵销回退。
use crate::{
    classification::Layer,
    private, receipt,
    registry::{inside, Registry},
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::Path};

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
    sample: Sample,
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

#[derive(Serialize)]
struct Assessment<'a> {
    subject: &'a str,
    candidate_sha256: String,
    quality: &'a str,
    compared: usize,
    global_gain: bool,
    improvements: Vec<String>,
    issues: Vec<String>,
}

impl Assessment<'_> {
    fn check(&mut self, bytes: &[u8], candidate: Candidate) -> Result<()> {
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
        for (index, (c, next)) in matrix.cells.iter().zip(candidate.cells).enumerate() {
            ensure!(c.key == next.key, "第 {} 项场景不符", index + 1);
            let (before, after) = (&c.sample, &next.sample);
            ensure!(
                axes.iter().zip(&c.key).all(|(axis, k)| axis.contains(k)) && seen.insert(&c.key),
                "第 {} 项越界或重复",
                index + 1
            );
            for sample in [before, after] {
                ensure!(
                    sample.quality_bp <= 10000
                        && sample.p95_us >= sample.p50_us
                        && sample.p50_us > 0,
                    "第 {} 项读数无效",
                    index + 1
                );
            }
            let label = format!("{}#{}", c.key[3], index + 1);
            if !before.functional
                || !after.functional
                || !before.quality_pass
                || !after.quality_pass
                || after.quality_bp < before.quality_bp
            {
                self.issues.push(format!("{label} 功能或品质未达标"));
            }
            macro_rules! compare {
                ($($field:ident),*) => { $(
                    if before.$field != after.$field {
                        let delta = format!("{label} {} {}→{}",stringify!($field),before.$field,after.$field);
                        if after.$field>before.$field {
                            self.issues.push(delta);
                        } else {
                            self.global_gain |= c.key[3]=="global";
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
            .is_some_and(|rows| rows
                .iter()
                .all(|row| row.get("sample").is_some_and(|s| s.is_object()))),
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
        Ok(fs::read(inside(root, &file)?)?)
    };
    let result = (|| row.check(&read("baseline")?, parse(&read("candidate")?)?))();
    if let Err(e) = result {
        row.issues.push(e.to_string());
    }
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
    r: &Registry,
    id: Option<&str>,
    dir: Option<&Path>,
    isolated: bool,
    json: bool,
) -> Result<u8> {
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
    let accepted = rows.iter().all(|row| row.issues.is_empty());
    let improved = accepted && rows.iter().any(|row| row.global_gain);
    if json {
        println!(
            "{}",
            serde_json::json!({"accepted":accepted,"improved":improved,"subjects":rows})
        );
    } else {
        for row in &rows {
            println!(
                "{} {}  核对 {} 项  {}  {}",
                row.subject,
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
