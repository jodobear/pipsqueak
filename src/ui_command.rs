//! Explicit terminal actions. Authors and routes remain in Config.
#[derive(Debug)]
pub(crate) enum Command {
    Secondary { generation: u64, open: bool },
    History,
}
