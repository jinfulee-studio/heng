use crate::registry::{Case, Tool};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tempfile::tempdir;

/// None 表示无法隔离，Some 列出隔离时要遮住的路径。
pub type Isolation<'a> = Option<&'a [PathBuf]>;

#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub code: Result<i32, String>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Run {
    fn error(msg: &str) -> Self {
        Self {
            code: Err(msg.into()),
            stdout: vec![],
            stderr: vec![],
        }
    }
}

fn sandbox(cwd: &Path, hidden: &[PathBuf]) -> Command {
    let mut cmd = Command::new("bwrap");
    cmd.args([
        "--unshare-all",
        "--die-with-parent",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--bind",
    ])
    .arg(cwd)
    .arg(cwd);
    for path in hidden {
        if path.is_file() {
            cmd.args(["--ro-bind", "/dev/null"]).arg(path);
        } else {
            cmd.arg("--tmpfs").arg(path);
        }
    }
    cmd.arg("--");
    cmd
}

fn clean(cmd: &mut Command, cwd: &Path) {
    // 白名单也排除了 Git 重定向、解释器启动脚本与从父进程继承的工具开关。
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", cwd)
        .env("TMPDIR", cwd)
        .env("LANG", "C.UTF-8")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .current_dir(cwd)
        .stdin(Stdio::null());
}

pub fn network_isolated() -> bool {
    let Ok(dir) = tempdir() else { return false };
    let mut probe = sandbox(dir.path(), &[]);
    clean(&mut probe, dir.path());
    probe
        .arg("/bin/true")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    spawn(&mut probe, Duration::from_secs(1)) == Ok(0)
}

#[cfg(unix)]
fn stop(child: &mut Child) {
    let pid = child.id() as i32;
    // 只操作本次 spawn 自建的进程组。先停再找主动另开会话的后代。
    unsafe {
        libc::kill(-pid, libc::SIGSTOP);
    }
    #[cfg(target_os = "linux")]
    linux::kill_descendants(pid);
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
}

#[cfg(target_os = "linux")]
pub(super) mod linux;

#[cfg(not(unix))]
fn stop(child: &mut Child) {
    let _ = Command::new("taskkill")
        .args(["/F", "/T", "/PID", &child.id().to_string()])
        .output();
    let _ = child.kill();
}

fn spawn(cmd: &mut Command, limit: Duration) -> Result<i32, String> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    let mut child = cmd.spawn().map_err(|_| "起不来".to_string())?;
    let result = wait(&mut child, limit);
    #[cfg(target_os = "linux")]
    linux::reap_group(child.id() as i32);
    result
}

fn wait(child: &mut Child, limit: Duration) -> Result<i32, String> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                #[cfg(unix)]
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                return match status.code() {
                    None | Some(129..=159) => Err("被信号终止".into()),
                    Some(124) => Err("超时".into()),
                    Some(125..=127) => Err("起不来".into()),
                    Some(code) => Ok(code),
                };
            }
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(1)),
            result => {
                stop(child);
                let _ = child.wait();
                return Err(if result.is_err() {
                    "等待失败"
                } else {
                    "超时"
                }
                .into());
            }
        }
    }
}

fn bytes(mut f: fs::File) -> Result<Vec<u8>> {
    f.rewind()?;
    let mut out = vec![];
    f.by_ref().take(8_388_609).read_to_end(&mut out)?;
    ensure!(out.len() <= 8_388_608, "输出超过限制");
    Ok(out)
}

fn execute(argv: &[String], cwd: &Path, isolated: Isolation, limit: Duration) -> Result<Run> {
    let _span = crate::capture::span(2);
    let mut cmd = if let Some(hidden) = isolated {
        let mut wrapper = sandbox(cwd, hidden);
        // 包装器自身启动失败不能被判为拦截。
        wrapper
            .args([
                "/bin/sh",
                "-c",
                r#"printf 'heng-started' >&2; exec "$@""#,
                "heng",
            ])
            .arg(&argv[0]);
        wrapper
    } else {
        Command::new(&argv[0])
    };
    clean(&mut cmd, cwd);
    let out = tempfile::tempfile()?;
    let err = tempfile::tempfile()?;
    cmd.args(&argv[1..])
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?);
    let code = spawn(&mut cmd, limit);
    let mut stderr = bytes(err)?;
    if isolated.is_some() && code.is_ok() {
        let Some(data) = stderr.strip_prefix(b"heng-started") else {
            return Ok(Run::error("隔离程序起不来"));
        };
        stderr = data.to_vec();
    }
    Ok(Run {
        code,
        stdout: bytes(out)?,
        stderr,
    })
}

fn copy_input(src: &Path, dst: &Path, restore: bool) -> Result<()> {
    ensure!(!src.is_symlink(), "样本不能包含软链接");
    if src.is_dir() {
        fs::create_dir_all(dst)?;
        for e in fs::read_dir(src)? {
            let e = e?;
            copy_input(&e.path(), &dst.join(e.file_name()), restore)?;
        }
    } else {
        ensure!(src.is_file(), "样本必须是普通文件");
        if !restore {
            fs::copy(src, dst)?;
            return Ok(());
        }
        let bytes = fs::read(src)?;
        if let Ok(text) = std::str::from_utf8(&bytes) {
            fs::write(dst, text.replace("@DOLLAR@", "$"))?;
        } else {
            fs::write(dst, bytes)?;
        }
        fs::set_permissions(dst, src.metadata()?.permissions())?;
    }
    Ok(())
}

pub fn expand(args: &[String], root: &Path, work: &Path, input: &Path) -> Vec<String> {
    args.iter()
        .map(|s| {
            s.replace("{root}", &root.to_string_lossy())
                .replace("{work}", &work.to_string_lossy())
                .replace("{case}", &input.to_string_lossy())
        })
        .collect()
}

pub fn runs(root: &Path, tool: &Tool, c: &Case, isolated: Isolation) -> Result<Vec<Run>> {
    runs_from(
        root,
        tool,
        tool.input(root, c)?.as_deref(),
        isolated,
        None,
        None,
    )
}

pub fn runs_from(
    root: &Path,
    tool: &Tool,
    src: Option<&Path>,
    isolated: Isolation,
    deadline: Option<Instant>,
    self_check_seeds: Option<[u8; 3]>,
) -> Result<Vec<Run>> {
    let _span = crate::capture::span(1);
    let tmp = tempdir()?;
    let work = tmp.path().join("work");
    let input = match &src {
        Some(f) if f.is_file() => work.join(f.file_name().unwrap()),
        _ => work.clone(),
    };
    let mut args = expand(&tool.run, root, &work, &input);
    let argc = args.len();
    let mut results = Vec::new();
    for i in 0..3 {
        if let Some(seeds) = self_check_seeds {
            args.truncate(argc);
            args.push(seeds[i].to_string());
        }
        // 同一题重测的路径相同，每次内容从零建立，不抹去输出里的任何字节。
        fs::create_dir(&work)?;
        if let Some(f) = &src {
            copy_input(f, &input, tool.restore_dollars)?;
        }
        let mut limit = Duration::from_secs(tool.timeout_sec);
        if let Some(end) = deadline {
            limit = limit.min(
                end.checked_duration_since(Instant::now())
                    .context("自考超时")?,
            );
        }
        results.push(
            execute(&args, &work, isolated, limit)
                .unwrap_or_else(|_| Run::error("无法读取运行输出")),
        );
        if work.exists() {
            fs::remove_dir_all(&work)?;
        }
    }
    Ok(results)
}

pub fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    clean(&mut cmd, root);
    let result = cmd.env("GIT_OPTIONAL_LOCKS", "0").args(args).output()?;
    ensure!(result.status.success(), "无法核对仓库 {args:?}");
    Ok(result.stdout)
}

pub fn snapshot(root: &Path) -> Result<Vec<u8>> {
    let mut digest = Sha256::new();
    digest.update(git(
        root,
        &["status", "--porcelain=v2", "--branch", "-z", "-uall"],
    )?);
    digest.update(git(root, &["ls-files", "--stage", "-z"])?);
    // 即使前后都处于 M 状态，也要比对实际内容。
    let entries = git(root, &["ls-files", "-z"])?;
    let mut files = Vec::new();
    for entry in entries.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let name = std::str::from_utf8(entry)?;
        let path = root.join(name);
        digest.update(entry);
        if path.is_symlink() {
            digest.update(fs::read_link(&path)?.as_os_str().as_encoded_bytes());
        } else if path.is_file() {
            files.push(name);
        } else {
            digest.update(b"missing");
        }
    }
    // 只读散列，不写对象库，不运行工作树过滤器。
    for batch in files.chunks(256) {
        let mut args = vec!["hash-object", "--no-filters", "--"];
        args.extend_from_slice(batch);
        digest.update(git(root, &args)?);
    }
    Ok(digest.finalize().to_vec())
}

fn copy_tracked(root: &Path, repo: &Path) -> Result<()> {
    for file in git(root, &["ls-files", "-z"])?
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
    {
        let rel = std::str::from_utf8(file)?;
        let src = root.join(rel);
        if src.is_file() && !src.is_symlink() {
            let dest = repo.join(rel);
            fs::create_dir_all(dest.parent().unwrap())?;
            fs::copy(src, dest)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Script {
    Shell,
    Python,
    Node,
}

fn script_kind(path: &Path) -> Option<Script> {
    if !path.is_file() || path.is_symlink() {
        return None;
    }
    let mut header = Vec::new();
    BufReader::new(fs::File::open(path).ok()?)
        .read_until(b'\n', &mut header)
        .ok()?;
    if let Some(line) = header.strip_prefix(b"#!") {
        let mut words = std::str::from_utf8(line).ok()?.split_whitespace();
        let command = words.next()?;
        let name = if command == "/usr/bin/env" {
            words.next()?
        } else {
            command.rsplit('/').next()?
        };
        return match name {
            "sh" | "bash" | "dash" => Some(Script::Shell),
            "node" | "nodejs" => Some(Script::Node),
            s if s.starts_with("python") && !s.contains(['=', '/']) => Some(Script::Python),
            _ => None,
        };
    }
    match path.extension()?.to_str()? {
        "sh" | "bash" => Some(Script::Shell),
        "py" => Some(Script::Python),
        "js" | "mjs" | "cjs" => Some(Script::Node),
        _ => None,
    }
}

fn legacy_run(
    root: &Path,
    tool: &Tool,
    cmd: &[String],
    isolated: Isolation,
    fake: Option<(Script, u8)>,
) -> Result<i32> {
    let tmp = tempdir()?;
    let repo = tmp.path();
    if tool.legacy_inputs.is_empty() {
        copy_tracked(root, repo)?;
    } else {
        for path in tool.sources.iter().chain(&tool.legacy_inputs) {
            let dst = repo.join(path);
            fs::create_dir_all(dst.parent().unwrap())?;
            copy_input(&root.join(path), &dst, false)?;
        }
    }
    if let Some((kind, code)) = fake {
        let target = repo.join(&tool.sources[0]);
        ensure!(target.is_file(), "找不到被替换入口");
        let fake = match kind {
            Script::Python => format!("#!/usr/bin/env python3\nraise SystemExit({code})\n"),
            Script::Node => format!("#!/usr/bin/env node\nprocess.exit({code})\n"),
            Script::Shell => format!("#!/bin/sh\nexit {code}\n"),
        };
        fs::write(target, fake)?;
    }
    let argv = expand(cmd, repo, repo, repo);
    let mut hidden = isolated.unwrap_or_default().to_vec();
    let copied = repo.join("evals/heng");
    if copied.is_dir() {
        hidden.push(copied);
    }
    let isolated = isolated.map(|_| hidden.as_slice());
    execute(&argv, repo, isolated, Duration::from_secs(tool.timeout_sec))?
        .code
        .ok()
        .context("旧测试不可用")
}

#[derive(Debug, PartialEq)]
pub enum LegacyIssue {
    NotReplaceable,
    Unavailable,
    AcceptedFake(u8),
}

pub fn legacy(root: &Path, tool: &Tool, isolated: Isolation) -> Vec<LegacyIssue> {
    let Some(cmd) = &tool.legacy_test else {
        return vec![];
    };
    let Some(kind) = script_kind(&root.join(&tool.sources[0])) else {
        return vec![LegacyIssue::NotReplaceable];
    };
    if !matches!(legacy_run(root, tool, cmd, isolated, None), Ok(0)) {
        return vec![LegacyIssue::Unavailable];
    }
    [0, 1]
        .into_iter()
        .filter_map(
            |code| match legacy_run(root, tool, cmd, isolated, Some((kind, code))) {
                Ok(0) => Some(LegacyIssue::AcceptedFake(code)),
                Err(_) => Some(LegacyIssue::Unavailable),
                _ => None,
            },
        )
        .collect()
}

#[test]
fn sandbox_masks_directories_after_binding_work() {
    let hidden = [PathBuf::from("/repo/evals/heng"), PathBuf::from("/private")];
    let cmd = sandbox(Path::new("/work"), &hidden);
    let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
    assert!(args.contains(&"--unshare-all"));
    assert!(args.ends_with(&[
        "--bind",
        "/work",
        "/work",
        "--tmpfs",
        "/repo/evals/heng",
        "--tmpfs",
        "/private",
        "--"
    ]));
}
