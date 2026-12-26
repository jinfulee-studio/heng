//! 私题只在运行期间持有。回执从允许公开的聚合字段构造，不序列化原题再删字段。
use crate::judge::{self, Mark, FAULTS};
use crate::registry::{Case, CaseLine, Tool};
use crate::{receipt, runner};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub struct Exam {
    pub dir: PathBuf,
    sha256: String,
    cases: Vec<Case>,
    inputs: Vec<Option<PathBuf>>,
}

#[derive(Default, Serialize, Deserialize)]
struct Counts {
    total: usize,
    errors: usize,
}

impl Counts {
    fn add(&mut self, mark: &Mark) {
        self.total += 1;
        self.errors += usize::from(!mark.ok());
    }
}

#[derive(Serialize, Deserialize)]
pub struct Summary {
    pub sha256: String,
    #[serde(flatten)]
    counts: Counts,
}

fn invalid(line: Option<usize>) -> anyhow::Error {
    let suffix = line.map(|n| format!("，第 {n} 条")).unwrap_or_default();
    anyhow::anyhow!("私有考题读不了或格式不对{suffix}")
}

pub fn directory(root: &Path, dir: &Path) -> Result<(PathBuf, String)> {
    let dir = dir.canonicalize().map_err(|_| invalid(None))?;
    if !dir.is_dir() || dir.starts_with(root) || root.starts_with(&dir) {
        return Err(invalid(None));
    }
    let sha256 = receipt::directory_hash(&dir).map_err(|_| invalid(None))?;
    Ok((dir, sha256))
}

impl Exam {
    pub fn load(root: &Path, dir: &Path, tool: &Tool, public: &[Case]) -> Result<Self> {
        let (dir, sha256) = directory(root, dir)?;
        let mut local = tool.clone();
        local.exam = "cases.jsonl".into();
        let (_, cases) = local
            .cases(&dir)
            .map_err(|err| invalid(err.downcast_ref::<CaseLine>().map(|line| line.0)))?;
        let ids: BTreeSet<_> = public.iter().map(|c| &c.id).collect();
        let faults: BTreeSet<_> = public
            .iter()
            .map(|c| c.fault.as_str())
            .chain(FAULTS)
            .collect();
        let mut inputs = Vec::new();
        for (i, c) in cases.iter().enumerate() {
            if !faults.contains(c.fault.as_str()) || ids.contains(&c.id) {
                return Err(invalid(Some(i + 1)));
            }
            inputs.push(local.input(&dir, c).map_err(|_| invalid(Some(i + 1)))?);
        }
        Ok(Self {
            dir,
            sha256,
            cases,
            inputs,
        })
    }

    pub fn append<'a>(
        &'a self,
        root: &Path,
        t: &Tool,
        isolated: runner::Isolation,
        marks: &mut Vec<Mark<'a>>,
    ) -> Result<Summary> {
        let mut summary = Summary {
            sha256: self.sha256.clone(),
            counts: Counts::default(),
        };
        for (i, (case, input)) in self.cases.iter().zip(&self.inputs).enumerate() {
            let raw = runner::runs_from(root, t, input.as_deref(), isolated, None, None)
                .map_err(|_| invalid(Some(i + 1)))?;
            let mut m = judge::mark(t, case, &raw);
            m.private = true;
            summary.counts.add(&m);
            marks.push(m);
        }
        ensure!(
            receipt::directory_hash(&self.dir).map_err(|_| invalid(None))? == self.sha256,
            invalid(None)
        );
        Ok(summary)
    }
}
