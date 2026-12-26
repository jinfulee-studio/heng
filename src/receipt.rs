use crate::classification::{registered, Classification, Facts};
use crate::judge::{Gates, Verdict};
use crate::registry::{dependency, inside, Case, Registry, Tool};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

fn frame(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn tree(hash: &mut Sha256, path: &Path) -> Result<()> {
    ensure!(!path.is_symlink(), "拒绝软链接 {}", path.display());
    if path.is_dir() {
        hash.update(b"D");
        let mut entries = fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.file_name());
        hash.update((entries.len() as u64).to_le_bytes());
        for e in entries {
            frame(hash, e.file_name().as_encoded_bytes());
            tree(hash, &e.path())?;
        }
    } else {
        ensure!(path.is_file(), "不是普通文件 {}", path.display());
        hash.update(b"F");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            hash.update([u8::from(path.metadata()?.permissions().mode() & 0o111 != 0)]);
        }
        frame(hash, &fs::read(path)?);
    }
    Ok(())
}

pub fn directory_hash(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    tree(&mut hash, path)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn sources(root: &Path, t: &Tool) -> Result<String> {
    let mut hash = Sha256::new();
    for file in &t.sources {
        frame(&mut hash, file.as_bytes());
        tree(&mut hash, &inside(root, &root.join(file))?)?;
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn exam(root: &Path, t: &Tool) -> Result<(String, Vec<Case>)> {
    let (bytes, cases) = t.cases(root)?;
    let mut hash = Sha256::new();
    frame(&mut hash, &bytes);
    for file in &t.legacy_inputs {
        let path = root.join(file);
        if !path.try_exists()? {
            // 旧测试缺件属于门一不可用，不能跳过整场或复用缺件前的结论。
            hash.update(b"missing");
            frame(&mut hash, file.as_bytes());
        } else {
            tree(&mut hash, &inside(root, &path)?)?;
        }
    }
    let cmd = t.legacy_test.as_deref().unwrap_or_default();
    for expanded in crate::runner::expand(cmd, root, root, root) {
        let path = root.join(expanded);
        if path.is_file() {
            let real = path.canonicalize()?;
            if let Ok(rel) = real.strip_prefix(root) {
                frame(&mut hash, rel.as_os_str().as_encoded_bytes());
                tree(&mut hash, &real)?;
            }
        }
    }
    for c in &cases {
        if let Some(input) = t.input(root, c)? {
            tree(&mut hash, &input)?;
        }
    }
    Ok((format!("{:x}", hash.finalize()), cases))
}

fn policy(root: &Path, r: &Registry, t: &Tool) -> Result<String> {
    let doc = inside(root, &root.join(&r.standard_doc))?;
    // 分类事实有独立的摘要，单改分类不作废已有的质量验收。
    let mut registration = t.clone();
    registration.facts = None;
    let bytes = serde_json::to_vec(&(
        registration,
        &r.uses[&t.usage],
        &r.standard_doc,
        directory_hash(&doc)?,
    ))?;
    let mut hash = Sha256::new();
    hash.update(bytes);
    for entry in &t.depends {
        if let Some(file) = dependency(root, entry)? {
            frame(&mut hash, entry.as_bytes());
            hash.update(Sha256::digest(fs::read(file)?));
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

#[derive(Serialize, Deserialize)]
pub struct Version {
    pub tool_id: String,
    pub source_sha256: String,
    pub exam_sha256: String,
    pub standard_version: u64,
    pub registration_sha256: String,
}

impl Version {
    pub fn read(root: &Path, r: &Registry, t: &Tool) -> Result<(Self, Vec<Case>)> {
        let (exam_sha256, cases) = exam(root, t)?;
        Ok((
            Self {
                tool_id: t.id.clone(),
                source_sha256: sources(root, t)?,
                exam_sha256,
                standard_version: r.standard_version,
                registration_sha256: policy(root, r, t)?,
            },
            cases,
        ))
    }
}

#[derive(Serialize, Deserialize)]
pub struct Receipt<C = Classification> {
    #[serde(flatten)]
    pub version: Version,
    pub verdict: Verdict,
    pub scope: Vec<String>,
    pub gates: Gates,
    pub network: String,
    pub examined_at: String,
    // 旧回执可能没有分类或使用旧格式。读回时仅比较原始 JSON，始终重算当前结论。
    #[serde(default)]
    pub classification: C,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private: Option<crate::private::Summary>,
}

fn path(root: &Path, id: &str) -> PathBuf {
    root.join("evals/heng/results").join(format!("{id}.json"))
}

const NO_ISOLATION: &str = "没隔离，工具看得到考题";

impl<C> Receipt<C> {
    fn current_verdict(self, reasons: &mut Vec<String>) -> Verdict {
        match self.verdict {
            Verdict::Pass | Verdict::Limited if self.network != "已断网" => {
                reasons.push(NO_ISOLATION.into());
                Verdict::Limited
            }
            Verdict::Unexamined => {
                *reasons = self.gates.execution.reasons;
                Verdict::Unexamined
            }
            verdict => verdict,
        }
    }
}

impl Receipt {
    pub fn new(
        version: Version,
        mut gates: Gates,
        isolated: bool,
        private: Option<crate::private::Summary>,
        facts: Option<&Facts>,
    ) -> Result<Self> {
        if !isolated {
            gates.execution.reasons.push(NO_ISOLATION.into());
        }
        let scope = gates.scope();
        Ok(Self {
            classification: registered(&version.tool_id, facts, Some(&version)),
            version,
            private,
            verdict: gates.verdict(),
            scope,
            gates,
            network: if isolated { "已断网" } else { "没断网" }.into(),
            examined_at: OffsetDateTime::now_utc().format(&Rfc3339)?,
        })
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let dest = path(root, &self.version.tool_id);
        let dir = dest.parent().unwrap();
        for p in ["evals", "evals/heng", "evals/heng/results"] {
            ensure!(!root.join(p).is_symlink(), "结果目录不能是软链接");
        }
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut tmp, self)?;
        writeln!(tmp)?;
        tmp.as_file().sync_all()?;
        tmp.persist(dest)?;
        Ok(())
    }
}

#[derive(Serialize)]
pub struct Status {
    pub tool_id: String,
    pub verdict: String,
    pub reasons: Vec<String>,
    #[serde(skip)]
    pub current: bool,
    #[serde(skip)]
    pub private_examined: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
    pub source_sha256: Option<String>,
    pub exam_sha256: Option<String>,
    pub classification: Classification,
    pub classification_current: bool,
}

pub fn status(root: &Path, r: &Registry, t: &Tool, private_hash: Option<&str>) -> Result<Status> {
    let source_sha256 = sources(root, t).ok();
    let exam_sha256 = exam(root, t).ok().map(|(hash, _)| hash);
    let registration_sha256 = policy(root, r, t)?;
    let version = source_sha256
        .as_ref()
        .zip(exam_sha256.as_ref())
        .map(|(source, exam)| Version {
            tool_id: t.id.clone(),
            source_sha256: source.clone(),
            exam_sha256: exam.clone(),
            standard_version: r.standard_version,
            registration_sha256: registration_sha256.clone(),
        });
    let classification = registered(&t.id, t.facts.as_ref(), version.as_ref());
    let mut classification_current = false;
    let mut current = false;
    let mut private_examined = false;
    let mut note = None;
    let mut reasons = vec![];
    let mut verdict = "unexamined".to_string();
    let result = path(root, &t.id);
    if !result.try_exists()? {
        reasons.push("没考".into());
    } else if let Some(old) = fs::read(&result)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Receipt<serde_json::Value>>(&bytes).ok())
    {
        if let Some(p) = &old.private {
            private_examined = private_hash == Some(p.sha256.as_str());
            match private_hash {
                None => note = Some("含私有考题，本机没有复算"),
                Some(hash) if hash != p.sha256 => reasons.push("私有考题变了".into()),
                _ => (),
            }
        }
        let v = &old.version;
        if v.tool_id != t.id || old.verdict != old.gates.verdict() {
            reasons.push("结果文件不一致".into());
        }
        if source_sha256.as_ref() != Some(&v.source_sha256) {
            reasons.push("源码变了".into());
        }
        if exam_sha256.as_ref() != Some(&v.exam_sha256) {
            reasons.push("考题变了".into());
        }
        if v.standard_version != r.standard_version {
            reasons.push("标准变了".into());
        }
        if v.registration_sha256 != registration_sha256 {
            reasons.push("用途或登记变了".into());
        }
        if reasons.is_empty() {
            classification_current = old.classification == serde_json::to_value(&classification)?;
            let effective = old.current_verdict(&mut reasons);
            current = effective != Verdict::Unexamined;
            verdict = serde_json::to_value(effective)?
                .as_str()
                .unwrap()
                .to_string();
        }
    } else {
        reasons.push("结果文件损坏".into());
    }
    Ok(Status {
        tool_id: t.id.clone(),
        classification,
        classification_current,
        verdict,
        current,
        private_examined,
        note,
        reasons,
        source_sha256,
        exam_sha256,
    })
}
