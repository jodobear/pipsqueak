//! Read one trusted immutable private fixture generation. No route or save API.
use crate::{MAX_CACHE_BYTES, Result, STORE_EVENTS};
use applecider::{Filter, store::EventStore, streams::Capacity};
use bitcoin_hashes::Sha256;
use serde::Deserialize;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const META_BYTES: u64 = 64 * 1024;

/// Offline input is separate from network configuration. Only terminal reading.
#[derive(Debug)]
pub struct Options {
    directory: PathBuf,
}
impl Options {
    /// Match option positions, preserving an ordinary option value named `--offline`.
    pub fn requested(args: &[String]) -> bool {
        let mut args = args.iter();
        while let Some(flag) = args.next() {
            if flag == "--offline" {
                return true;
            }
            if !matches!(flag.as_str(), "--tui" | "--history-manual") {
                args.next();
            }
        }
        false
    }
    /// Accept exactly one private directory and the explicit terminal option.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut args = args.into_iter();
        let mut directory = None;
        let mut tui = false;
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--offline" if directory.is_none() => {
                    directory = Some(PathBuf::from(
                        args.next().ok_or("offline directory required")?,
                    ))
                }
                "--tui" if !tui => tui = true,
                _ => return Err("offline accepts only --offline DIR --tui".into()),
            }
        }
        if !tui {
            return Err("offline requires --tui".into());
        }
        Ok(Self {
            directory: directory.ok_or("offline directory required")?,
        })
    }
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    name: String,
    device: u64,
    inode: u64,
    sha256: String,
    revision: u64,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    authors: Vec<String>,
    kinds: Vec<u64>,
    since: u64,
    until: u64,
    limit: usize,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Gap {
    version: u64,
    primary: String,
    query: Query,
    second: u64,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    fixture_version: u64,
    binding: Binding,
    owner: String,
    authors: Vec<String>,
    saved_at: u64,
    time_basis: String,
    stale: bool,
    network_permission: bool,
    coverage: String,
    gaps: Vec<Gap>,
}

#[derive(Debug, PartialEq, Eq)]
struct Identity {
    device: u64,
    inode: u64,
    size: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl Identity {
    fn of(meta: &fs::Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
            mode: meta.mode(),
            uid: meta.uid(),
            gid: meta.gid(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}
struct Opened {
    path: PathBuf,
    file: File,
    identity: Identity,
    bytes: Vec<u8>,
    limit: u64,
}
impl Opened {
    fn read(path: PathBuf, limit: u64) -> Result<Self> {
        Self::read_after_named(path, limit, |_| Ok(()))
    }
    fn read_after_named(
        path: PathBuf,
        limit: u64,
        after_named: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<Self> {
        let named = fs::symlink_metadata(&path)?;
        if !named.is_file() || named.mode() & 0o077 != 0 || named.len() > limit {
            return Err("offline file must be private, regular and bounded".into());
        }
        after_named(&path)?;
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(
                (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32,
            )
            .open(&path)?;
        let metadata = file.metadata()?;
        if Identity::of(&named) != Identity::of(&metadata) {
            return Err("offline file identity changed while opening".into());
        }
        if !metadata.is_file() || metadata.mode() & 0o077 != 0 || metadata.len() > limit {
            return Err("offline file must be private, regular and bounded".into());
        }
        let mut bytes = Vec::new();
        (&mut file).take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err("offline input exceeds byte limit".into());
        }
        let opened = Self {
            path,
            file,
            identity: Identity::of(&metadata),
            bytes,
            limit,
        };
        opened.check()?;
        Ok(opened)
    }
    fn check(&self) -> Result<()> {
        let named = fs::symlink_metadata(&self.path)?;
        if Identity::of(&named) != self.identity
            || Identity::of(&self.file.metadata()?) != self.identity
        {
            return Err("offline file identity changed".into());
        }
        Ok(())
    }
    fn bytes_unchanged(&mut self) -> Result<()> {
        self.check()?;
        self.file.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::new();
        (&mut self.file)
            .take(self.limit + 1)
            .read_to_end(&mut bytes)?;
        if bytes != self.bytes {
            return Err("offline file bytes changed".into());
        }
        self.check()
    }
}
/// Validated snapshot. Held files keep the opened generation identifiable.
pub struct Loaded {
    pub(crate) store: EventStore,
    pub(crate) info: Info,
    state: Opened,
    metadata: Opened,
    directory: PathBuf,
    parent: File,
    parent_identity: Identity,
}
#[derive(Clone)]
pub(crate) struct Info {
    pub owner: String,
    pub saved_at: u64,
    pub time_basis: String,
    pub gaps: usize,
    pub coverage: String,
}
impl Loaded {
    pub(crate) fn check_unchanged(&mut self) -> Result<()> {
        // Name replacement is a file-identity refusal even when it also changed
        // the containing directory. Keep the opened handles through this check.
        self.state.check()?;
        self.metadata.check()?;
        let named = fs::symlink_metadata(&self.directory)?;
        if !named.is_dir()
            || Identity::of(&named) != self.parent_identity
            || Identity::of(&self.parent.metadata()?) != self.parent_identity
        {
            return Err("offline directory identity changed".into());
        }
        self.state.bytes_unchanged()?;
        self.metadata.bytes_unchanged()?;
        Ok(())
    }
    pub(crate) fn page(&self) -> Result<applecider::store::Timeline> {
        Ok(self.store.timeline(
            &Filter {
                authors: Some(vec![self.info.owner.clone()]),
                kinds: Some(vec![1]),
                ..Default::default()
            },
            Capacity::new(STORE_EVENTS)?,
        ))
    }
}
/// Validate before terminal setup. Inputs must remain trusted and immutable.
/// Identity checks refuse observed changes, not adversarial concurrent writers.
pub fn load(options: &Options) -> Result<Loaded> {
    let directory = std::path::absolute(&options.directory)?;
    let named = fs::symlink_metadata(&directory)?;
    if !named.is_dir() || named.mode() & 0o077 != 0 {
        return Err("offline requires a trusted private directory".into());
    }
    let parent = OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::DIRECTORY).bits() as i32)
        .open(&directory)?;
    let parent_identity = Identity::of(&named);
    if Identity::of(&parent.metadata()?) != parent_identity {
        return Err("offline directory changed while opening".into());
    }
    let metadata = Opened::read(directory.join("metadata.json"), META_BYTES)?;
    // Check shape, then deserialize original bytes to preserve duplicate checks.
    let shape: serde_json::Value = serde_json::from_slice(&metadata.bytes)?;
    if !shape.is_object()
        || !shape["binding"].is_object()
        || !shape["gaps"].as_array().is_some_and(|gaps| {
            gaps.iter()
                .all(|gap| gap.is_object() && gap["query"].is_object())
        })
    {
        return Err("offline metadata records must be objects".into());
    }
    let meta: Metadata = serde_json::from_slice(&metadata.bytes)?;
    if meta.fixture_version != 0
        || !meta.stale
        || meta.network_permission
        || !matches!(meta.coverage.as_str(), "unknown" | "unresolved")
        || meta.saved_at == 0
    {
        return Err("unsupported offline metadata policy".into());
    }
    crate::validate_author(&meta.owner)?;
    nostr::key::PublicKey::from_hex(&meta.owner)?.xonly()?;
    if meta.authors != [meta.owner.clone()] {
        return Err("offline fixture scope must contain only its owner".into());
    }
    if !meta.time_basis.chars().any(|ch| {
        !ch.is_whitespace() && unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0) > 0
    }) || meta.time_basis.len() > 256
        || crate::terminal_text(&meta.time_basis, 256) != meta.time_basis
    {
        return Err("invalid offline saved-time basis".into());
    }
    if meta.gaps.len() > 1000
        || meta.gaps.is_empty() && meta.coverage == "unresolved"
        || !meta.gaps.is_empty() && meta.coverage != "unresolved"
    {
        return Err("invalid offline gap policy".into());
    }
    let mut seconds = std::collections::BTreeSet::new();
    for gap in &meta.gaps {
        if gap.version != 1
            || gap.query.authors != meta.authors
            || gap.query.kinds != [1]
            || gap.query.limit == 0
            || gap.query.limit > 1000
            || gap.query.since > gap.second
            || gap.second > gap.query.until
        {
            return Err("invalid offline gap scope".into());
        }
        if gap.primary.len() > 2048 || crate::terminal_text(&gap.primary, 2048) != gap.primary {
            return Err("invalid offline gap primary text".into());
        }
        let primary =
            applecider::relay::RelayIdentity::try_new(&crate::validate_relay(&gap.primary)?)?;
        if !seconds.insert((primary.clone(), gap.second)) {
            return Err("duplicate offline gap identity".into());
        }
        applecider::sdk::HistoryGap::new(
            primary,
            Filter {
                authors: Some(meta.authors.clone()),
                kinds: Some(vec![1]),
                since: Some(gap.query.since),
                until: Some(gap.query.until),
                limit: Some(gap.query.limit),
                ..Default::default()
            },
            gap.second,
        )?;
    }
    let state = Opened::read(directory.join("state"), MAX_CACHE_BYTES)?;
    if meta.binding.name != "state"
        || meta.binding.device != state.identity.device
        || meta.binding.inode != state.identity.inode
        || meta.binding.sha256 != Sha256::hash(&state.bytes).to_string()
    {
        return Err("offline checkpoint generation binding mismatch".into());
    }
    let store = EventStore::load_checkpoint(&state.path, MAX_CACHE_BYTES as usize)?;
    if store.len() > STORE_EVENTS || store.revision() != meta.binding.revision {
        return Err("offline checkpoint count or revision mismatch".into());
    }
    let all_notes = store.timeline(
        &Filter {
            kinds: Some(vec![1]),
            ..Default::default()
        },
        Capacity::new(STORE_EVENTS)?,
    );
    if all_notes
        .events
        .iter()
        .any(|event| event.as_event().pubkey != meta.owner)
    {
        return Err("offline checkpoint contains notes outside fixture scope".into());
    }
    let mut loaded = Loaded {
        store: store.with_event_capacity(Capacity::new(STORE_EVENTS)?),
        info: Info {
            owner: meta.owner,
            saved_at: meta.saved_at,
            time_basis: meta.time_basis,
            gaps: meta.gaps.len(),
            coverage: meta.coverage,
        },
        state,
        metadata,
        directory,
        parent,
        parent_identity,
    };
    loaded.check_unchanged()?;
    Ok(loaded)
}
/// Browse a prevalidated local generation without constructing network config.
pub async fn run(options: Options) -> Result<()> {
    crate::tui::run_offline(load(&options)?).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    const OWNER: &str = "a48380f4cfcc1ad5378294fcac36439770f9c878dd880ffa94bb74ea54a6f243";
    struct Fixture {
        dir: PathBuf,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
    impl Fixture {
        fn new(empty: bool) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "timeline-offline-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
            fs::create_dir(&dir).unwrap();
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
            let mut store = EventStore::new();
            if !empty {
                let event: applecider::event::Event =
                    serde_json::from_str(include_str!("../tests/fixtures/nip13.jsonl")).unwrap();
                assert_eq!(event.pubkey, OWNER);
                store.insert(
                    applecider::event::VerifiedEvent::try_from(event).unwrap(),
                    None,
                    u64::MAX,
                );
            }
            store
                .save_checkpoint(&dir.join("state"), MAX_CACHE_BYTES as usize)
                .unwrap();
            let fixture = Self { dir };
            let state = fixture.dir.join("state");
            let stat = fs::metadata(&state).unwrap();
            let value = json!({"fixture_version":0,"binding":{"name":"state","device":stat.dev(),"inode":stat.ino(),"sha256":Sha256::hash(&fs::read(&state).unwrap()).to_string(),"revision":store.revision()},"owner":OWNER,"authors":[OWNER],"saved_at":1700000000,"time_basis":"fixture file mtime only","stale":true,"network_permission":false,"coverage":"unknown","gaps":[]});
            fixture.write_meta(&value);
            fixture
        }
        fn options(&self) -> Options {
            Options {
                directory: self.dir.clone(),
            }
        }
        fn meta(&self) -> Value {
            serde_json::from_slice(&fs::read(self.dir.join("metadata.json")).unwrap()).unwrap()
        }
        fn write_meta(&self, value: &Value) {
            fs::write(
                self.dir.join("metadata.json"),
                serde_json::to_vec(value).unwrap(),
            )
            .unwrap();
            fs::set_permissions(
                self.dir.join("metadata.json"),
                fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
    }
    #[test]
    fn offline_dispatch_preserves_option_values_named_like_its_flag() {
        for args in [
            vec!["--offline", "private", "--tui"],
            vec!["--tui", "--offline", "private"],
            vec!["--cache", "state", "--offline", "private", "--tui"],
        ] {
            assert!(Options::requested(
                &args.into_iter().map(str::to_owned).collect::<Vec<_>>()
            ));
        }
        for option in [
            "--cache",
            "--author",
            "--checkpoint-in",
            "--draft-out",
            "--relay",
        ] {
            assert!(!Options::requested(&[
                option.into(),
                "--offline".into(),
                "--tui".into()
            ]));
        }
    }
    #[test]
    fn offline_options_cannot_add_a_route_or_change_modes() {
        assert!(Options::parse(["--offline", "private", "--tui"].map(str::to_owned)).is_ok());
        for args in [
            vec!["--offline", "private"],
            vec![
                "--offline",
                "private",
                "--tui",
                "--relay",
                "ws://127.0.0.1:43973",
            ],
            vec!["--offline", "private", "--tui", "--timeout-ms", "1"],
            vec!["--offline", "private", "--tui", "--checkpoint-out", "fresh"],
            vec!["--offline", "private", "--tui", "--tui"],
        ] {
            assert!(Options::parse(args.into_iter().map(str::to_owned)).is_err());
        }
    }
    #[test]
    fn offline_empty_and_signed_generation_keep_exact_rows_and_bytes() {
        for empty in [false, true] {
            let fixture = Fixture::new(empty);
            let before = fs::read(fixture.dir.join("state")).unwrap();
            let mut loaded = load(&fixture.options()).unwrap();
            let page = loaded.page().unwrap();
            assert_eq!(page.events.len(), usize::from(!empty));
            if !empty {
                assert_eq!(
                    page.events[0].as_event().id,
                    "000006d8c378af1779d2feebc7603a125d99eca0ccf1085959b307f64e5dd358"
                );
            }
            loaded.check_unchanged().unwrap();
            assert_eq!(fs::read(fixture.dir.join("state")).unwrap(), before);
        }
    }
    #[test]
    fn offline_strict_metadata_rejects_policy_types_duplicates_and_unknowns() {
        let fixture = Fixture::new(false);
        let original = fixture.meta();
        for (field, value) in [
            ("fixture_version", json!(true)),
            ("fixture_version", json!(0.0)),
            ("fixture_version", json!(1)),
            ("saved_at", json!(true)),
            ("saved_at", json!(1700000000.0)),
            ("stale", json!(false)),
            ("network_permission", json!(true)),
            ("coverage", json!("complete")),
            ("unknown", json!(0)),
        ] {
            let mut changed = original.clone();
            changed[field] = value;
            fixture.write_meta(&changed);
            assert!(load(&fixture.options()).is_err(), "{field}");
        }
        fixture.write_meta(&original);
        let bytes = serde_json::to_string(&original).unwrap().replace(
            "\"fixture_version\":0",
            "\"fixture_version\":0,\"fixture_version\":0",
        );
        fs::write(fixture.dir.join("metadata.json"), bytes).unwrap();
        assert!(load(&fixture.options()).is_err());
    }
    #[test]
    fn offline_binding_and_retained_scope_are_checked() {
        let fixture = Fixture::new(false);
        let original = fixture.meta();
        for (field, value) in [
            ("inode", json!(0)),
            ("device", json!(0)),
            ("revision", json!(true)),
            ("revision", json!(1.0)),
            ("revision", json!(999)),
            ("name", json!("../state")),
            ("sha256", json!("0".repeat(64))),
        ] {
            let mut changed = original.clone();
            changed["binding"][field] = value;
            fixture.write_meta(&changed);
            assert!(load(&fixture.options()).is_err(), "{field}");
        }
        let other = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        for authors in [
            json!([]),
            json!([other]),
            json!([OWNER, OWNER]),
            json!([OWNER, other]),
        ] {
            let mut changed = original.clone();
            changed["authors"] = authors;
            fixture.write_meta(&changed);
            assert!(
                load(&fixture.options()).is_err(),
                "metadata author vector changed scope"
            );
        }
        let mut changed = original.clone();
        changed["owner"] = json!(other);
        fixture.write_meta(&changed);
        assert!(load(&fixture.options()).is_err());
        changed["authors"] = json!([other]);
        fixture.write_meta(&changed);
        assert!(load(&fixture.options()).is_err());
    }
    #[test]
    fn offline_gap_scope_keeps_original_unknown_coverage() {
        let fixture = Fixture::new(false);
        let mut meta = fixture.meta();
        let gap = json!({"version":1,"primary":"ws://127.0.0.1:43211/","query":{"authors":[OWNER],"kinds":[1],"since":10,"until":12,"limit":7},"second":11});
        meta["coverage"] = json!("unresolved");
        meta["gaps"] = json!([gap]);
        fixture.write_meta(&meta);
        assert_eq!(load(&fixture.options()).unwrap().info.gaps, 1);
        for (field, value) in [
            ("second", json!(true)),
            ("second", json!(11.0)),
            ("second", json!(13)),
            ("version", json!(2)),
        ] {
            let mut changed = meta.clone();
            changed["gaps"][0][field] = value;
            fixture.write_meta(&changed);
            assert!(load(&fixture.options()).is_err(), "{field}");
        }
        for field in ["limit", "since", "until"] {
            let mut changed = meta.clone();
            changed["gaps"][0]["query"][field] = json!(true);
            fixture.write_meta(&changed);
            assert!(load(&fixture.options()).is_err());
        }
    }
    #[test]
    fn offline_forged_state_cannot_be_rebound_as_verified() {
        let fixture = Fixture::new(false);
        let path = fixture.dir.join("state");
        let mut image: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        image["rows"][0]["event"]["content"] = json!("tampered");
        let bytes = serde_json::to_vec(&image).unwrap();
        fs::write(&path, &bytes).unwrap();
        let mut meta = fixture.meta();
        meta["binding"]["sha256"] = json!(Sha256::hash(&bytes).to_string());
        fixture.write_meta(&meta);
        assert!(load(&fixture.options()).is_err());
    }
    #[tokio::test]
    async fn offline_opened_file_and_parent_changes_are_refused_before_presentation() {
        let fixture = Fixture::new(false);
        let mut loaded = load(&fixture.options()).unwrap();
        let mut meta = fixture.meta();
        meta["saved_at"] = json!(1700000001);
        fixture.write_meta(&meta);
        let observed = loaded.check_unchanged().unwrap_err().to_string();
        assert!(
            matches!(
                observed.as_str(),
                "offline file bytes changed" | "offline file identity changed"
            ),
            "{observed}"
        );
        let fixture = Fixture::new(false);
        let loaded = load(&fixture.options()).unwrap();
        let metadata = fixture.dir.join("metadata.json");
        let replacement = fixture.dir.join("replacement-metadata");
        fs::write(&replacement, fs::read(&metadata).unwrap()).unwrap();
        fs::set_permissions(&replacement, fs::Permissions::from_mode(0o600)).unwrap();
        assert_ne!(
            fs::metadata(&replacement).unwrap().ino(),
            fs::metadata(&metadata).unwrap().ino()
        );
        fs::rename(replacement, metadata).unwrap();
        let error = crate::tui::run_offline(loaded).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "offline file identity changed",
            "must refuse at actual presentation entry before terminal setup"
        );
        let fixture = Fixture::new(false);
        let mut loaded = load(&fixture.options()).unwrap();
        let path = fixture.dir.join("state");
        let bytes = fs::read(&path).unwrap();
        fs::rename(&path, fixture.dir.join("old-state")).unwrap();
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(loaded.check_unchanged().is_err());
        let fixture = Fixture::new(false);
        let mut loaded = load(&fixture.options()).unwrap();
        let previous = fixture.dir.with_extension("old");
        fs::rename(&fixture.dir, &previous).unwrap();
        fs::create_dir(&fixture.dir).unwrap();
        assert!(loaded.check_unchanged().is_err());
        fs::remove_dir_all(previous).unwrap();
    }
    #[test]
    fn offline_nonprivate_symlink_and_missing_inputs_are_refused() {
        let fixture = Fixture::new(false);
        fs::set_permissions(&fixture.dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(load(&fixture.options()).is_err());
        fs::set_permissions(&fixture.dir, fs::Permissions::from_mode(0o700)).unwrap();
        let path = fixture.dir.join("metadata.json");
        let original = fixture.dir.join("original-metadata");
        fs::rename(&path, &original).unwrap();
        std::os::unix::fs::symlink(&original, &path).unwrap();
        assert!(load(&fixture.options()).is_err());
        fs::remove_file(path).unwrap();
        assert!(load(&fixture.options()).is_err());
    }
    #[test]
    fn offline_positional_records_cannot_bypass_object_only_metadata() {
        let fixture = Fixture::new(false);
        let original = fixture.meta();
        let positional = |value: &Value, fields: &[&str]| {
            Value::Array(fields.iter().map(|field| value[*field].clone()).collect())
        };
        let mut variants = Vec::new();
        variants.push(positional(
            &original,
            &[
                "fixture_version",
                "binding",
                "owner",
                "authors",
                "saved_at",
                "time_basis",
                "stale",
                "network_permission",
                "coverage",
                "gaps",
            ],
        ));
        let mut binding = original.clone();
        binding["binding"] = positional(
            &original["binding"],
            &["name", "device", "inode", "sha256", "revision"],
        );
        variants.push(binding);
        let gap = json!({"version":1,"primary":"ws://127.0.0.1:43211/","query":{"authors":[OWNER],"kinds":[1],"since":10,"until":12,"limit":7},"second":11});
        let mut base = original.clone();
        base["coverage"] = json!("unresolved");
        base["gaps"] = json!([gap]);
        fixture.write_meta(&base);
        assert!(load(&fixture.options()).is_ok());
        let mut record = base.clone();
        record["gaps"][0] =
            positional(&base["gaps"][0], &["version", "primary", "query", "second"]);
        variants.push(record);
        let mut query = base.clone();
        query["gaps"][0]["query"] = positional(
            &base["gaps"][0]["query"],
            &["authors", "kinds", "since", "until", "limit"],
        );
        variants.push(query);
        for variant in variants {
            fixture.write_meta(&variant);
            assert!(load(&fixture.options()).is_err());
        }
    }
    #[test]
    fn offline_empty_generation_requires_an_actual_public_key_and_safe_basis() {
        let fixture = Fixture::new(true);
        let original = fixture.meta();
        assert!(load(&fixture.options()).is_ok());
        let mut invalid = original.clone();
        invalid["owner"] = json!("f".repeat(64));
        invalid["authors"] = json!(["f".repeat(64)]);
        fixture.write_meta(&invalid);
        assert!(load(&fixture.options()).is_err());
        for basis in [" ", "\u{202e}", "\u{034f}", "\u{00ad}", "\u{034f} \u{00ad}"] {
            let mut invalid = original.clone();
            invalid["time_basis"] = json!(basis);
            fixture.write_meta(&invalid);
            assert!(load(&fixture.options()).is_err());
        }
        let mut mixed = original.clone();
        mixed["time_basis"] = json!(" \u{034f}漢\u{00ad} ");
        fixture.write_meta(&mixed);
        assert!(load(&fixture.options()).is_ok());
    }
    #[test]
    fn offline_gap_duplicate_identity_is_normalized_and_raw_controls_refused() {
        let fixture = Fixture::new(false);
        let mut base = fixture.meta();
        let gap = json!({"version":1,"primary":"ws://127.0.0.1:43211","query":{"authors":[OWNER],"kinds":[1],"since":10,"until":12,"limit":7},"second":11});
        base["coverage"] = json!("unresolved");
        base["gaps"] = json!([gap]);
        fixture.write_meta(&base);
        assert!(load(&fixture.options()).is_ok());
        let mut duplicate = base.clone();
        let mut other = gap.clone();
        other["primary"] = json!("ws://127.0.0.1:43211/");
        duplicate["gaps"].as_array_mut().unwrap().push(other);
        fixture.write_meta(&duplicate);
        assert!(load(&fixture.options()).is_err());
        base["gaps"][0]["primary"] = json!("ws://127.0.0.1:43211/\t");
        fixture.write_meta(&base);
        assert!(load(&fixture.options()).is_err());
    }
    #[test]
    fn offline_fifo_without_writer_refuses_before_blocking_open() {
        let fixture = Fixture::new(false);
        let path = fixture.dir.join("metadata.json");
        fs::remove_file(&path).unwrap();
        rustix::fs::mkfifoat(
            rustix::fs::CWD,
            &path,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        )
        .unwrap();
        let options = fixture.options();
        let (sent, received) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let _ = sent.send(load(&options).is_err());
        });
        let early = received.recv_timeout(std::time::Duration::from_secs(1));
        // Release an old blocking-open implementation before reporting its failure.
        let rescue = if early.is_err() {
            Some(
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
                    .open(&path)
                    .unwrap(),
            )
        } else {
            None
        };
        reader.join().unwrap();
        drop(rescue);
        assert_eq!(early, Ok(true), "FIFO waited for a writer before refusal");
    }
    #[test]
    fn offline_input_byte_limits_are_inclusive_and_checked_before_decode() {
        let fixture = Fixture::new(false);
        let metadata = fixture.dir.join("metadata.json");
        let mut bytes = fs::read(&metadata).unwrap();
        bytes.resize(META_BYTES as usize, b' ');
        fs::write(&metadata, &bytes).unwrap();
        assert!(load(&fixture.options()).is_ok());
        OpenOptions::new()
            .write(true)
            .open(&metadata)
            .unwrap()
            .set_len(META_BYTES + 1)
            .unwrap();
        let error = match load(&fixture.options()) {
            Ok(_) => panic!("oversized metadata accepted"),
            Err(error) => error,
        };
        assert_eq!(
            error.to_string(),
            "offline file must be private, regular and bounded"
        );
        let fixture = Fixture::new(false);
        let state = fixture.dir.join("state");
        let mut bytes = fs::read(&state).unwrap();
        bytes.resize(MAX_CACHE_BYTES as usize, b' ');
        fs::write(&state, &bytes).unwrap();
        let mut meta = fixture.meta();
        meta["binding"]["sha256"] = json!(Sha256::hash(&bytes).to_string());
        fixture.write_meta(&meta);
        assert!(load(&fixture.options()).is_ok());
        OpenOptions::new()
            .write(true)
            .open(&state)
            .unwrap()
            .set_len(MAX_CACHE_BYTES + 1)
            .unwrap();
        let error = match load(&fixture.options()) {
            Ok(_) => panic!("oversized checkpoint accepted"),
            Err(error) => error,
        };
        assert_eq!(
            error.to_string(),
            "offline file must be private, regular and bounded"
        );
    }
    #[test]
    fn offline_named_check_is_bound_to_opened_private_file() {
        let fixture = Fixture::new(false);
        let path = fixture.dir.join("metadata.json");
        let stable = Opened::read(path.clone(), META_BYTES).unwrap();
        assert_eq!(stable.identity.mode & 0o777, 0o600);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        let stable = Opened::read(path.clone(), META_BYTES).unwrap();
        assert_eq!(stable.identity.mode & 0o777, 0o400);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let result = Opened::read_after_named(path, META_BYTES, |path| {
            fs::set_permissions(path, fs::Permissions::from_mode(0o400))?;
            Ok(())
        });
        let error = match result {
            Ok(_) => panic!("accepted a different named/opened mode"),
            Err(error) => error,
        };
        assert_eq!(
            error.to_string(),
            "offline file identity changed while opening"
        );
    }
}
