//! One trusted, immutable directory per checkpoint. The index is written last.
use crate::{Config, Result, fresh_file, private_checkpoint_parent};
use applecider::{Filter, relay::RelayIdentity, sdk::HistoryGap};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

const RECORD_BYTES: usize = 16 * 1024;
const INDEX_BYTES: u64 = 64 * 1024;
const MAX_GAPS: usize = 1000;

#[derive(Debug)]
pub(crate) struct Gaps {
    primary: RelayIdentity,
    query: Filter,
    pub seconds: BTreeSet<u64>,
    pub restored: bool,
    pub output: Option<PathBuf>,
}

impl Gaps {
    pub fn start(config: &Config, revision: u64) -> Result<Option<Self>> {
        if config.gaps_in.is_none() && config.gaps_out.is_none() {
            return Ok(None);
        }
        let mut gaps = Self {
            primary: RelayIdentity::try_new(&config.relays[0])?,
            query: config
                .history
                .as_ref()
                .ok_or("missing history scope")?
                .query
                .clone(),
            seconds: BTreeSet::new(),
            restored: config.gaps_in.is_some(),
            output: config.gaps_out.clone(),
        };
        if let Some(dir) = &config.gaps_in {
            let checkpoint = config
                .checkpoint_in
                .as_deref()
                .ok_or("missing checkpoint")?;
            gaps.load(dir, checkpoint, revision)
                .map_err(|e| format!("cannot restore history gaps: {e}"))?;
        }
        if let Some((second, _, _)) = config.history.as_ref().and_then(|h| h.selected)
            && !gaps.seconds.contains(&second)
        {
            return Err("requested second is not a restored gap".into());
        }
        Ok(Some(gaps))
    }

    pub fn report(
        &self,
        out: &mut impl crate::output::Output,
        urls: &[String],
        scope: crate::history::Options,
    ) -> Result<Option<crate::history::GapRepair>> {
        let mut work = Vec::new();
        let mut retry = None;
        for &second in &self.seconds {
            let mut pending = Filter {
                since: Some(second),
                until: Some(second),
                ..self.query.clone()
            };
            let mut target = None;
            if let Some((chosen, size, i)) = scope.selected
                && chosen == second
            {
                let gap = HistoryGap::new(self.primary.clone(), self.query.clone(), second)?;
                pending = gap.filter(size);
                target = Some(&urls[i]);
                retry = Some((work.len(), i, size, pending.clone()));
            }
            let job = json!({"second":second,"primary_relay":urls[0],"resolved":false,
                "repair_relay":target,"pending":pending,"status":if target.is_some() {"pending"} else {"restored"}});
            crate::emit(out, json!({"type":"history-gap","work":job}))?;
            work.push(job);
        }
        if let Some((index, target, size, query)) = retry {
            return Ok(Some(crate::history::GapRepair {
                primary: urls[0].clone(),
                target,
                url: urls[target].clone(),
                query,
                size,
                work,
                index,
                budget: scope.requests,
                duration: scope.deadline,
            }));
        }
        crate::emit(
            out,
            json!({"type":"history-end","relay":urls[0],"end":"restored",
            "requests":0,"request_budget":0,"counters":{},"counters_complete":true,
            "primary_pending":null,"unresolved_repairs":work,"complete":false}),
        )?;
        Ok(None)
    }

    fn index(&self, path: &Path, revision: u64) -> Result<Vec<u8>> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file() {
            return Err("history gaps require a regular checkpoint".into());
        }
        let bytes = serde_json::to_vec(&json!({
            "version":1, "primary":self.primary, "query":self.query, "seconds":self.seconds,
            "checkpoint":{"name":path.file_name().ok_or("missing filename")?.as_bytes(),
                          "device":meta.dev(), "inode":meta.ino(), "revision":revision}
        }))?;
        if bytes.len() as u64 > INDEX_BYTES {
            return Err("history gap index exceeds 64 KiB".into());
        }
        Ok(bytes)
    }

    fn load(&mut self, dir: &Path, path: &Path, revision: u64) -> Result<()> {
        private_checkpoint_parent(dir)?;
        let meta = fs::symlink_metadata(dir)?;
        if !meta.is_dir() || meta.mode() & 0o077 != 0 {
            return Err("history gaps require a private directory".into());
        }
        let index = dir.join("index.json");
        if !fs::symlink_metadata(&index)?.is_file() {
            return Err("expected a regular history gap index".into());
        }
        let mut bytes = Vec::new();
        File::open(index)?
            .take(INDEX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > INDEX_BYTES {
            return Err("history gap index exceeds 64 KiB".into());
        }
        let value: Value = serde_json::from_slice(&bytes)?;
        let seconds = value["seconds"]
            .as_array()
            .ok_or("missing history gap list")?;
        if seconds.len() > MAX_GAPS {
            return Err("too many history gaps".into());
        }
        for second in seconds {
            self.seconds
                .insert(second.as_u64().ok_or("invalid history gap second")?);
        }
        // Require the exact encoding we wrote, including sorted, unique seconds.
        if bytes != self.index(path, revision)? {
            return Err("history gap index does not match checkpoint and query".into());
        }
        for &second in &self.seconds {
            self.check(&dir.join(format!("{second}.json")), second)?;
        }
        // All required files exist. Reject extras without collecting unbounded names.
        for (i, entry) in fs::read_dir(dir)?.enumerate() {
            entry?;
            if i > self.seconds.len() {
                return Err("unexpected history gap directory entry".into());
            }
        }
        Ok(())
    }

    fn check(&self, path: &Path, second: u64) -> Result<()> {
        if !fs::symlink_metadata(path)?.is_file() {
            return Err("expected a regular history gap file".into());
        }
        let gap = HistoryGap::load(path, RECORD_BYTES, &self.primary, &self.query)?;
        if gap.second() != second {
            return Err("wrong history gap second".into());
        }
        Ok(())
    }

    pub fn save(&self, dir: &Path, path: &Path, store: &crate::EventStore) -> Result<()> {
        self.write_records(dir)
            .map_err(|e| format!("history gap save failed before checkpoint: {e}"))?;
        store
            .save_checkpoint(path, crate::MAX_CACHE_BYTES as usize)
            .map_err(|e| format!("history gaps written without index, checkpoint error: {e}"))?;
        self.finish(dir, path, store.revision()).map_err(|e| {
            format!("checkpoint published but history gap index finalization failed: {e}").into()
        })
    }

    fn write_records(&self, dir: &Path) -> Result<()> {
        fresh_file(dir, "history gaps")?;
        fs::DirBuilder::new().mode(0o700).create(dir)?;
        for &second in &self.seconds {
            let gap = HistoryGap::new(self.primary.clone(), self.query.clone(), second)?;
            let record = dir.join(format!("{second}.json"));
            if let Err(e) = gap.save(&record, RECORD_BYTES) {
                let state = match self.check(&record, second) {
                    Ok(()) => "matching record present".to_owned(),
                    Err(reason) => format!("record not confirmed: {reason}"),
                };
                return Err(record_error(second, e, &state).into());
            }
        }
        Ok(())
    }

    fn finish(&self, dir: &Path, path: &Path, revision: u64) -> Result<()> {
        let bytes = self.index(path, revision)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join("index.json"))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        File::open(dir)?.sync_all()?;
        File::open(
            std::path::absolute(dir)?
                .parent()
                .ok_or("missing gap parent")?,
        )?
        .sync_all()?;
        Ok(())
    }
}

fn record_error(second: u64, error: applecider::store::CheckpointError, state: &str) -> String {
    let detail = match error {
        applecider::store::CheckpointError::Published(e) => {
            format!("gap record published but finalization failed: {e}")
        }
        e => e.to_string(),
    };
    format!("second {second}: {detail} ({state})")
}

#[cfg(test)]
mod tests {
    #[test]
    fn published_gap_record_does_not_imply_checkpoint_publication() {
        let error =
            applecider::store::CheckpointError::Published(std::io::Error::other("sync failed"));
        assert_eq!(
            super::record_error(99, error, "matching record present"),
            "second 99: gap record published but finalization failed: sync failed (matching record present)"
        );
    }
}
