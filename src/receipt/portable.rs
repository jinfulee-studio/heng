use super::*;
use crate::runner::git;
use serde_json::json;

// 固定 v1 的 Linux 字节序列。同时覆盖目录、可执行文件、旧命令路径和标准正文。
const SOURCE: &str = "ad6fb1a5b1fade56d66eb50c99b9e65aa71069fa3a406bc365adc88593cec012";
const EXAM: &str = "509d7f4310dfccf0ede2c3fafa1f2348dcf0619787716911ebe79b6931e1474e";
const POLICY: &str = "32d92a23b29297fb7bed621f181de8bf93c26c74d1a32f0e27b156c13a517700";
const EVIDENCE: &str = "9166fe390caeff2a3372e993fb3145aceee9eaf89be82bf5c98c25b12c5e483a";

fn fixture(root: &Path) -> Result<Registry> {
    for dir in ["configs", "bin", "test dir", "evals/heng/sample"] {
        fs::create_dir_all(root.join(dir))?;
    }
    let limits = json!({"miss":0.05, "false_alarm":0.05, "why":"test"});
    let registry = json!({
        "schema":"heng/v1",
        "name":{"zh":"示例", "en":"example", "command":"heng"},
        "standard_doc":"spec", "standard_version":1,
        "uses":{"irreversible":limits, "guarded":limits, "remind":limits},
        "tools":[{
            "id":"demo", "kind":"judge", "decides":"test", "use":"guarded",
            "sources":["bin/tool"], "run":["bin/tool"], "deterministic":true,
            "legacy_test":["{root}/test dir/check"], "author":"writer", "owner":"team",
            "exam":"evals/heng/cases.jsonl"
        }]
    });
    let case = concat!(
        r#"{"id":"one","input":"sample","expect":"pass","fault":"normal","#,
        r#""source":"synthetic","sampling":"picked","by":"peer","against":"v1"}"#
    );
    fs::write(root.join("configs/heng.json"), registry.to_string())?;
    fs::write(root.join("evals/heng/cases.jsonl"), case)?;
    fs::write(root.join("evals/heng/sample/data"), "xyz\n")?;
    fs::write(root.join("bin/tool"), "run\n")?;
    fs::write(root.join("test dir/check"), "test\n")?;
    fs::write(root.join("spec"), "rules\n")?;
    Registry::load(root)
}

fn check(v: Version) {
    assert_eq!(v.source_sha256, SOURCE);
    assert_eq!(v.exam_sha256, EXAM);
    assert_eq!(v.registration_sha256, POLICY);
    let review = registered("demo", None, Some(&v));
    assert_eq!(review.evidence_sha256, EVIDENCE);
}

#[test]
fn git_modes_preserve_v1_and_use_working_bytes() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = &tmp.path().canonicalize()?;
    let r = fixture(root)?;
    let t = &r.tools[0];
    git(root, &["init", "-q"])?;
    git(root, &["add", "."])?;
    git(root, &["update-index", "--chmod=+x", "bin/tool"])?;
    let tree = Tree::from_git(root)?;
    check(Version::from_tree(&tree, &r, t)?.0);
    #[cfg(not(unix))]
    check(Version::read(root, &r, t)?.0);

    fs::write(root.join("bin/tool"), "run\r\n")?;
    assert_ne!(sources(&tree, t)?, SOURCE);
    fs::write(root.join("bin/tool"), "run\n")?;
    git(root, &["update-index", "--chmod=-x", "bin/tool"])?;
    assert_ne!(sources(&Tree::from_git(root)?, t)?, SOURCE);
    fs::write(root.join("evals/heng/sample/extra"), "untracked")?;
    assert!(exam(&Tree::from_git(root)?, t).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn native_modes_need_no_index_and_detect_chmod() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir()?;
    let root = &tmp.path().canonicalize()?;
    let r = fixture(root)?;
    let t = &r.tools[0];
    let file = root.join("bin/tool");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755))?;
    check(Version::read(root, &r, t)?.0);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644))?;
    assert_ne!(Version::read(root, &r, t)?.0.source_sha256, SOURCE);
    assert_eq!(relative_bytes(Path::new(r"a\b")).as_ref(), br"a\b");
    Ok(())
}
