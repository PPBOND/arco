//! An SSH-only process. The first frame selects a directory on this host.
use arco_core::{Core, home::Home, registry::Registry, server};
use std::io::{self, Read, Write};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn read_frame() -> io::Result<String> {
    let mut input = io::stdin().lock();
    let mut prefix = [0; 4];
    input.read_exact(&mut prefix)?;
    let n = u32::from_be_bytes(prefix) as usize;
    if n == 0 || n > 32 * 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut buf = vec![0; n];
    input.read_exact(&mut buf)?;
    String::from_utf8(buf).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn write_frame(frame: &str) -> io::Result<()> {
    if frame.len() > 64 * 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut out = io::stdout().lock();
    out.write_all(&(frame.len() as u32).to_be_bytes())?;
    out.write_all(frame.as_bytes())?;
    out.flush()
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let path = read_frame()?;
    if !std::path::Path::new(&path).is_absolute() || !std::path::Path::new(&path).is_dir() {
        return Err("Invalid remote directory".into());
    }
    let user = std::env::home_dir().ok_or("Missing home")?;
    let key = arco_core::sha256_hex(path.as_bytes());
    let home = Home::open(user.join(".arco-ssh").join(key), user)?;
    let registry = Registry::from_settings(&home.settings(), home.root())?;
    let core = Core::new(home, registry);
    let (mut socket, _stop) = server::ssh_connection(core.clone(), path)?;
    write_frame(socket.session())?;
    let requests = socket.request_sender();
    let (stop, mut closed) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("ssh-input".into())
        .spawn(move || {
            while let Ok(msg) = read_frame() {
                if requests.blocking_send(msg).is_err() {
                    break;
                }
            }
            let _ = stop.send(());
        })?;
    loop {
        tokio::select! {
            _=&mut closed=>break,
            frame=socket.recv()=> {
                let Some(frame)=frame else{break};
                if write_frame(&frame.text()?).is_err(){break}
            }
        }
    }
    drop(socket);
    core.shutdown().await;
    Ok(())
}
