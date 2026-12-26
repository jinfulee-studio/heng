mod acceptance;
mod capture;
pub mod classification;
mod judge;
mod private;
mod receipt;
mod registry;
mod runner;
mod selfcheck;
pub mod stats;

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use receipt::{Receipt, Version};
use registry::Registry;
use std::path::{Path, PathBuf};

#[derive(Args)]
pub struct HengArgs {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// 用可手算的计数器和故障工具核对判卷程序
    #[command(name = "self")]
    Check,
    /// 断网实测自考或指定只读工具的公开考试，不保存回执
    Capture {
        id: Option<String>,
        #[arg(long,default_value_t=20,value_parser=clap::value_parser!(u16).range(1..=100))]
        rounds: u16,
    },
    /// 综合验收衡台和指定工具（默认全部），核对质量与全链路开销
    Accept {
        /// 只验收衡台自身，不读取工具登记
        #[arg(long, conflicts_with_all = ["id", "private"])]
        engine_only: bool,
        id: Option<String>,
        #[arg(long)]
        private: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// 只跑指定工具，先自考再发回执
    Exam {
        id: String,
        /// 仓库外的 cases.jsonl 和样本目录，只发布汇总
        #[arg(long)]
        private: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// 只读，核对每支工具的版本
    Status {
        #[arg(long)]
        private: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// 只读，判断结构层级和公开范围，不执行工具或发布
    Classify {
        /// 指定已登记的工具，省略时检查全部
        id: Option<String>,
        /// 单份事实 JSON，可在登记或出题之前预判
        #[arg(long, conflicts_with = "id")]
        facts: Option<PathBuf>,
        /// 一次读取多份事实组成的 JSON 数组，按原顺序返回
        #[arg(long, conflicts_with_all = ["id","facts"])]
        batch: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

pub fn run(args: HengArgs, root: Option<PathBuf>) -> u8 {
    #[cfg(target_os = "linux")]
    let _reaper = runner::linux::Reaper::enter();
    let isolated = matches!(
        args.action,
        Action::Check | Action::Capture { .. } | Action::Exam { .. } | Action::Accept { .. }
    ) && runner::network_isolated();
    dispatch(args.action, root, isolated).unwrap_or_else(|e| {
        eprintln!("heng {e:#}");
        2
    })
}

fn self_test(isolated: bool) -> bool {
    if let Err(e) = selfcheck::check(isolated) {
        eprintln!("自考失败，拒绝出卷 {e:#}");
        return false;
    }
    true
}

fn requires_isolation(t: &registry::Tool, isolated: bool) -> bool {
    (t.usage == "irreversible" || t.kind == registry::Kind::Act) && !isolated
}

fn dispatch(action: Action, root: Option<PathBuf>, isolated: bool) -> Result<u8> {
    if matches!(action, Action::Check) {
        if !self_test(isolated) {
            return Ok(3);
        }
        println!(
            "自考符合预期，{}",
            if isolated { "已断网" } else { "没断网" }
        );
        return Ok(0);
    }
    if let Action::Classify {
        facts: Some(file),
        json,
        ..
    } = &action
    {
        let bytes = std::fs::read(file).context("读不到分类事实")?;
        let facts = serde_json::from_slice(&bytes).context("分类事实格式错误")?;
        return print_classification(&classification::classify(&facts), *json);
    }
    if let Action::Classify {
        batch: Some(file),
        json,
        ..
    } = &action
    {
        let input: Vec<classification::Facts> = serde_json::from_slice(&std::fs::read(file)?)?;
        anyhow::ensure!(!input.is_empty(), "批量事实不能为空");
        let rows = input.iter().map(classification::classify);
        if *json {
            println!("{}", serde_json::to_string(&rows.collect::<Vec<_>>())?);
        } else {
            for row in rows {
                println!("{row}");
            }
        }
        return Ok(0);
    }
    let root = root.context("找不到仓库根目录")?.canonicalize()?;
    if let Action::Accept {
        engine_only: true,
        json,
        ..
    } = action
    {
        return acceptance::run(&root, None, None, None, isolated, json);
    }
    let registry = Registry::load(&root)?;
    match action {
        Action::Check => unreachable!(),
        Action::Capture { id, rounds } => {
            capture::run(&root, &registry, id.as_deref(), rounds, isolated)
        }
        Action::Accept {
            id, private, json, ..
        } => acceptance::run(
            &root,
            Some(&registry),
            id.as_deref(),
            private.as_deref(),
            isolated,
            json,
        ),
        Action::Status { json, private } => status(&root, &registry, json, private.as_deref()),
        Action::Classify { id, json, .. } => {
            classify_registry(&root, &registry, id.as_deref(), json)
        }
        Action::Exam { id, json, private } => {
            let tool = registry.tool(&id)?;
            if requires_isolation(tool, isolated) {
                eprintln!("不可逆用途 irreversible 或 act 需要断网，本机无法断网，拒绝开考");
                return Ok(4);
            }
            if !self_test(isolated) {
                return Ok(3);
            }
            let result = examine(&root, &registry, tool, isolated, private.as_deref())?;
            result.save(&root)?;
            if json {
                println!("{}", serde_json::to_string(&result)?);
            } else {
                print_result(&id, &result)?;
            }
            Ok(u8::from(result.verdict == judge::Verdict::Fail))
        }
    }
}

fn print_classification(result: &classification::Classification, json: bool) -> Result<u8> {
    if json {
        println!("{}", serde_json::to_string(result)?);
    } else {
        println!("{result}");
    }
    Ok(0)
}

fn classify_registry(root: &Path, r: &Registry, id: Option<&str>, json: bool) -> Result<u8> {
    let get = |tool| receipt::status(root, r, tool, None).map(|row| row.classification);
    if let Some(id) = id {
        return print_classification(&get(r.tool(id)?)?, json);
    }
    let mut rows = vec![];
    for tool in &r.tools {
        let classification = get(tool)?;
        if json {
            rows.push(serde_json::json!({"tool_id": tool.id, "classification": classification}));
        } else {
            println!("{} {classification}", tool.id);
        }
    }
    if json {
        println!("{}", serde_json::to_string(&rows)?);
    }
    Ok(0)
}

fn print_result(id: &str, result: &Receipt) -> Result<()> {
    println!(
        "{id} {} {}",
        serde_json::to_value(result.verdict)?.as_str().unwrap(),
        result.network
    );
    println!("{}", result.classification);
    for row in result.gates.accuracy.metrics["cases"].as_array().unwrap() {
        println!(
            "{id} / {}  {}  {}",
            row["id"].as_str().unwrap(),
            if row["ok"] == true {
                "符合"
            } else {
                "不符"
            },
            row["errors"]
        );
    }
    for reason in &result.scope {
        println!("{reason}");
    }
    Ok(())
}

fn git_masks(root: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for flag in ["--git-common-dir", "--git-dir"] {
        let out = runner::git(root, &["rev-parse", flag])?;
        let path = std::str::from_utf8(&out)?
            .strip_suffix('\n')
            .context("Git 目录无效")?;
        let dir = root.join(path).canonicalize()?;
        anyhow::ensure!(dir.is_dir(), "Git 目录无效");
        // 工作树的独立目录通常在共用目录下，一次挂载就已遮住两者。
        if !paths.iter().any(|p: &PathBuf| dir.starts_with(p)) {
            paths.retain(|p| !p.starts_with(&dir));
            paths.push(dir);
        }
    }
    let dot_git = root.join(".git");
    if dot_git.is_file() {
        paths.push(dot_git);
    }
    Ok(paths)
}

fn examine(
    root: &Path,
    r: &Registry,
    tool: &registry::Tool,
    isolated: bool,
    dir: Option<&Path>,
) -> Result<Receipt> {
    let _span = capture::span(0);
    let (version, cases) = Version::read(root, r, tool)?;
    let private = dir
        .map(|p| private::Exam::load(root, p, tool, &cases))
        .transpose()?;
    let mut hidden = if isolated { git_masks(root)? } else { vec![] };
    let public = root.join("evals/heng");
    if public.is_dir() {
        hidden.push(public.canonicalize()?);
    }
    if let Some(p) = &private {
        hidden.push(p.dir.clone());
    }
    let isolated = isolated.then_some(hidden.as_slice());
    let before = runner::snapshot(root)?;
    let issues = runner::legacy(root, tool, isolated);
    let mut marks = vec![];
    for c in &cases {
        let raw = runner::runs(root, tool, c, isolated)?;
        marks.push(judge::mark(tool, c, &raw));
    }
    let summary = private
        .as_ref()
        .map(|p| p.append(root, tool, isolated, &mut marks))
        .transpose()?;
    anyhow::ensure!(
        runner::snapshot(root)? == before,
        "仓库受跟踪文件或状态发生变化，拒绝出具结果"
    );
    let gates = judge::grade(
        tool,
        &r.uses[&tool.usage],
        &version.source_sha256,
        &marks,
        issues,
    );
    Receipt::new(
        version,
        gates,
        isolated.is_some(),
        summary,
        tool.facts.as_ref(),
    )
}

fn status(root: &Path, r: &Registry, json: bool, dir: Option<&Path>) -> Result<u8> {
    let hash = dir
        .map(|p| private::directory(root, p))
        .transpose()?
        .map(|(_, hash)| hash);
    let rows = r
        .tools
        .iter()
        .map(|t| receipt::status(root, r, t, hash.as_deref()))
        .collect::<Result<Vec<_>>>()?;
    if json {
        println!("{}", serde_json::to_string(&rows)?);
    } else {
        for row in &rows {
            print!("{} {}", row.tool_id, row.verdict);
            if !row.current {
                print!(" 未过验收");
            }
            if !row.reasons.is_empty() {
                print!(" {}", row.reasons.join("、"));
            }
            if let Some(note) = row.note {
                print!(" {note}");
            }
            if !row.classification_current {
                print!(" 回执分类缺失或失效");
            }
            println!(" {}", row.classification);
        }
    }
    Ok(u8::from(rows.iter().any(|row| !row.current)))
}

#[cfg(all(test, unix))]
mod contracts;
#[cfg(test)]
mod regression;
#[cfg(test)]
mod tests;
