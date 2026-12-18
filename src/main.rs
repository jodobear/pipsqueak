use applecider_timeline::{Config, Result, load_cache, run_with_commands};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use std::{
    fs::File,
    io::{Read, Write},
    os::fd::OwnedFd,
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

#[tokio::main(worker_threads = 2)]
async fn main() {
    let result: Result<()> = async {
        let config = Config::parse(std::env::args().skip(1))?;
        let store = load_cache(&config)?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        run_with_commands(config, store, &mut std::io::stdout(), stop_input(tx), rx).await
    }
    .await;
    if let Err(error) = result {
        let _ = writeln!(std::io::stderr(), "applecider-timeline: {error}");
        std::process::exit(1);
    }
}
