//! Explicit local export only. Signing and publication require a separate host.
use crate::{Result, private_checkpoint_parent, validate_author};
use applecider::event::{ReplyTarget, VerifiedEvent, note_draft, reply_draft};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

#[derive(Debug)]
pub(crate) struct Options {
    pub author: String,
    path: PathBuf,
}

impl Options {
    #[cfg(test)]
    pub(crate) fn test_only(author: &str) -> Self {
        Self {
            author: author.into(),
            path: PathBuf::new(),
        }
    }

    pub fn parse(tui: bool, author: Option<String>, path: Option<PathBuf>) -> Result<Option<Self>> {
        match (author, path) {
            (None, None) => Ok(None),
            (Some(author), Some(path)) if tui => {
                validate_author(&author)?;
                note_draft(author.parse()?, 0, "").pubkey.xonly()?;
                crate::fresh_file(&path, "draft")?;
                let path = std::path::absolute(path)?;
                Ok(Some(Self { author, path }))
            }
            _ => Err("draft export requires --tui, --draft-author and --draft-out".into()),
        }
    }

    // Both outputs start absent. Compare parent identities so relative paths,
    // linked directories and bind mounts cannot alias the same output.
    pub fn check_destination(&self, checkpoint: &std::path::Path) -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        if self.path.file_name() == checkpoint.file_name() {
            let parent = |path: &std::path::Path| -> Result<_> {
                let absolute = std::path::absolute(path)?;
                let meta = fs::metadata(absolute.parent().ok_or("output needs a directory")?)?;
                Ok((meta.dev(), meta.ino()))
            };
            if parent(&self.path)? == parent(checkpoint)? {
                return Err("draft output must differ from checkpoint output".into());
            }
        }
        Ok(())
    }

    pub fn prepare(
        &self,
        root: &VerifiedEvent,
        parent: &VerifiedEvent,
        text: &str,
        time: u64,
    ) -> Result<Vec<u8>> {
        let draft = reply_draft(
            self.author.parse()?,
            time,
            text,
            ReplyTarget { root, parent },
            &[],
        )?;
        let mut bytes = serde_json::to_vec(&draft)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    pub fn save(self, bytes: &[u8]) -> Result<()> {
        private_checkpoint_parent(&self.path)?;
        let parent = self.path.parent().ok_or("draft output needs a parent")?;
        let staging = parent.join(format!(".reply-{}.tmp", std::process::id()));
        if staging == self.path {
            return Err("reserved draft output name".into());
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&staging)?;
        let write = (|| -> std::io::Result<()> {
            file.write_all(bytes)?;
            file.sync_all()?;
            fs::hard_link(&staging, &self.path)
        })();
        let cleanup = fs::remove_file(&staging);
        match (write, cleanup) {
            (Ok(()), Ok(())) => File::open(parent)
                .and_then(|dir| dir.sync_all())
                .map_err(|e| format!("draft saved but directory sync failed: {e}").into()),
            (Err(e), Ok(())) => Err(e.into()),
            (Ok(()), Err(e)) => Err(format!("draft saved but staging cleanup failed: {e}").into()),
            (Err(e), Err(c)) => Err(format!("draft write failed: {e}. Cleanup failed: {c}").into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, symlink},
    };
    #[test]
    fn refuse_checkpoint_aliases_before_editing() {
        let dir = std::env::temp_dir().join(format!("draft-alias-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let link = dir.join("link");
        symlink(&dir, &link).unwrap();
        let author = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        let parse = |draft: &str, checkpoint: &str| {
            crate::Config::parse(
                [
                    "--tui",
                    "--relay",
                    "ws://127.0.0.1:1",
                    "--author",
                    author,
                    "--cache",
                    "cache",
                    "--draft-author",
                    author,
                    "--draft-out",
                    draft,
                    "--checkpoint-out",
                    checkpoint,
                    "--timeout-ms",
                    "10",
                ]
                .map(str::to_owned),
            )
        };
        let draft = dir.join("new");
        let output = draft.to_str().unwrap();
        assert!(parse(output, dir.join("different").to_str().unwrap()).is_ok());
        let child = dir.join("child");
        fs::create_dir(&child).unwrap();
        for alias in [draft.clone(), link.join("new"), child.join("../new")] {
            let Err(error) = parse(output, alias.to_str().unwrap()) else {
                panic!("accepted aliased output");
            };
            assert_eq!(
                error.to_string(),
                "draft output must differ from checkpoint output"
            );
        }
        fs::remove_dir(child).unwrap();
        assert!(!draft.exists());
        fs::remove_file(link).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
