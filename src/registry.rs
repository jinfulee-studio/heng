use crate::stats::Costs;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Deserialize)]
pub struct Registry {
    schema: String,
    name: BTreeMap<String, String>,
    pub standard_doc: String,
    pub standard_version: u64,
    pub uses: BTreeMap<String, Limits>,
    pub tools: Vec<Tool>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub miss: f64,
    pub false_alarm: f64,
    pub why: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LossBudget {
    period_miss_loss: f64,
    bad_cases: u64,
    miss_loss: f64,
    period_false_loss: f64,
    good_cases: u64,
    false_loss: f64,
}

impl LossBudget {
    pub fn rates(&self) -> Option<[f64; 2]> {
        use crate::stats::allowed_rate;
        Some([
            allowed_rate(self.period_miss_loss, self.bad_cases, self.miss_loss)?,
            allowed_rate(self.period_false_loss, self.good_cases, self.false_loss)?,
        ])
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Judge,
    Number,
    Advise,
    Act,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unknown {
    #[serde(default)]
    pub exit_codes: Vec<i32>,
    pub contains: Option<String>,
}

impl Unknown {
    pub fn declared(&self) -> bool {
        !self.exit_codes.is_empty() || self.contains.as_ref().is_some_and(|s| !s.trim().is_empty())
    }
}

fn timeout() -> u64 {
    30
}

/// run 是 argv，无隐式 shell。sources[0] 是旧测试要替换的被测入口。
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub id: String,
    #[serde(default)]
    pub depends: Vec<String>,
    pub sources: Vec<String>,
    pub kind: Kind,
    pub decides: String,
    #[serde(rename = "use")]
    pub usage: String,
    pub legacy_test: Option<Vec<String>>,
    #[serde(default)]
    pub legacy_inputs: Vec<String>,
    pub run: Vec<String>,
    /// 仅还原旧 shell 夹具里的转义，真实样本默认逐字节复制。
    #[serde(default)]
    pub restore_dollars: bool,
    pub deterministic: bool,
    pub author: String,
    pub exam: String,
    /// 负责维护和跟进验收结果的角色或团队。
    #[serde(alias = "owner_thread")]
    pub owner: String,
    /// 仅用于分类。旧登记没有事实时保留未知，不能默认为已核实。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<crate::classification::Facts>,
    pub unknown: Option<Unknown>,
    #[serde(default = "timeout")]
    pub timeout_sec: u64,
    #[serde(default)]
    pub costs: Costs,
    pub loss_budget: Option<LossBudget>,
    /// 默认账目精度，非账目类显式登记最大绝对误差。
    #[serde(default)]
    pub tolerance: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Expect {
    Pass,
    Fail,
    Unknown,
    #[serde(untagged)]
    Number(f64),
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub id: String,
    pub input: String,
    pub expect: Expect,
    #[serde(default)]
    pub must_contain: Vec<String>,
    pub fault: String,
    pub source: String,
    pub sampling: String,
    pub by: String,
    pub against: String,
    /// 同一对象的原题编号，拆分不应改变计数。
    pub split_of: Option<String>,
}

fn relative(file: &str) -> bool {
    !file.is_empty()
        && Path::new(file)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

impl Registry {
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join("configs/heng.json");
        let r: Self = serde_json::from_slice(&fs::read(&path).context("读不到登记表")?)
            .context("登记表格式错误")?;
        ensure!(
            r.schema == "heng/v1" && r.standard_version > 0 && !r.tools.is_empty(),
            "登记表版本或工具清单无效"
        );
        ensure!(
            relative(&r.standard_doc) && inside(root, &root.join(&r.standard_doc))?.is_file(),
            "标准正文路径无效"
        );
        for k in ["zh", "en", "command"] {
            ensure!(
                r.name.get(k).is_some_and(|v| !v.trim().is_empty()),
                "缺少名称 {k}"
            );
        }
        ensure!(r.name["command"] == "heng", "命令名无效");
        for key in ["irreversible", "guarded", "remind"] {
            ensure!(r.uses.contains_key(key), "缺用途 {key}");
        }
        for (key, l) in &r.uses {
            ensure!(
                [l.miss, l.false_alarm].iter().all(|p| *p > 0. && *p < 1.)
                    && !l.why.trim().is_empty(),
                "用途线无效 {key}"
            );
        }
        let mut ids = BTreeSet::new();
        for t in &r.tools {
            ensure!(
                ids.insert(&t.id) && r.uses.contains_key(&t.usage),
                "编号重复或用途未登记 {}",
                t.id
            );
            t.validate(root)
                .with_context(|| format!("工具登记不合法 {}", t.id))?;
        }
        Ok(r)
    }

    pub fn tool(&self, id: &str) -> Result<&Tool> {
        self.tools
            .iter()
            .find(|t| t.id == id)
            .with_context(|| format!("没有登记 {id}"))
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        && !matches!(id, "." | "..")
}

impl Tool {
    fn validate(&self, root: &Path) -> Result<()> {
        ensure!(valid_id(&self.id), "编号无效");
        ensure!(
            [&self.decides, &self.owner, &self.author]
                .iter()
                .all(|s| !s.trim().is_empty()),
            "用途、归属或作者为空"
        );
        ensure!(
            !self.sources.is_empty()
                && self
                    .sources
                    .iter()
                    .chain(&self.legacy_inputs)
                    .all(|s| relative(s)),
            "源码路径无效"
        );
        self.validate_paths(root)?;
        for cmd in std::iter::once(&self.run).chain(&self.legacy_test) {
            ensure!(cmd.first().is_some_and(|s| !s.trim().is_empty()), "空命令");
        }
        if let Some(u) = &self.unknown {
            ensure!(
                !u.exit_codes
                    .iter()
                    .any(|n| matches!(n, 0 | 124..=127 | 129..=159)),
                "量不到不能使用 0、124–127 或 129–159，这些退出码表示成功、超时、启动失败或信号"
            );
            ensure!(
                u.exit_codes.iter().all(|x| (0..=255).contains(x))
                    && u.contains.as_ref().is_none_or(|s| !s.trim().is_empty()),
                "量不到的声明无效"
            );
        }
        ensure!(
            self.timeout_sec > 0 && self.costs.valid() && self.tolerance >= 0.,
            "超时、损失参数或容差无效"
        );
        ensure!(
            self.loss_budget
                .as_ref()
                .is_none_or(|b| b.rates().is_some()),
            "损失预算无效，周期损失、样本数与单次损失须为正"
        );
        Ok(())
    }

    fn validate_paths(&self, root: &Path) -> Result<()> {
        let bank = root.join("evals/heng");
        let exam = root.join(&self.exam);
        ensure!(
            relative(&self.exam)
                && exam != bank
                && exam.starts_with(&bank)
                && inside(root, &exam)
                    .is_ok_and(|p| p != bank && p.starts_with(&bank) && p.is_file()),
            "exam 必须是 evals/heng/ 下的普通文件，不能含 .. 或经软链接越界"
        );
        for entry in &self.depends {
            dependency(root, entry)?;
        }
        Ok(())
    }

    pub fn cases(&self, root: &Path) -> Result<(Vec<u8>, Vec<Case>)> {
        let bytes = fs::read(inside(root, &root.join(&self.exam))?)?;
        let mut cases = Vec::new();
        let mut ids = BTreeSet::new();
        for (i, line) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
            cases.push(
                self.parse_case(line, &mut ids)
                    .with_context(|| CaseLine(i + 1))
                    .with_context(|| self.exam.clone())?,
            );
        }
        ensure!(!cases.is_empty(), "没有考题 {}", self.exam);
        for (i, c) in cases.iter().enumerate() {
            if let Some(parent) = &c.split_of {
                if parent == &c.id || !ids.contains(parent) || self.kind != Kind::Number {
                    return Err(anyhow::anyhow!("拆分原题无效 {}", c.id)).context(CaseLine(i + 1));
                }
            }
        }
        Ok((bytes, cases))
    }

    fn parse_case(&self, line: &[u8], ids: &mut BTreeSet<String>) -> Result<Case> {
        let c: Case = serde_json::from_slice(line)?;
        ensure!(
            !Path::new(&c.input).is_absolute()
                && ids.insert(c.id.clone())
                && [&c.id, &c.by, &c.fault, &c.against]
                    .iter()
                    .all(|s| !s.trim().is_empty()),
            "考题编号重复或字段为空 {}",
            c.id
        );
        ensure!(
            matches!(c.source.as_str(), "real" | "synthetic")
                && matches!(c.sampling.as_str(), "picked" | "random"),
            "样本来源或抽样方法无效 {}",
            c.id
        );
        ensure!(
            c.expect == Expect::Unknown
                || matches!(c.expect, Expect::Number(_)) == (self.kind == Kind::Number),
            "题目与工具类型不符 {}",
            c.id
        );
        Ok(c)
    }

    pub fn input(&self, root: &Path, c: &Case) -> Result<Option<PathBuf>> {
        if c.input.is_empty() {
            return Ok(None);
        }
        let file = root.join(&self.exam).parent().unwrap().join(&c.input);
        inside(root, &file)
            .with_context(|| format!("判据自己坏了，样本不在或越界 {}", c.input))
            .map(Some)
    }
}

pub fn dependency(root: &Path, entry: &str) -> Result<Option<PathBuf>> {
    let mut path = root.to_owned();
    let dep = Path::new(entry);
    ensure!(
        !dep.is_absolute() && !dep.components().any(|c| c == Component::ParentDir),
        "depends 路径不得越界或含 ..：{entry}"
    );
    // 即使末端不存在，也要检查上级软链接，避免越界依赖被当成文字。
    for part in dep.components() {
        path.push(part);
        if path.is_symlink() {
            path = path
                .canonicalize()
                .with_context(|| format!("depends 软链接无效 {entry}"))?;
            ensure!(path.starts_with(root), "depends 软链接越界 {entry}");
        }
    }
    match fs::metadata(&path) {
        Ok(meta) => {
            ensure!(meta.is_file(), "依赖写到文件，别写目录：{entry}");
            Ok(Some(path))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("读不到 depends {entry}")),
    }
}

pub fn inside(root: &Path, path: &Path) -> Result<PathBuf> {
    let real = path
        .canonicalize()
        .with_context(|| format!("读不到 {}", path.display()))?;
    ensure!(
        real.starts_with(root) && real != root && !path.is_symlink(),
        "路径越界或为软链接 {}",
        path.display()
    );
    Ok(real)
}

#[derive(Debug)]
pub struct CaseLine(pub usize);

impl std::fmt::Display for CaseLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "第 {} 行", self.0)
    }
}
