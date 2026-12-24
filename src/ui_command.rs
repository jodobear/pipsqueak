//! Explicit terminal actions. Authors and routes remain in Config.
#[derive(Debug)]
pub(crate) enum Command {
    Secondary {
        generation: u64,
        open: bool,
    },
    History,
    Refresh {
        request: crate::refresh::Request,
    },
    Author {
        generation: u64,
        note: Option<applecider::event::VerifiedEvent>,
        deadline: tokio::time::Instant,
    },
}
