//! Socket-kuuntelijat editoriprosessissa. Jokainen yhteys käsitellään omassa
//! säikeessään; pyynnöt välitetään GTK:n pääsäikeelle kanavan kautta.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

use crate::paths::Origin;
use crate::protocol::{Request, Response, MAX_LINE};

pub struct Incoming {
    pub origin: Arc<Origin>,
    pub req: Request,
    pub reply: mpsc::SyncSender<Response>,
}

pub enum BindError {
    AlreadyRunning,
    Io(io::Error),
}

impl From<io::Error> for BindError {
    fn from(e: io::Error) -> Self {
        BindError::Io(e)
    }
}

/// Sitoo socketin. `private_dir`: luodaan hakemisto 0700-oikeuksin (paikallinen socket).
pub fn bind(path: &Path, private_dir: bool) -> Result<UnixListener, BindError> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
        if private_dir {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
    }
    match UnixListener::bind(path) {
        Ok(l) => Ok(l),
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
            if UnixStream::connect(path).is_ok() {
                return Err(BindError::AlreadyRunning);
            }
            // Edellinen editori kaatui ja jätti socket-tiedoston.
            fs::remove_file(path)?;
            Ok(UnixListener::bind(path)?)
        }
        Err(e) => Err(e.into()),
    }
}

pub fn serve(listener: UnixListener, origin: Arc<Origin>, tx: async_channel::Sender<Incoming>) {
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let (tx, origin) = (tx.clone(), origin.clone());
            thread::spawn(move || {
                let _ = handle_conn(stream, origin, tx);
            });
        }
    });
}

fn handle_conn(
    stream: UnixStream,
    origin: Arc<Origin>,
    tx: async_channel::Sender<Incoming>,
) -> io::Result<()> {
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    loop {
        let mut buf = Vec::new();
        let n = (&mut reader).take(MAX_LINE + 1).read_until(b'\n', &mut buf)?;
        if n == 0 {
            return Ok(());
        }
        let too_long = buf.last() != Some(&b'\n') && n as u64 > MAX_LINE;
        let resp = if too_long {
            Response::err(crate::tr!("liian pitkä pyyntö", "request too long"))
        } else {
            match serde_json::from_slice::<Request>(&buf) {
                Err(e) => Response::err(crate::tr!("virheellinen pyyntö: {e}", "invalid request: {e}")),
                Ok(req) => match req.validate() {
                    Err(e) => Response::err(e),
                    Ok(()) => {
                        let (reply, rx) = mpsc::sync_channel(1);
                        if tx.send_blocking(Incoming { origin: origin.clone(), req, reply }).is_err() {
                            return Ok(());
                        }
                        rx.recv_timeout(Duration::from_secs(30))
                            .unwrap_or_else(|_| Response::err(crate::tr!("editori ei vastannut", "the editor did not respond")))
                    }
                },
            }
        };
        let mut out = serde_json::to_vec(&resp)?;
        out.push(b'\n');
        writer.write_all(&out)?;
        if too_long {
            return Ok(());
        }
    }
}

/// Sockettien poisto sammutettaessa.
pub fn cleanup(paths: &[PathBuf]) {
    for p in paths {
        let _ = fs::remove_file(p);
    }
}
