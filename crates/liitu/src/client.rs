//! `liitu`-komento asiakkaana: yhdistää käynnissä olevaan editoriin tai
//! käynnistää sen. Tämä polku ei koskaan alusta GTK:ta, joten se on nopea.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use crate::protocol::{Request, Response};

/// Hakemisto, jonka devenv liittää konttiin (hostin remote-socket-hakemisto).
pub const CONTAINER_SOCKET_DIR: &str = "/run/liitu";

pub fn runtime_dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        Some(d) if d.is_absolute() => d.join("liitu"),
        _ => PathBuf::from(format!("/tmp/liitu-{}", unsafe { libc::getuid() })),
    }
}

pub fn local_socket_path() -> PathBuf {
    runtime_dir().join("liitu.sock")
}

/// Mihin sockettiin yhdistetään, ja saako editorin käynnistää itse.
fn socket_target() -> (PathBuf, bool) {
    if let Some(s) = std::env::var_os("LIITU_SOCKET") {
        return (PathBuf::from(s), false);
    }
    let container = Path::new(CONTAINER_SOCKET_DIR);
    if container.is_dir() {
        // Kontissa: editori on hostilla, sitä ei käynnistetä täältä.
        return (container.join("liitu.sock"), false);
    }
    // Asiakasversio (ilman gui-featurea) ei voi käynnistää editoria.
    (local_socket_path(), cfg!(feature = "gui"))
}

pub struct Conn {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Conn {
    pub fn call(&mut self, req: &Request) -> io::Result<Response> {
        let mut line = serde_json::to_vec(req)?;
        line.push(b'\n');
        self.writer.write_all(&line)?;
        let mut resp = String::new();
        if self.reader.read_line(&mut resp)? == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, crate::tr!("editori sulki yhteyden", "the editor closed the connection")));
        }
        serde_json::from_str(&resp).map_err(io::Error::other)
    }
}

fn open_conn(path: &Path) -> io::Result<Conn> {
    let s = UnixStream::connect(path)?;
    s.set_read_timeout(Some(Duration::from_secs(35)))?;
    Ok(Conn { reader: BufReader::new(s.try_clone()?), writer: s })
}

fn spawn_server() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let dir = runtime_dir();
    std::fs::create_dir_all(&dir)?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("liitu.log"))?;
    let mut cmd = Command::new(exe);
    cmd.arg("--server")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    // Oma istunto: editori ei kuole, kun terminaali suljetaan tai painetaan Ctrl+C.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn()?;
    Ok(())
}

/// Yhdistää editoriin. `allow_spawn`: käynnistetäänkö editori, jos se ei ole käynnissä.
pub fn connect(allow_spawn: bool) -> Result<Conn, String> {
    let (path, may_spawn) = socket_target();
    match open_conn(&path) {
        Ok(c) => return Ok(c),
        Err(e) if !(allow_spawn && may_spawn) => {
            return Err(if may_spawn {
                crate::tr!("editori ei ole käynnissä", "the editor is not running")
            } else {
                crate::tr!("hostin editoriin ei saada yhteyttä ({}): {e}", "cannot connect to the host editor ({}): {e}", path.display())
            });
        }
        Err(_) => {}
    }
    spawn_server().map_err(|e| crate::tr!("editorin käynnistys epäonnistui: {e}", "starting the editor failed: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match open_conn(&path) {
            Ok(c) => return Ok(c),
            Err(e) if Instant::now() > deadline => {
                return Err(crate::tr!(
                    "editori ei käynnistynyt: {e} (loki: {})", "the editor did not start: {e} (log: {})",
                    runtime_dir().join("liitu.log").display()
                ));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(3)),
        }
    }
}

/// `tiedosto:12` tai `tiedosto:12:5` (grep -n / kääntäjän virheet) → (polku, rivi).
fn split_line(arg: &str) -> (&str, Option<u32>) {
    if Path::new(arg).exists() {
        return (arg, None);
    }
    let mut s = arg;
    let mut nums = Vec::new();
    while let Some((head, tail)) = s.rsplit_once(':') {
        match tail.parse::<u32>() {
            Ok(n) if nums.len() < 2 => {
                nums.push(n);
                s = head;
            }
            _ => break,
        }
    }
    match nums.last() {
        Some(&line) if line > 0 => (s, Some(line)),
        _ => (arg, None),
    }
}

pub fn run_cli(args: &[String]) -> ExitCode {
    let cwd = match std::env::current_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{}", crate::tr!("liitu: nykyhakemisto: {e}", "liitu: current directory: {e}"));
            return ExitCode::FAILURE;
        }
    };
    let mut requests = Vec::new();
    let mut pending_line = None;
    let mut only_paths = false;
    for a in args {
        if !only_paths {
            if a == "--" {
                only_paths = true;
                continue;
            }
            if let Some(n) = a.strip_prefix('+').and_then(|s| s.parse::<u32>().ok()) {
                pending_line = Some(n).filter(|&n| n > 0);
                continue;
            }
            if a.starts_with('-') && a.len() > 1 {
                eprintln!("{}", crate::tr!("liitu: tuntematon valitsin {a} (katso liitu --help)", "liitu: unknown option {a} (see liitu --help)"));
                return ExitCode::from(2);
            }
        }
        let (p, line) = split_line(a);
        let path = cwd.join(p);
        requests.push(Request::Open {
            path: path.to_string_lossy().into_owned(),
            line: line.or(pending_line.take()),
            end_line: None,
        });
    }
    if requests.is_empty() {
        requests.push(Request::NewWindow {});
    }

    let mut conn = match connect(true) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("liitu: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut code = ExitCode::SUCCESS;
    for r in &requests {
        match conn.call(r) {
            Ok(resp) if resp.ok => {}
            Ok(resp) => {
                eprintln!("liitu: {}", resp.error.unwrap_or_default());
                code = ExitCode::FAILURE;
            }
            Err(e) => {
                eprintln!("liitu: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    code
}

#[cfg(test)]
mod tests {
    use super::split_line;

    #[test]
    fn parses_line_suffix() {
        assert_eq!(split_line("/nonexistent/a.rs:12"), ("/nonexistent/a.rs", Some(12)));
        assert_eq!(split_line("/nonexistent/a.rs:12:5"), ("/nonexistent/a.rs", Some(12)));
        assert_eq!(split_line("/nonexistent/a.rs"), ("/nonexistent/a.rs", None));
        assert_eq!(split_line("/nonexistent/a:b"), ("/nonexistent/a:b", None));
    }
}
