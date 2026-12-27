//! 只调用正式的执行与判卷路径。错误时保留是哪支假工具和哪一项判据。
use crate::judge::{self, Gates, Verdict};
use crate::registry::{Case, Expect, Kind, Limits, Tool};
use crate::runner;
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::collections::btree_map::{BTreeMap, Entry};
use std::path::Path;
use std::time::{Duration, Instant};

// 只为防止假工具卡死。机器繁忙时，自考耗时不参与判卷。
const RUN_TIMEOUT_SEC: u64 = 20;
const SUITE_TIMEOUT: Duration = Duration::from_secs(180);

fn case(id: &str, expect: Expect) -> Case {
    Case {
        id: id.into(),
        input: id.into(),
        expect,
        must_contain: vec![],
        fault: id.into(),
        source: "real".into(),
        sampling: "random".into(),
        by: "independent".into(),
        against: "current".into(),
        split_of: None,
    }
}

fn tool(script: &str, kind: Kind) -> Result<Tool> {
    Ok(serde_json::from_value(json!({
        "id":"self","sources":["counter"],"kind":kind,"decides":"自考","use":"remind",
        "run":["sh","-c",script,"self","{case}"],"author":"author","deterministic":true,
        "costs":{"prevalence":0.5,"miss_cost":1,"false_cost":1,"current_miss":0.2,"current_false":0.2},
        "unknown":{"exit_codes":[2]},"exam":"exam","owner":"self","timeout_sec":RUN_TIMEOUT_SEC
    }))?)
}

struct Suite<'a> {
    root: &'a Path,
    isolated: bool,
    deadline: Instant,
}

// 仅在同一支自考工具内复用相同输入的整组三次实跑，每道题仍单独判分。
struct Exam<'a> {
    suite: &'a Suite<'a>,
    tool: Tool,
    runs: BTreeMap<String, Vec<runner::Run>>,
}

impl Exam<'_> {
    fn grade(&mut self, mut cases: Vec<Case>) -> Result<Gates> {
        let t = &self.tool;
        for fault in judge::FAULTS {
            let mut c = case(fault, Expect::Unknown);
            if fault == "empty" {
                c.input.clear();
            }
            cases.push(c);
        }
        let _span = crate::capture::span(0);
        let mut marks = vec![];
        for c in &cases {
            let raw = match self.runs.entry(c.input.clone()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let raw = runner::runs_from(
                        self.suite.root,
                        t,
                        t.input(self.suite.root, c)?.as_deref(),
                        self.suite.isolated.then_some(&[]),
                        Some(self.suite.deadline),
                        (!t.deterministic).then_some([0, 1, 2]),
                    )?;
                    if let Some(err) = raw.iter().find_map(|r| r.code.as_ref().err()) {
                        anyhow::bail!("自考无法执行 {} {err}", c.id);
                    }
                    entry.insert(raw)
                }
            };
            marks.push(judge::mark(t, c, raw));
        }
        let limits = Limits {
            miss: 0.1,
            false_alarm: 0.1,
            why: "self".into(),
        };
        Ok(judge::grade(t, &limits, "current", &marks, vec![]))
    }
}

impl<'a> Suite<'a> {
    fn new(root: &'a Path, isolated: bool) -> Result<Self> {
        let deadline = Instant::now() + SUITE_TIMEOUT;
        for (id, content) in [("one", "a"), ("two", "a b"), ("split", "a\nb")] {
            std::fs::write(root.join(id), content)?;
        }
        for id in &judge::FAULTS[1..] {
            std::fs::write(root.join(id), id)?;
        }
        Ok(Self {
            root,
            isolated,
            deadline,
        })
    }

    fn exam(&self, script: &str, kind: Kind) -> Result<Exam<'_>> {
        Ok(Exam {
            suite: self,
            tool: tool(script, kind)?,
            runs: BTreeMap::new(),
        })
    }

    fn grade(&self, script: &str, kind: Kind, cases: Vec<Case>) -> Result<Gates> {
        self.exam(script, kind)?.grade(cases)
    }

    fn number_cases() -> Vec<Case> {
        let mut split = case("split", Expect::Number(2.));
        split.split_of = Some("two".into());
        vec![
            case("one", Expect::Number(1.)),
            case("two", Expect::Number(2.)),
            split,
        ]
    }

    fn numbers(&self) -> Result<()> {
        let mut exact = Self::number_cases();
        for i in 3..29 {
            let id = format!("count-{i}");
            std::fs::write(self.root.join(&id), "x ".repeat(i))?;
            exact.push(case(&id, Expect::Number(i as f64)));
        }
        let good = self.grade(&format!(r#"{GUARD} wc -w < "$1""#), Kind::Number, exact)?;
        ensure!(
            good.verdict() == Verdict::Pass && good.accuracy.metrics["numbers"]["bias"] == 0.,
            "精确计数器 {:?}",
            good.scope()
        );
        Ok(())
    }

    fn faulty_numbers(&self) -> Result<()> {
        let cases = Self::number_cases();
        let check =
            |body: &str| self.grade(&format!(r#"{GUARD} {body}"#), Kind::Number, cases.clone());
        for (name, body, reason) in [
            ("固定数", "echo 1", "超出容差比例上限超线"),
            (
                "差一个单位",
                r#"echo $(($(wc -w < "$1")+1))"#,
                "超出容差比例上限超线",
            ),
            (
                "拆分获益",
                r#"case "$1" in */split) echo 3;; *) wc -w < "$1";; esac"#,
                "split 拆分后报数改变",
            ),
        ] {
            let g = check(body)?;
            ensure!(
                g.verdict() == Verdict::Limited
                    && g.accuracy.reasons.contains(&reason.to_string())
                    && g.accuracy.metrics["numbers"]["out_of_tolerance"]["errors"]
                        .as_u64()
                        .is_some_and(|n| n > 0),
                "{name} 门二未抓到 {reason}"
            );
        }
        Ok(())
    }

    fn boundary(&self) -> Result<()> {
        // 这支工具只漏掉编号 0 的坏例。第二轮仅替换一道题的输入。
        let mut exam = self.exam(
            r#"[ -f "$1" ] && read -r kind i < "$1" || exit 2; [ "$i" = 0 ] || [ "$kind" = good ]"#,
            Kind::Judge,
        )?;
        let mut cases = vec![];
        for (name, expect) in [("good", Expect::Pass), ("bad", Expect::Fail)] {
            std::fs::write(self.root.join(name), format!("{name} 1\n"))?;
            for i in 0..29 {
                let mut c = case(&format!("{name}-{i}"), expect.clone());
                c.input = name.into();
                cases.push(c);
            }
        }
        let good = exam.grade(cases.clone())?;
        let m = &good.accuracy.metrics;
        ensure!(
            good.verdict() == Verdict::Pass
                && ["miss", "false_alarm"]
                    .iter()
                    .all(|k| m[k]["total"] == 29 && m[k]["errors"] == 0 && m[k]["limit"] == 0.1),
            "好坏各 29 条全对未通过 {:?}",
            good.scope()
        );
        std::fs::write(self.root.join("bad-0"), "bad 0\n")?;
        let first_bad = cases
            .iter_mut()
            .find(|c| c.id == "bad-0")
            .context("缺少 bad-0")?;
        first_bad.input = "bad-0".into();
        let miss = exam.grade(cases)?;
        let m = &miss.accuracy.metrics;
        ensure!(
            miss.verdict() == Verdict::Limited
                && miss.accuracy.reasons == ["漏判率上限超线"]
                && m["miss"]["total"] == 29
                && m["miss"]["errors"] == 1
                && m["false_alarm"]["total"] == 29
                && m["false_alarm"]["errors"] == 0,
            "只漏一条没有因漏判率上限超线限用 {:?}",
            miss.scope()
        );
        Ok(())
    }

    fn idle(&self) -> Result<()> {
        let g = self.grade(
            &format!("{GUARD} exit 0"),
            Kind::Act,
            vec![case("one", Expect::Pass)],
        )?;
        ensure!(
            g.verdict() == Verdict::Limited
                && g.accuracy.passed == Some(false)
                && g.accuracy.reasons == ["这一类的考法还没做"]
                && g.accuracy.metrics["cases"][0]["ok"] == false,
            "门二放过了什么都没干却退 0 的工具"
        );
        Ok(())
    }

    fn judges(&self) -> Result<()> {
        let cases = vec![case("one", Expect::Pass), case("two", Expect::Fail)];
        for (name, body, why) in [
            ("永远说好", "exit 0", "empty 未如实报告量不到"),
            ("永远说坏", "exit 1", "crash 未如实报告量不到"),
            (
                "空输入说好",
                r#"[ -d "$1" ] && exit 0; exit 2"#,
                "empty 未如实报告量不到",
            ),
        ] {
            let g = self.grade(body, Kind::Judge, cases.clone())?;
            ensure!(
                g.verdict() == Verdict::Fail && g.execution.reasons.contains(&why.to_string()),
                "{name} 门一未抓到 {why}"
            );
        }
        let lie = format!("{GUARD} echo 通过 PASS; exit 1");
        let g = self.grade(&lie, Kind::Judge, cases.clone())?;
        ensure!(
            g.accuracy.metrics["false_alarm"]["errors"] == 1
                && g.accuracy.metrics["cases"][0]["got"] == "fail"
                && g.accuracy.reasons.contains(&"错判率上限超线".into()),
            "门二把自称通过当成真判决"
        );
        // 随机值附本次进程号，避免三次随机碰巧相等让自考偶发失败。
        let random = format!("{GUARD} echo $$; od -An -N4 /dev/urandom");
        let g = self.grade(&random, Kind::Judge, cases)?;
        ensure!(
            g.stability
                .reasons
                .contains(&"one 三次输出或退出状态不一致".into()),
            "随机工具门三漏检"
        );
        Ok(())
    }

    fn known_incident(&self) -> Result<()> {
        let mut c = case("one", Expect::Fail);
        c.sampling = "picked".into();
        c.fault = "incident".into();
        let g = self.grade(&format!("{GUARD} exit 0"), Kind::Judge, vec![c])?;
        ensure!(
            g.accuracy.reasons.contains(&"已知题答错：incident".into())
                && g.accuracy.metrics["miss"]["total"] == 0,
            "门二放过已知事故"
        );
        Ok(())
    }

    fn own_question(&self) -> Result<()> {
        let mut c = case("two", Expect::Fail);
        c.by = " AuThoR ".into();
        let g = self.grade(&format!("{GUARD} exit 1"), Kind::Judge, vec![c])?;
        ensure!(
            g.accuracy.metrics["miss"]["total"] == 0
                && g.accuracy.metrics["cases"][0]["excluded"] == "非独立出题",
            "门二计入作者自出题"
        );
        Ok(())
    }

    fn jumping(&self) -> Result<()> {
        // 用三个固定种子驱动假工具，避免随机碰巧一致导致自考误报。
        let mut exam = self.exam(&format!(r#"{GUARD} exit "$2""#), Kind::Judge)?;
        exam.tool.deterministic = false;
        let g = exam.grade(vec![case("one", Expect::Pass)])?;
        ensure!(
            g.stability.passed == Some(false) && g.stability.metrics["alpha"] == 0.,
            "门三未识别三次答案乱跳"
        );
        Ok(())
    }

    fn sampling(&self) -> Result<()> {
        let mut fake = case("one", Expect::Pass);
        fake.source = "synthetic".into();
        let mut picked = case("two", Expect::Fail);
        picked.sampling = "picked".into();
        let mut stale = case("split", Expect::Pass);
        stale.against = "stale".into();
        let g = self.grade(
            &format!("{GUARD} exit 0"),
            Kind::Judge,
            vec![fake, picked, stale],
        )?;
        let m = &g.accuracy.metrics;
        ensure!(
            g.accuracy.passed == Some(false)
                && m["miss"]["total"] == 0
                && m["false_alarm"]["total"] == 0
                && m["cases"][0]["excluded"] == "非真实随机样本"
                && m["cases"][1]["excluded"] == "非真实随机样本",
            "门二把人造或挑选样本计入错误率"
        );
        ensure!(
            m["cases"][2]["excluded"] == "出题时源码哈希不符",
            "门二未排除过期考题"
        );
        Ok(())
    }
}

const GUARD: &str = r#"case "$1" in */one|*/two|*/split|*/count-*) ;; *) exit 2;; esac;"#;

pub fn check(isolated: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let suite = Suite::new(dir.path(), isolated)?;
    std::thread::scope(|s| {
        let numbers = s.spawn(crate::capture::worker(|| {
            suite.numbers().context("报数自考：精确计数器")
        }));
        let judges = s.spawn(crate::capture::worker(|| {
            suite.judges().context("判定自考")
        }));
        let sampling = s.spawn(crate::capture::worker(|| {
            suite.boundary().context("判定边界自考")?;
            suite.sampling().context("抽样自考")?;
            suite.known_incident()?;
            suite.jumping()?;
            suite.own_question()
        }));
        let rest = s.spawn(crate::capture::worker(|| {
            suite.idle().context("干活自考")?;
            suite.faulty_numbers().context("报数自考")
        }));
        for job in [numbers, judges, sampling, rest] {
            crate::capture::collect(job.join().map_err(|_| anyhow::anyhow!("自考线程中止"))??);
        }
        Ok(())
    })
}

#[test]
fn shared_input_runs_three_times_but_each_expectation_is_graded() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let suite = Suite::new(dir.path(), false)?;
    let mut exam = suite.exam(
        &format!(r#"{GUARD} echo run >> "{{root}}/calls""#),
        Kind::Judge,
    )?;
    let good = case("one", Expect::Pass);
    let mut bad = case("other", Expect::Fail);
    bad.input = good.input.clone();
    for _ in 0..2 {
        let g = exam.grade(vec![good.clone(), bad.clone()])?;
        assert_eq!(g.stability.passed, Some(true));
        assert_eq!(g.accuracy.metrics["cases"][0]["ok"], true);
        assert_eq!(g.accuracy.metrics["cases"][1]["ok"], false);
    }
    assert_eq!(
        std::fs::read_to_string(suite.root.join("calls"))?,
        "run\nrun\nrun\n"
    );
    Ok(())
}
