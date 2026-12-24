//! Pipsqueak TUI integration example, not a standalone SDK or portable-core example.
//! Requires this app's native terminal/runtime dependencies.
//! Call the public terminal entry point directly, independently of CLI routing.
use pipsqueak::{Config, Result, load_cache, run_tui};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    // This example always selects the public TUI function. Its Config has no
    // CLI-routing flag, even when a shared terminal fixture supplies that flag.
    let args = std::env::args().skip(1).filter(|arg| arg != "--tui");
    let config = Config::parse(args)?;
    let store = load_cache(&config)?;
    run_tui(config, store).await
}
