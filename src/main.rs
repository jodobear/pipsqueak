use pipsqueak::{Config, Result, load_cache, run_stdout};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use std::{
    fs::File,
    io::{Read, Write},
    os::fd::OwnedFd,
    os::unix::fs::OpenOptionsExt,
};
use tokio::io::unix::AsyncFd;

// No blocking stdin worker: a silent pipe must not hold runtime shutdown open.
struct Input {
    file: File,
    flags: OFlags,
}
impl Drop for Input {
    fn drop(&mut self) {
        let _ = fcntl_setfl(&self.file, self.flags);
    }
}
impl std::os::fd::AsRawFd for Input {
    fn as_raw_fd(&self) -> std::os::fd::RawFd {
        std::os::fd::AsRawFd::as_raw_fd(&self.file)
    }
}

async fn stop_input(close: tokio::sync::oneshot::Sender<()>) -> Result<()> {
    let mut close = Some(close);
    let fd: OwnedFd = rustix::io::dup(std::io::stdin())?;
    let file = File::from(fd);
    let flags = fcntl_getfl(&file)?;
    if file.metadata()?.is_file() {
        return read_regular(file, &mut close);
    }
    fcntl_setfl(&file, flags | OFlags::NONBLOCK)?;
    // SAFETY: Input owns its File and never replaces or closes its descriptor.
    let input = match unsafe { AsyncFd::register(Input { file, flags }) } {
        Ok(input) => input,
        Err(error) => {
            let (mut input, error) = error.into_parts();
            if error.raw_os_error() != Some(rustix::io::Errno::PERM.raw_os_error()) {
                return Err(error.into());
            }
            // epoll rejects /dev/null. Its nonblocking read returns EOF directly.
            return read_regular(&mut input.file, &mut close);
        }
    };
    let mut line = Vec::new();
    let mut bytes = [0; 256];
    loop {
        let mut ready = input.readable().await?;
        match ready.try_io(|fd| (&fd.get_ref().file).read(&mut bytes)) {
            Ok(Ok(0)) => return Ok(()),
            Ok(Ok(n)) => {
                if consume(&mut line, &bytes[..n], &mut close)? {
                    return Ok(());
                }
            }
            Ok(Err(e)) => return Err(e.into()),
            Err(_) => {}
        }
    }
}

fn consume(
    line: &mut Vec<u8>,
    bytes: &[u8],
    close: &mut Option<tokio::sync::oneshot::Sender<()>>,
) -> Result<bool> {
    for &byte in bytes {
        if byte == b'\n' {
            if line == b"stop" || line == b"stop\r" {
                return Ok(true);
            }
            if (line == b"close-secondary" || line == b"close-secondary\r")
                && let Some(close) = close.take()
            {
                let _ = close.send(());
            }
            line.clear();
        } else {
            line.push(byte);
            if line.len() > 1024 {
                return Err("stdin line exceeds 1024 bytes".into());
            }
        }
    }
    Ok(false)
}

fn read_regular(
    mut file: impl Read,
    close: &mut Option<tokio::sync::oneshot::Sender<()>>,
) -> Result<()> {
    let mut line = Vec::new();
    let mut bytes = [0; 256];
    loop {
        let n = file.read(&mut bytes)?;
        if n == 0 || consume(&mut line, &bytes[..n], close)? {
            return Ok(());
        }
    }
}

const HELP: &str = "\
pipsqueak --author HEX --timeout-ms N [--tui] SOURCE...
  --relay ws://IP:PORT/       Loopback only. Use --cache FILE or --checkpoint-in FILE.
  --public-read wss://host.name/   Lowercase DNS name, root path, no explicit port.
Repeat one source option up to eight times. No mixing, redirects or implicit relays.
Public reads send REQ and CLOSE only. No AUTH, retries, cache, checkpoints or drafts.
HEX is a 64-character lowercase public key. Read authors also accept canonical lowercase npub. N is 1..=3600000 for finite reads.
Loopback only. Pair --history-gaps-out DIR with --checkpoint-out FILE and history.
Restore with --history-gaps-in DIR, --checkpoint-in FILE and original
--history-since, --history-until and --history-page-size. No automatic replay.
For one restored second, also pass --repair-gap SECOND, --repair-page-size SIZE,
--repair-relay URL, --history-requests N and --history-deadline-ms N.
--follows-preview KEY instead of --author previews a finite kind-3 list.
Preview accepts hex or canonical npub, sources and timeout only. Closed stdin
is ignored. Ctrl-C cancels. It never requests profiles or notes. A final
follows-end record gives the bounded result; missing terminal means incomplete.
--home KEY resolves the same finite list, then requests one kind-1 page per source.
Each chosen home source learns the owner and selected follow set. Finite home
ignores stdin, including EOF and stop. Ctrl-C cancels. Its home-end must be final;
a missing terminal means incomplete. Add --tui for a live home feed until q.
No owner profiles, discovery, automatic list refresh or home persistence.
In live home, u explicitly opens the selected verified note's author on a new
connection to the first configured source only. That source learns the author.
No profile, history or reconnect. b/Escape returns; g returns home newest.
In live primary home, r explicitly resolves the same chosen list sources again.
Old home stays active on failure. Changed membership stages one note follow per
source; a settled empty list sends none. No automatic refresh.
In --author mode, live feed runs until stop or EOF on stdin.
With --author --tui press q to quit.
--offline DIR --tui reads one trusted private immutable local fixture generation.
No source, timeout, save, refresh, export or other mode options are accepted.
Local j/k, [/] pages, g, v and q only. Saved data grants no network permission.

";

fn execute(args: Vec<String>) -> Result<()> {
    if matches!(args.as_slice(), [flag] if flag == "--help" || flag == "-h") {
        std::io::stdout().write_all(HELP.as_bytes())?;
        return Ok(());
    }
    if pipsqueak::offline::Options::requested(&args) {
        let options = pipsqueak::offline::Options::parse(args)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        return runtime.block_on(pipsqueak::offline::run(options));
    }
    let config = Config::parse(args)?;
    let store = load_cache(&config)?;
    let public = config.public_read();
    let preview = config.preview() || config.home();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let result = runtime.block_on(async {
        if config.tui() {
            return pipsqueak::run_tui(config, store).await;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let stop = async {
            if preview {
                tokio::signal::ctrl_c().await?;
                Ok(())
            } else {
                stop_input(tx).await
            }
        };
        run_stdout(config, store, stop, rx).await
    });
    if public {
        // Both drivers have joined. A cancelled system resolver can still be blocking.
        runtime.shutdown_timeout(std::time::Duration::from_millis(250));
    }
    result
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let tui_requested = args.iter().any(|arg| arg == "--tui");
    if let Err(error) = execute(args) {
        let diagnostic = format!(
            "pipsqueak: {}\n",
            pipsqueak::terminal_text(&error.to_string(), 2048)
        );
        let regular = rustix::fs::fstat(std::io::stderr())
            .map(|stat| rustix::fs::FileType::from_raw_mode(stat.st_mode).is_file())
            .unwrap_or(false);
        if !tui_requested || regular {
            // Keep inherited regular-file offset and O_APPEND exactly as supplied.
            let _ = std::io::stderr().write_all(diagnostic.as_bytes());
        } else {
            // Reopen pipes/devices only. O_NONBLOCK must not change shared flags.
            // Best effort diagnostic; the nonzero exit still exposes failure.
            if let Ok(mut stderr) = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(OFlags::NONBLOCK.bits() as i32)
                .open("/proc/self/fd/2")
            {
                let _ = stderr.write_all(diagnostic.as_bytes());
            }
        }
        std::process::exit(1);
    }
}
