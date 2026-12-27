#!/usr/bin/env python3
"""衡台 v1.1 的独立断网自考。Linux，Python 3.10+，Git，Rust 和 rustfmt，bwrap，strace。

python3 -B clean_bench.py --root OLD_GIT --candidate NEW_GIT --out NEW_DIRECTORY
python3 -B clean_bench.py --verify NEW_DIRECTORY

只测 cargo package --locked 验证生成的调试程序。每次重建重新取证。
20 对按 AB、BA 交替。四层取排序后第 10、19 项，任一增加均交由正式准入判定。
返回 0 表示正式通过，1 表示正式未通过，2 表示取证不完整或核验失败。
"""
import argparse
import ast
import base64
from collections import Counter
from datetime import datetime, timezone
import gzip
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import resource
import shutil
import statistics
import subprocess as sp
import sys
import tarfile
import tempfile
import time
import traceback

BASE = "d9ee5c9b65849a6af85c51a9a132a246402762bb"
WORKLOAD = "93b3a3d155cdf4a3760a4d6029a9b4bd78bee2c8ba8ce887a883d44e419b3abd"
LEVELS = ("global", "module", "component", "atom")
ORDER = ["AB", "BA"] * 10
COUNTS = dict(zip(LEVELS, (1, 16, 118, 354)))
AXES = ["验收者", "自考", "断网合成题"]
BASELINE = Path("evals/heng/optimization/baseline/@heng.json")
CANDIDATE = Path("evals/heng/optimization/candidate/@heng.json")
PACKAGE = "heng-engine-1.1.0"
TESTS = (
    "contracts::failed_launch_signal_and_timeout_never_count_as_catches",
    "contracts::each_question_and_repeat_starts_with_a_clean_home",
    "selfcheck::shared_input_runs_three_times_but_each_expectation_is_graded",
    "runner::linux::command_reaps_its_background_helper_and_preserves_other_children",
    "capture::worker_timings_are_added_to_the_calling_thread",
    "tests::four_unknown_probes_require_a_declaration_and_honest_answers",
)
PROBES = (
    ("selfcheck.rs", "let suite = Suite::new(dir.path(), isolated)?;"),
    ("selfcheck.rs", "let _span = crate::capture::span(0);"),
    ("runner.rs", "let _span = crate::capture::span(1);"),
    ("runner.rs", "let _span = crate::capture::span(2);"),
)
ENV = {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "TZ": "Asia/Bangkok", "TMPDIR": "/tmp"}
SCRIPT = Path(__file__).resolve()


def check(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def read(path):
    return json.loads(path.read_bytes())


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("xb") as f:
        f.write(data)
    path.chmod(0o444)


def save(path, value, verify=False):
    data = (json.dumps(value, ensure_ascii=False, indent=2) + "\n").encode()
    if verify:
        check(data == path.read_bytes(), f"复算不符 {path}")
    else:
        write(path, data)


def utc():
    return datetime.now(timezone.utc).isoformat()


def run(cmd, cwd, env, seconds=240):
    try:
        p = sp.run(cmd, cwd=cwd, env=env, stdin=sp.DEVNULL, capture_output=True,
                   timeout=seconds, text=True, encoding="utf-8", errors="surrogateescape")
        return dict(exit=p.returncode, stdout=p.stdout, stderr=p.stderr)
    except sp.TimeoutExpired as e:
        return dict(exit=None, timeout=seconds, stdout=(e.stdout or b"").decode(errors="replace"),
                    stderr=(e.stderr or b"").decode(errors="replace"))


def cargo(args, src, target, log):
    env = {k: os.environ[k] for k in ("PATH", "HOME", "CARGO_HOME", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN")
           if k in os.environ}
    env.update(CARGO_TARGET_DIR=str(target), LANG="C.UTF-8")
    rec = run(["cargo", *args], src, env, seconds=480)
    save(log, dict(command=["cargo", *args], **rec))
    check(rec["exit"] == 0, f"构建或测试未通过 {log.name}")
    return rec["stdout"]


def package(git, folder, target, commit):
    cargo(["package", "--locked"], git, target, folder / "package.json")
    crate = folder / (PACKAGE + ".crate")
    binary = folder / "heng"
    shutil.copyfile(target / "package" / crate.name, crate)
    shutil.copyfile(target / "debug/heng", binary)
    binary.chmod(0o555)
    crate.chmod(0o444)
    src = target / "package" / PACKAGE
    meta = read(src / ".cargo_vcs_info.json")
    check(meta["git"] == {"sha1": commit} and meta["path_in_vcs"] == "", "包源码版本不符")
    save(folder / "source.json", meta)
    files = sp.check_output(["git", "-C", git, "ls-tree", "-r", "--name-only", commit,
                             "--", "src", "tests", "Cargo.toml", "Cargo.lock", "evals",
                             "configs", "examples"]).decode().splitlines()
    checked = {}
    with tarfile.open(crate, "r:gz") as archive:
        for name in files:
            member = "Cargo.toml.orig" if name == "Cargo.toml" else name
            data = sp.check_output(["git", "-C", git, "show", commit + ":" + name])
            check(data == (src / member).read_bytes() == archive.extractfile(PACKAGE + "/" + member).read(),
                  f"包内容与提交不符 {name}")
            checked[name] = sha(src / member)
    save(folder / "checked.json", checked)
    return src


def validate_capture(record, digest):
    check(record["exit"] == 0, "断网自考失败或超时")
    obj = json.loads(record["stdout"])
    check(obj["candidate_sha256"] == digest and obj["rounds"] == 1
          and obj["subject"] == "@heng" and obj["scope"] == "exam-driver"
          and obj["isolated"] is True and obj["verdicts"] == ["pass"]
          and obj["calls"] == [[16, 118, 354]], "自考工作量、范围、结果或程序不符")
    check([v["layer"] for v in obj["layers"]] == list(LEVELS), "四层顺序不符")
    for layer in obj["layers"]:
        n = layer["p50_us"]
        check(type(n) is int and n > 0 and layer["p95_us"] == n
              and layer["raw_us"] == [n], "计时数据无效")
    return obj


def diagnose(src, folder, work, env, registry):
    # 只在另一份源码上插入观察点，不重新链接被测程序。
    probe = work / ("probe-" + folder.name)
    shutil.copytree(src, probe)
    target = work / ("diag-" + folder.name)
    cargo(["fmt", "--check"], probe, target, folder / "fmt.json")
    tests = cargo(["test", "--locked", "--offline", "--lib", "--", "--test-threads=1",
                   "--exact", *TESTS], probe, target, folder / "tests.json")
    check(all(f"test {name} ... ok" in tests for name in TESTS)
          and "6 passed; 0 failed" in tests, "专项测试不完整")
    for level, (filename, anchor) in zip(LEVELS, PROBES, strict=True):
        path = probe / "src" / filename
        path.chmod(0o644)
        data = path.read_text()
        check(data.count(anchor) == 1, f"无法唯一定位观察点 {level}")
        path.write_text(data.replace(anchor, anchor + f'\n eprintln!("probe::{level}");'))
    source = probe / "src/selfcheck.rs"
    original = source.read_text()
    check("wc -w" in original, "找不到计数依赖")
    for label in ("diagnostic", "broken", "restored"):
        source.write_text(original.replace("wc -w", "missing-counter-for-verification -w")
                          if label == "broken" else original)
        cargo(["build", "--locked", "--offline"], probe, target, folder / (label + "-build.json"))
        binary = target / "debug/heng"
        rec = run([binary, "--root", registry, "capture", "--rounds", "1"], probe, env)
        lines = rec["stderr"].splitlines()
        counts = {level: lines.count("probe::" + level) for level in LEVELS}
        save(folder / (label + ".json"), dict(binary_sha256=sha(binary), counts=counts, **rec))
        if label == "broken":
            check(rec["exit"] == 2 and not rec["stdout"] and "起不来" in rec["stderr"]
                  and "one" in rec["stderr"] and counts["global"] == 1
                  and 1 <= counts["module"] <= 16 and 0 < counts["component"] < 118
                  and counts["atom"] == 3 * counts["component"], "注入故障后未正确拒绝出卷")
        else:
            validate_capture(rec, sha(binary))
            check(counts == COUNTS and len(lines) == sum(COUNTS.values()), "观察点次数或错误输出异常")
    first, bad, last = (read(folder / (n + ".json"))["binary_sha256"]
                        for n in ("diagnostic", "broken", "restored"))
    check(first == last != bad, "恢复后程序与诊断程序不一致")


def trace(folder, work, env, registry):
    prefix = work / ("trace-" + folder.name)
    cmd = ["strace", "-qq", "-ttt", "-T", "-s", "4096", "-ff", "-o", prefix, "-e",
           "trace=clone,clone3,fork,vfork,execve,futex,poll,ppoll,wait4,clock_nanosleep,pidfd_open",
           folder / "heng", "--root", registry, "capture", "--rounds", "1"]
    rec = run(cmd, folder.parent, env)
    save(folder / "serial.json", rec)
    traces = {p.suffix[1:]: p.read_text() for p in sorted(work.glob(prefix.name + ".*"))}
    packed = gzip.compress(json.dumps(traces).encode(), mtime=0)
    write(folder / "trace.json.gz", packed)
    validate_capture(rec, sha(folder / "heng"))
    result, workload = parse_trace(traces, str(folder / "heng"))
    save(folder / "workload.json", workload)
    check(sha(folder / "workload.json") == WORKLOAD, "脚本、样本或种子与旧版不符")
    result.update(candidate_sha256=sha(folder / "heng"), workload_sha256=WORKLOAD,
                  trace_sha256=sha(folder / "trace.json.gz"),
                  dependencies={str(Path(p).resolve()): sha(p) for p in sorted(result["commands"])})
    save(folder / "chains.json", result)


def parse_trace(traces, binary):
    # 同时从 fork/clone 父子关系和题目目录核对成功执行的命令。预检单独核对。
    children, execs, threads = {}, {}, []
    for pid, body in traces.items():
        children[pid], execs[pid] = [], []
        for line in body.splitlines():
            event = re.sub(r" <[0-9.]+>$", "", re.sub(r"^\d+\.\d+ ", "", line))
            child = re.match(r"(?:clone3?|vfork|fork)\(.* = (\d+)$", event)
            if child:
                children[pid].append(child[1])
                if "CLONE_THREAD" in event:
                    threads.append(child[1])
            call = re.match(r'execve\("([^"]+)", (\[.*\]), .* = 0$', event)
            if call:
                execs[pid].append((call[1], ast.literal_eval(call[2])))
    check(len(threads) == len(set(threads)) == 4, "工作线程不等于四个")
    # PID 命名空间内 fork 返回局部编号。只在外层按线程找隔离程序，内部按目录归属。
    totals, workload, groups = [Counter() for _ in threads], Counter(), {}
    as_pid_1 = 0
    for i, tid in enumerate(threads):
        for pid in children[tid]:
            cmd, args = execs[pid][0]
            check(cmd == "/usr/bin/bwrap" and "--unshare-all" in args
                  and "--die-with-parent" in args, "隔离调用异常")
            as_pid_1 += int("--as-pid-1" in args)
            pos = args.index("--bind")
            directory = args[pos + 1]
            check(directory == args[pos + 2] and re.fullmatch(r"/tmp/[^/]+/work", directory),
                  "隔离工作目录不符")
            group = groups.setdefault(directory, [i, 0, 0])
            check(group[0] == i, "题目目录跨线程复用")
            group[1] += 1
            totals[i][cmd] += 1
    commands = Counter()
    for pid, events in execs.items():
        for cmd, args in events:
            commands[cmd] += 1
            if cmd not in ("/usr/bin/sh", "/bin/sh"):
                continue
            check(args[1] == "-c" and args[3] in ("self", "heng"), "脚本命令异常")
            directory = next(re.match(r"^/tmp/[^/]+/work(?=/|$)", a)[0]
                             for a in args if re.match(r"^/tmp/[^/]+/work(?=/|$)", a))
            group = groups[directory]
            counts = totals[group[0]]
            counts[cmd] += 1
            if args[3] == "heng":
                continue
            check(len(args) in (5, 6), "脚本参数异常")
            group[2] += 1
            counts["extra"] += len(children[pid]) + sum(
                p in ("/usr/bin/wc", "/usr/bin/od") for p, _ in events)
            script = args[2].encode("latin1").decode().removeprefix("printf heng-started >&2; ")
            workload[(script, "{work}" + args[4][len(directory):], *args[5:])] += 1
    check(commands.pop(binary) == commands.pop("/bin/true") == 1, "启动、预检次数异常")
    commands["/usr/bin/bwrap"] -= 1
    check(len(groups) == 118 and all(g[1:] == [3, 3] for g in groups.values()), "未完成 118 组三次执行")
    check(commands["/usr/bin/bwrap"] == commands["/usr/bin/sh"] == 354
          and commands["/usr/bin/wc"] == 102 and commands["/usr/bin/od"] == 6
          and sum(t["extra"] for t in totals) == 108
          and sum(sum(t.values()) for t in totals) == sum(commands.values()), "实测执行数不符")
    detail = [dict(argv=k, occurrences=v) for k, v in sorted(workload.items())]
    return dict(workers=totals, hops=max(sum(t.values()) for t in totals), total=sum(commands.values()),
                commands=commands, as_pid_1=as_pid_1, groups=len(groups)), detail


def regions(src):
    def area(file, start="", stop=None):
        path = f"src/{file}.rs"
        data = (src / path).read_text().splitlines()

        def find(prefix):
            return next(i for i, line in enumerate(data) if line.startswith(prefix))

        i, j = find(start), len(data) if stop is None else find(stop)
        check(i < j, f"实现范围异常 {path}")
        return dict(path=path, first=i + 1, last=j,
                    lines=sum(1 for s in data[i:j] if s.strip() and not s.lstrip().startswith("//")))

    atom = [area("runner", "", "pub fn network_isolated"), area("runner", "#[cfg(unix)]", "#[cfg(not(unix))]"),
            area("runner", "fn spawn(", "fn copy_input("), area("runner/linux", "", "#[test]"),
            area("capture", "", "pub(super) fn run(")]
    component = atom + [area("runner", "fn copy_input(", "pub fn runs("),
                        area("runner", "pub fn runs_from(", "pub fn git(")]
    module = component + [area("selfcheck", "struct Suite", "impl<'a> Suite"), area("judge"),
                          area("judge/accuracy"), area("registry"), area("stats")]
    overall = module + [area("selfcheck", "", "struct Suite"), area("selfcheck", "impl<'a> Suite", "#[test]")]
    locations = [(r["path"], j) for r in overall for j in range(r["first"], r["last"] + 1)]
    check(len(set(locations)) == len(locations), "代码范围重叠")
    return overall, module, component, atom


def quality(src, folder):
    # 可读性只核验格式、可定位入口和具名接口，未进行外部人工评审。
    names = ("check", "grade", "runs_from", "execute")
    ports = (["isolated"], ["self", "cases"], ["root", "tool", "src", "isolated", "deadline", "self_check_seeds"],
             ["argv", "cwd", "isolated", "limit"])
    scores = {}
    for i, (level, parts) in enumerate(zip(LEVELS, regions(src), strict=True)):
        filename, anchor = PROBES[i]
        text = (src / "src" / filename).read_text()
        sig = re.search(r"fn " + names[i] + r"\(([^)]*)\)\s*->", text)
        check(sig and text.count(anchor) == 1, f"具名入口异常 {level}")
        args = [item.split(":")[0].strip().split()[-1] for item in sig[1].split(",") if item.strip()]
        check(args == ports[i], f"接口已变化 {level}")
        checks = {
            "readable": read(folder / "fmt.json")["exit"] == 0,
            "testable": read(folder / "tests.json")["exit"] == 0
                        and read(folder / "diagnostic.json")["counts"][level] == COUNTS[level],
            "fault_handling": read(folder / "broken.json")["exit"] == 2,
            "recovery": read(folder / "restored.json")["counts"][level] == COUNTS[level],
        }
        check(all(checks.values()), f"品质检查未通过 {level}")
        scores[level] = dict(checks=checks, quality_pass=all(checks.values()), quality_bp=2500 * sum(checks.values()),
                             interface=args + ["return"], regions=parts, code_lines=sum(p["lines"] for p in parts),
                             maintenance_edits=text.count(anchor), probe_file=filename)
    save(folder / "quality.json", dict(engine=read(folder / "source.json")["git"]["sha1"],
                                      candidate_sha256=sha(folder / "heng"), layers=scores,
                                      scope="自动检查。可读性限于格式、具名接口和可唯一定位的观察点。"))


def usage():
    cpu = resource.getrusage(resource.RUSAGE_CHILDREN)
    stat = Path("/sys/fs/cgroup/cpu.stat").read_text().splitlines()
    return dict(utc=utc(), monotonic_ns=time.monotonic_ns(), load=os.getloadavg(),
                child_user=cpu.ru_utime, child_system=cpu.ru_stime,
                cgroup={k: int(v) for k, v in map(str.split, stat)})


def hashes(out):
    return {str(p.relative_to(out)): sha(p) for p in sorted(out.rglob("*")) if p.is_file()}


def prepare(out, roots, work, env):
    shutil.copyfile(SCRIPT, out / "clean_bench.py")
    commits = {k: sp.check_output(["git", "-C", path, "rev-parse", "HEAD"]).decode().strip()
               for k, path in roots.items()}
    check(commits["A"] == BASE and commits["B"] != BASE, "版本不符或相同")
    os.sched_setaffinity(0, {0, 1, 2, 3})
    affinity = sorted(os.sched_getaffinity(0))
    check(affinity == [0, 1, 2, 3], "需要 CPU 0–3")
    usage()
    versions = {}
    for name in ("cargo", "rustc", "rustfmt", "strace", "bwrap", "git"):
        versions[name] = sp.check_output([name, "--version"]).decode().splitlines()[0]
    # 使用旧包的只读登记。程序、质量副本、计时工作区相互独立。
    sources = {}
    for k in "AB":
        print(utc(), k, "package", commits[k], file=sys.stderr, flush=True)
        folder = out / k
        folder.mkdir()
        sources[k] = package(roots[k], folder, work / ("build-" + k), commits[k])
    registry = sources["A"]
    for path in registry.rglob("*"):
        if path.is_file():
            path.chmod(path.stat().st_mode & ~0o222)
    for k, src in sources.items():
        print(utc(), k, "trace and checks", file=sys.stderr, flush=True)
        folder = out / k
        trace(folder, work, env, registry)
        diagnose(src, folder, work, env, registry)
        quality(src, folder)
    quota = Path("/sys/fs/cgroup/cpu.max")
    lock = dict(created=utc(), commits=commits, order=ORDER, affinity=affinity, env=env, versions=versions,
                os=platform.platform(), quota=quota.read_text().strip() if quota.exists() else None,
                cpu=next((x.partition(":")[2].strip() for x in Path("/proc/cpuinfo").read_text().splitlines()
                          if x.startswith("model name")), platform.machine()),
                binary={k: sha(out / k / "heng") for k in "AB"},
                packages={k: sha(out / k / (PACKAGE + ".crate")) for k in "AB"}, files=hashes(out))
    check(lock["binary"]["A"] != lock["binary"]["B"], "程序摘要相同")
    save(out / "frozen.json", lock)
    return registry, lock


def measure(out, registry, lock):
    seal = sha(out / "frozen.json")
    for i, order in enumerate(["AB"] + ORDER):
        for k in order:
            binary = out / k / "heng"
            check(sha(binary) == lock["binary"][k], "程序已变")
            before = usage()
            rec = run([binary, "--root", registry, "capture", "--rounds", "1"], out, lock["env"])
            after = usage()
            save(out / "raw" / f"{i:02d}-{k}.json",
                 dict(pair=i, phase=k, freeze=seal, before=before, after=after, **rec))
            validate_capture(rec, lock["binary"][k])
            check(sha(binary) == lock["binary"][k], "程序已变")
        print(utc(), i or "warmup", order, file=sys.stderr, flush=True)
    check(seal == sha(out / "frozen.json"), "采样登记已变")
    for name, expected in read(out / "A/checked.json").items():
        path = registry / ("Cargo.toml.orig" if name == "Cargo.toml" else name)
        check(sha(path) == expected, "共用登记或源码已变")


def rank(seq):
    check(len(seq) == 20 and min(seq) > 0, "样本数或读数无效")
    values = sorted(seq)
    return dict(raw_us=seq, p50_us=values[9], p95_us=values[18])


def section(out, lock, k, verify):
    folder = out / k
    digest = lock["binary"][k]
    q = read(folder / "quality.json")
    chain = read(folder / "chains.json")
    check(q["candidate_sha256"] == chain["candidate_sha256"] == sha(folder / "heng") == digest
          and q["engine"] == lock["commits"][k], "品质、追踪与程序不符")
    check(chain["workload_sha256"] == sha(folder / "workload.json") == WORKLOAD
          and chain["trace_sha256"] == sha(folder / "trace.json.gz"), "追踪内容不符")
    validate_capture(read(folder / "serial.json"), digest)
    if verify:
        traces = json.loads(gzip.decompress((folder / "trace.json.gz").read_bytes()))
        result, detail = parse_trace(traces, str(Path(lock["env"]["HOME"]) / k / "heng"))
        check(all(result[key] == chain[key] for key in result), "外部调用复算不符")
        save(folder / "workload.json", detail, True)
    seal = sha(out / "frozen.json")
    samples = {key: [] for key in LEVELS}
    cpu, records = [], {}
    for i in range(21):
        path = f"raw/{i:02d}-{k}.json"
        rec = read(out / path)
        records[path] = sha(out / path)
        check(rec["pair"] == i and rec["phase"] == k and rec["freeze"] == seal, "记录归属错误")
        data = validate_capture(rec, digest)
        if i:
            for layer in data["layers"]:
                samples[layer["layer"]].append(layer["raw_us"][0])
            cpu.append(round(1e6 * sum(rec["after"][a] - rec["before"][a]
                                       for a in ("child_user", "child_system"))))
    layers = {key: rank(seq) for key, seq in samples.items()}
    report = dict(commit=lock["commits"][k], binary_sha256=digest, freeze=seal, records=records,
                  rounds=20, verdicts=["pass"] * 20, calls=[[16, 118, 354]] * 20,
                  layers=layers, cpu_process_including_startup=rank(cpu))
    save(folder / "observed.json", report, verify)
    cells = []
    for key, times in layers.items():
        score = q["layers"][key]
        check(score["quality_pass"] and score["quality_bp"] == 10000 and all(score["checks"].values())
              and len(score["checks"]) == 4, "品质证据不足")
        sample = dict(functional=True, quality_pass=score["quality_pass"], quality_bp=score["quality_bp"],
                      interactions=0, hops=chain["hops"], retries=0, p50_us=times["p50_us"],
                      p95_us=times["p95_us"], input_tokens=0, cached_tokens=0, output_tokens=0,
                      reasoning_tokens=0, code_lines=score["code_lines"], interfaces=len(score["interface"]),
                      dependencies=len(chain["dependencies"]), maintenance_edits=score["maintenance_edits"])
        cells.append(dict(key=AXES + [key], sample=sample))
    return report, cells


def compare(a, b):
    pairs = list(zip(a["raw_us"], b["raw_us"], strict=True))
    lower = sum(100 * y < 95 * x for x, y in pairs)
    higher = sum(100 * y > 105 * x for x, y in pairs)
    delta = {m: b[m] - a[m] for m in ("p50_us", "p95_us")}
    sign = ("lower" if lower >= 17 and max(delta.values()) < 0 else
            "higher" if higher >= 17 and min(delta.values()) > 0 else "unresolved")
    return dict(baseline={m: a[m] for m in delta}, candidate={m: b[m] for m in delta},
                delta_us=delta, pairs_lower_by_over_5pct=lower, pairs_higher_by_over_5pct=higher,
                paired_median_change_pct=round(statistics.median((y / x - 1) * 100 for x, y in pairs), 4),
                substantive=sign)


def acceptance(out, lock, reference, candidate, verify):
    if not verify:
        rec = run([out / "B/heng", "--root", out, "accept", "--engine-only", "--json"], out, lock["env"])
        save(out / "accept-run.json", rec)
        write(out / "accept.json", rec["stdout"].encode())
    rec = read(out / "accept-run.json")
    gate = read(out / "accept.json")
    check(rec["stdout"].encode() == (out / "accept.json").read_bytes()
          and gate["scope"] == "engine_only" and len(gate["subjects"]) == 1, "准入报告不符")
    subject = gate["subjects"][0]
    check(subject["subject"] == "@heng" and subject["quality"] == "pass" and subject["compared"] == 4
          and subject["candidate_sha256"] == lock["binary"]["B"] == sha(out / "B/heng")
          and not subject["necessary_costs"], "独立准入范围不符")
    issues, improvements, cells = [], [], []
    for i, (old, new) in enumerate(zip(reference, candidate, strict=True), 1):
        level, state = old["key"][-1], "pass"
        for metric, x in old["sample"].items():
            y = new["sample"][metric]
            change = f"{level}#{i} {metric} {x}→{y}"
            if y < x:
                improvements.append(change)
            elif y > x:
                if metric in ("p50_us", "p95_us") and state != "fail":
                    state = "missing_evidence"
                    change += " 未证明无时延回退"
                else:
                    state = "fail"
                issues.append(change)
        cells.append(dict(index=i, layer=level, status=state))
    check(subject["cells"] == cells and subject["issues"] == issues and subject["improvements"] == improvements
          and gate["accepted"] == gate["engine_accepted"] == (not issues)
          and gate["improved"] == (not issues and any(x.startswith("global#") for x in improvements))
          and rec["exit"] == int(bool(issues)), "准入结果与独立复算不符")
    return gate


def finish(out, verify=False):
    lock = read(out / "frozen.json")
    check(lock["commits"]["A"] == BASE and lock["order"] == ORDER and lock["affinity"] == [0, 1, 2, 3],
          "预定条件不一致")
    for name, value in lock["files"].items():
        check(sha(out / name) == value, f"预登记文件已变 {name}")
    check(len(list((out / "raw").glob("*.json"))) == 42, "原始文件数不符")
    last, load = 0, []
    for i, pair in enumerate(["AB"] + ORDER):
        for k in pair:
            rec = read(out / f"raw/{i:02d}-{k}.json")
            before, after = rec["before"], rec["after"]
            check(last <= before["monotonic_ns"] < after["monotonic_ns"], "执行次序异常")
            last = after["monotonic_ns"]
            throttled = [s["cgroup"].get("throttled_usec") for s in (before, after)]
            load.append([i, k, before["load"], after["load"],
                         None if None in throttled else throttled[1] - throttled[0]])
    a, reference = section(out, lock, "A", verify)
    save(out / BASELINE, dict(version=BASE, roles=[AXES[0]], functions=[AXES[1]],
                              scenarios=[AXES[2]], cells=reference), verify)
    anchor = sha(out / BASELINE)
    save(out / "baseline-lock.json", dict(baseline_sha256=anchor, observed_sha256=sha(out / "A/observed.json"),
                                         binary_sha256=lock["binary"]["A"], freeze=sha(out / "frozen.json")), verify)
    b, candidate = section(out, lock, "B", verify)
    save(out / CANDIDATE, dict(baseline_sha256=anchor, candidate_sha256=lock["binary"]["B"],
                               cells=candidate), verify)
    gate = acceptance(out, lock, reference, candidate, verify)
    check(anchor == sha(out / BASELINE), "基线已变")
    summary = dict(commits=lock["commits"], binary=lock["binary"], packages=lock["packages"],
                   baseline_json=(out / BASELINE).read_text(), candidate_json=(out / CANDIDATE).read_text(),
                   accept_json=(out / "accept.json").read_text(), accept_sha256=sha(out / "accept.json"),
                   script_sha256=sha(out / "clean_bench.py"),
                   freeze=sha(out / "frozen.json"), baseline_sha256=anchor, candidate_file_sha256=sha(out / CANDIDATE),
                   workload_sha256=WORKLOAD, order=ORDER, rounds=20, calls=[16, 118, 354], warmups=2,
                   layers={k: compare(a["layers"][k], b["layers"][k]) for k in LEVELS},
                   cpu_process_including_startup=compare(a["cpu_process_including_startup"],
                                                         b["cpu_process_including_startup"]),
                   accept=gate, load_and_throttled_us=load)
    for k, observed in (("A", a), ("B", b)):
        chain = read(out / k / "chains.json")
        warmup = read(out / f"raw/00-{k}.json")
        warmup_us = [p["raw_us"][0] for p in json.loads(warmup["stdout"])["layers"]]
        summary[k] = dict(records=observed["records"], raw_us={n: observed["layers"][n]["raw_us"] for n in LEVELS},
                          warmup_us=warmup_us, cpu_us=observed["cpu_process_including_startup"]["raw_us"],
                          trace_sha256=chain["trace_sha256"], hops=chain["hops"], total=chain["total"],
                          workers=[sum(t.values()) for t in chain["workers"]], groups=chain["groups"],
                          as_pid_1=chain["as_pid_1"], commands={Path(n).name + ("_wrapper" if n == "/bin/sh" else ""): v
                                                             for n, v in chain["commands"].items()},
                          quality_sha256=sha(out / k / "quality.json"))
    save(out / "summary.json", summary, verify)
    return 0 if gate["accepted"] else 1


def packed_summary(out):
    raw = (out / "summary.json").read_bytes()
    data = base64.b64encode(gzip.compress(raw, mtime=0)) + b"\n"
    check(len(data) < 16000, "压缩摘要超过传输上限")
    return data


def manifest(out):
    return "".join(f"{h}  {name}\n" for name, h in hashes(out).items() if name != "SHA256SUMS").encode()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("root", "candidate", "out", "verify"):
        parser.add_argument("--" + flag, type=Path)
    args = parser.parse_args()
    if args.verify:
        out = args.verify.resolve()
        check(manifest(out) == (out / "SHA256SUMS").read_bytes(), "文件摘要不匹配")
        check(packed_summary(out) == (out / "summary.b64").read_bytes(), "传输摘要不匹配")
        status = finish(out, verify=True)
        print("verified", 40, "accepted", status == 0)
        return status
    if not all((args.root, args.candidate, args.out)):
        parser.error("需要 --root、--candidate、--out，或单独使用 --verify")
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    try:
        roots = {"A": args.root.resolve(strict=True), "B": args.candidate.resolve(strict=True)}
        with tempfile.TemporaryDirectory(prefix="heng-bench-") as temp:
            registry, lock = prepare(out, roots, Path(temp), dict(ENV, HOME=str(out)))
            measure(out, registry, lock)
            status = finish(out)
    except Exception as exc:
        write(out / "failure.log", traceback.format_exc().encode())
        save(out / "summary.json", dict(incomplete=True, utc=utc(), error=type(exc).__name__,
                                        raw_records=len(list((out / "raw").glob("*.json"))),
                                        failure_sha256=sha(out / "failure.log")))
        print("incomplete", str(exc)[:240], file=sys.stderr)
        status = 2
    encoded = packed_summary(out)
    write(out / "summary.b64", encoded)
    write(out / "SHA256SUMS", manifest(out))
    chunks = [encoded.strip()[i:i+800].decode() for i in range(0, len(encoded.strip()), 800)]
    for i, chunk in enumerate(chunks, 1):
        print(f"HENG_SUMMARY {i:02d}/{len(chunks):02d} {chunk}")
    print("HENG_SUMMARY_SHA256", sha(out / "summary.json"))
    return status


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as error:
        print(type(error).__name__, str(error)[:240], file=sys.stderr)
        sys.exit(2)
