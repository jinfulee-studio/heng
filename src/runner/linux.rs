use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

fn task_children(pid: i32) -> Option<Vec<i32>> {
    let mut ids = Vec::new();
    for task in fs::read_dir(format!("/proc/{pid}/task")).ok()? {
        let list = fs::read_to_string(task.ok()?.path().join("children")).ok()?;
        ids.extend(
            list.split_whitespace()
                .filter_map(|s| s.parse::<i32>().ok()),
        );
    }
    Some(ids)
}

fn parent_pid(pid: i32) -> Option<i32> {
    let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
    // 进程名可以含空格、右括号或非 UTF-8 字节。最后一个右括号之后依次为状态和父进程号。
    let fields = stat.rsplit(|&b| b == b')').next()?;
    std::str::from_utf8(fields)
        .ok()?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

// Linux 容器的 PID 1 可能不会回收孤儿。每次命令结束即回收同组后代，避免多轮自考耗尽进程数。
pub(crate) struct Reaper(bool);

impl Reaper {
    pub(crate) fn enter() -> Self {
        let mut old: libc::c_int = 0;
        // SAFETY: GET 写入一个 int，SET 只改变本进程的收养标志。
        Self(unsafe {
            libc::prctl(libc::PR_GET_CHILD_SUBREAPER, &mut old) == 0
                && old == 0
                && libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1) == 0
        })
    }
}

impl Drop for Reaper {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 0);
            }
        }
    }
}

pub(super) fn reap_group(pgid: i32) {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_millis(100);
    while Instant::now() < deadline {
        // SAFETY: 只接管这一组，不能截走并发运行的其他考题的退出状态。
        match unsafe { libc::waitpid(-pgid, std::ptr::null_mut(), libc::WNOHANG) } {
            -1 if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted => {
                break
            }
            0 => std::thread::sleep(Duration::from_millis(1)),
            _ => (),
        }
    }
}

fn signal(fd: &OwnedFd, sig: i32) -> bool {
    // SAFETY: 只给已固定的进程发信号，内核自行构造 siginfo。
    unsafe { libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), sig, 0usize, 0) == 0 }
}

fn pidfd(pid: i32) -> Option<OwnedFd> {
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as i32;
    // SAFETY: pidfd_open 成功返回仅由这里持有的新描述符。
    (raw >= 0).then(|| unsafe { OwnedFd::from_raw_fd(raw) })
}

// 等待退出事件，不回收进程。旧内核或不支持 poll 时调用方仍可按原方式等待。
pub(super) fn wait_exit(pid: i32, limit: std::time::Duration) {
    let Some(fd) = pidfd(pid) else { return };
    let mut event = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let ms = limit.as_millis().min(i32::MAX as u128) as i32;
    // SAFETY: 单个可写事件，fd 覆盖整个等待期。中断后回到原截止时间检查。
    unsafe {
        libc::poll(&mut event, 1, ms);
    }
}

fn stop_child(parent: i32, pid: i32) -> Option<OwnedFd> {
    // 先固定进程再核对父子关系，扫描期间退出或被复用的编号不能指向别的任务。
    let fd = pidfd(pid)?;
    (parent_pid(pid) == Some(parent) && signal(&fd, libc::SIGSTOP)).then_some(fd)
}

// 没有 task/*/children 的内核只扫一遍 /proc。先看紧跟组长的新进程，
// 找到后立刻暂停。遇到编号回绕或乱序，等确认父进程属于目标树再处理。
fn scan(root: i32, mut visit: impl FnMut(i32, i32) -> bool) {
    let Ok(entries) = fs::read_dir("/proc") else {
        return;
    };
    let mut ids: Vec<i32> = entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect();
    ids.sort_unstable_by_key(|id| id.wrapping_sub(root) as u32);
    let mut pending = BTreeMap::<i32, Vec<i32>>::new();
    let mut known = BTreeSet::from([root]);
    for id in ids {
        let Some(parent) = parent_pid(id).filter(|&p| p > 1) else {
            continue;
        };
        pending.entry(parent).or_default().push(id);
        if !known.contains(&parent) {
            continue;
        }
        let mut todo = vec![parent];
        while let Some(p) = todo.pop() {
            for child in pending.remove(&p).unwrap_or_default() {
                if visit(p, child) {
                    known.insert(child);
                    todo.push(child);
                }
            }
        }
    }
}

pub(super) fn kill_descendants(root: i32) {
    let mut stopped = Vec::new();
    let mut stop = |parent, child| {
        let Some(fd) = stop_child(parent, child) else {
            return false;
        };
        stopped.push(fd);
        true
    };
    let mut todo = vec![root];
    while let Some(parent) = todo.pop() {
        let Some(children) = task_children(parent) else {
            scan(root, stop);
            break;
        };
        todo.extend(
            children
                .into_iter()
                .filter(|&id| id > 1 && stop(parent, id)),
        );
    }
    for fd in stopped.iter().rev() {
        signal(fd, libc::SIGKILL);
    }
}

#[test]
fn fallback_finds_a_child_but_rejects_an_unrelated_parent() {
    let mut child = std::process::Command::new("sleep")
        .arg("5")
        .spawn()
        .unwrap();
    let pid = child.id() as i32;
    let parent = std::process::id() as i32;
    let mut found = false;
    scan(parent, |p, c| {
        found |= p == parent && c == pid;
        false
    });
    let unrelated = stop_child(pid, pid);
    let _ = child.kill();
    let _ = child.wait();
    assert!(found);
    assert!(unrelated.is_none());
}

#[test]
fn command_reaps_its_background_helper_and_preserves_other_children() {
    use std::process::Command;
    let _reaper = Reaper::enter();
    let dir = tempfile::tempdir().unwrap();
    let mut other = Command::new("sh").args(["-c", "exit 7"]).spawn().unwrap();
    let mut cmd = Command::new("sh");
    cmd.current_dir(dir.path())
        .args(["-c", "sleep 5 & echo $! > helper"]);
    assert_eq!(
        super::spawn(&mut cmd, std::time::Duration::from_secs(2)),
        Ok(0)
    );
    let pid = fs::read_to_string(dir.path().join("helper"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(other.wait().unwrap().code(), Some(7));
    assert!(parent_pid(pid).is_none());
}
