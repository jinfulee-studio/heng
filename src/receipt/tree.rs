use super::frame;
use anyhow::{ensure, Result};
use sha2::{Digest, Sha256};
use std::{borrow::Cow, fs, path::Path};

#[cfg(any(not(unix), test))]
mod index;

/// 仅转换系统生成的路径。Unix 文件名中的反斜杠和登记表原文都是数据。
pub(super) fn relative_bytes(path: &Path) -> Cow<'_, [u8]> {
    let bytes = path.as_os_str().as_encoded_bytes();
    #[cfg(windows)]
    {
        let mut name = bytes.to_vec();
        for b in &mut name {
            if *b == b'\\' {
                *b = b'/';
            }
        }
        Cow::Owned(name)
    }
    #[cfg(not(windows))]
    Cow::Borrowed(bytes)
}

enum Modes {
    #[cfg(unix)]
    Native,
    #[cfg(any(not(unix), test))]
    Git(index::Index),
}

pub(super) struct Tree<'a> {
    pub(super) root: &'a Path,
    modes: Modes,
}

impl<'a> Tree<'a> {
    pub(super) fn open(root: &'a Path) -> Result<Self> {
        #[cfg(unix)]
        let modes = Modes::Native;
        #[cfg(not(unix))]
        let modes = Modes::Git(index::Index::read(root)?);
        Ok(Self { root, modes })
    }

    #[cfg(test)]
    pub(super) fn from_git(root: &'a Path) -> Result<Self> {
        Ok(Self {
            root,
            modes: Modes::Git(index::Index::read(root)?),
        })
    }

    fn executable(&self, path: &Path) -> Result<u8> {
        match &self.modes {
            #[cfg(unix)]
            Modes::Native => {
                use std::os::unix::fs::PermissionsExt;
                Ok(u8::from(path.metadata()?.permissions().mode() & 0o111 != 0))
            }
            #[cfg(any(not(unix), test))]
            Modes::Git(index) => index.executable(path.strip_prefix(self.root)?),
        }
    }

    pub(super) fn append(&self, hash: &mut Sha256, path: &Path) -> Result<()> {
        ensure!(!path.is_symlink(), "拒绝软链接 {}", path.display());
        if path.is_dir() {
            hash.update(b"D");
            let mut entries = fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
            entries.sort_by_key(|e| e.file_name());
            hash.update((entries.len() as u64).to_le_bytes());
            for e in entries {
                frame(hash, e.file_name().as_encoded_bytes());
                self.append(hash, &e.path())?;
            }
        } else {
            ensure!(path.is_file(), "不是普通文件 {}", path.display());
            hash.update(b"F");
            hash.update([self.executable(path)?]);
            // 索引只提供模式。始终读实际文件，不能用暂存的内容掩盖工作区改动。
            frame(hash, &fs::read(path)?);
        }
        Ok(())
    }

    pub(super) fn digest(&self, path: &Path) -> Result<String> {
        let mut hash = Sha256::new();
        self.append(&mut hash, path)?;
        Ok(format!("{:x}", hash.finalize()))
    }
}
