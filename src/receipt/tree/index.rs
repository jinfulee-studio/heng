use super::relative_bytes;
use anyhow::{ensure, Context, Result};
use std::{collections::HashMap, path::Path};

// Git 输出以 NUL 分隔，路径可含空格或制表符。只接受精确匹配的普通文件。
// 空值记录冲突、非普通文件和重复项，不能回退到猜测的默认权限。
pub(super) struct Index(HashMap<Vec<u8>, Option<u8>>);

impl Index {
    pub(super) fn read(root: &Path) -> Result<Self> {
        let raw = crate::runner::git(root, &["ls-files", "--stage", "-z"])?;
        Self::parse(&raw)
    }

    fn parse(raw: &[u8]) -> Result<Self> {
        let mut files = HashMap::new();
        ensure!(raw.ends_with(&[0]), "Git 索引为空或不完整");
        for row in raw[..raw.len() - 1].split(|b| *b == 0) {
            let split = row.iter().position(|b| *b == b'\t');
            let tab = split.context("索引缺路径")?;
            let path = &row[tab + 1..];
            ensure!(!path.is_empty(), "索引路径为空");
            let mut fields = std::str::from_utf8(&row[..tab])?.split(' ');
            let mode = fields.next();
            let oid = fields.next().context("索引缺对象编号")?;
            ensure!(
                matches!(oid.len(), 40 | 64)
                    && oid.bytes().all(|b| b.is_ascii_hexdigit())
                    && oid.bytes().any(|b| b != b'0'),
                "索引对象编号无效"
            );
            let bit = match (mode, fields.next(), fields.next()) {
                (Some("100644"), Some("0"), None) => Some(0),
                (Some("100755"), Some("0"), None) => Some(1),
                _ => None,
            };
            files
                .entry(path.to_vec())
                .and_modify(|v| *v = None)
                .or_insert(bit);
        }
        Ok(Self(files))
    }

    pub(super) fn executable(&self, rel: &Path) -> Result<u8> {
        self.0
            .get(relative_bytes(rel).as_ref())
            .copied()
            .flatten()
            .with_context(|| format!("无法从 Git 索引核对执行位 {}", rel.display()))
    }
}

#[test]
fn only_unique_regular_stage_zero_entries_supply_a_mode() -> Result<()> {
    let file = Path::new("dir/tool");
    let oid = "a".repeat(40);
    let record = |mode, stage| format!("{mode} {oid} {stage}\tdir/tool\0");
    for row in [
        record("100755", 2),
        record("120000", 0),
        record("160000", 0),
        record("100644", 0).repeat(2),
    ] {
        assert!(Index::parse(row.as_bytes())?.executable(file).is_err());
    }
    let row = record("100644", 0);
    let index = Index::parse(row.as_bytes())?;
    assert_eq!(index.executable(file)?, 0);
    assert!(index.executable(Path::new("tool")).is_err());
    assert!(Index::parse(row.trim_end_matches('\0').as_bytes()).is_err());
    Ok(())
}
