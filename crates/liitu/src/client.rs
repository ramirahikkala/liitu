//! `liitu`-komento asiakkaana: yhdistää käynnissä olevaan editoriin tai
//! käynnistää sen. Tämä polku ei koskaan alusta GTK:ta, joten se on nopea.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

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

/// Mihin editoreihin pyynnöt voivat mennä.
struct Targets {
    /// Hostin editori kontin sisältä (`/run/liitu/liitu.sock`). Sille menevät vain
    /// pyynnöt tiedostoista, jotka käyttäjä on jo avannut hostilla.
    host: Option<PathBuf>,
    /// Tämän koneen (kontin) oma editori.
    local: PathBuf,
    /// Saako oman editorin käynnistää (asiakasversio ilman gui-featurea ei voi).
    may_spawn: bool,
}

fn targets() -> Targets {
    if let Some(s) = std::env::var_os("LIITU_SOCKET") {
        // Nimenomainen socket: ei reititystä eikä käynnistystä.
        return Targets { host: None, local: PathBuf::from(s), may_spawn: false };
    }
    let container = Path::new(CONTAINER_SOCKET_DIR);
    Targets {
        host: container.is_dir().then(|| container.join("liitu.sock")),
        local: local_socket_path(),
        may_spawn: cfg!(feature = "gui"),
    }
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
    open_conn_timeout(path, Duration::from_secs(35))
}

fn open_conn_timeout(path: &Path, timeout: Duration) -> io::Result<Conn> {
    let s = UnixStream::connect(path)?;
    s.set_read_timeout(Some(timeout))?;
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

/// Yhdistää tämän koneen omaan editoriin. `allow_spawn`: käynnistetäänkö se, jos se ei ole käynnissä.
fn connect_local(t: &Targets, allow_spawn: bool) -> Result<Conn, String> {
    let path = &t.local;
    match open_conn(path) {
        Ok(c) => return Ok(c),
        Err(_) if !allow_spawn => {
            return Err(crate::tr!("editori ei ole käynnissä", "the editor is not running"));
        }
        Err(e) if !t.may_spawn => {
            return Err(if t.host.is_some() {
                crate::tr!(
                    "tiedosto ei ole auki hostin editorissa, eikä tämä asiakasversio voi käynnistää omaa editoria",
                    "the file is not open in the host editor, and this client-only build cannot start an editor"
                )
            } else {
                crate::tr!("editoriin ei saada yhteyttä ({}): {e}", "cannot connect to the editor ({}): {e}", path.display())
            });
        }
        Err(_) => {}
    }
    spawn_server().map_err(|e| crate::tr!("editorin käynnistys epäonnistui: {e}", "starting the editor failed: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match open_conn(path) {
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

/// Valitsee pyynnöille editorin: kontissa hostin editori, jos tiedosto on jo
/// auki siellä, muuten kontin oma. Yhteydet avataan laiskasti ja pidetään auki.
pub struct Router {
    t: Targets,
    host: Option<Conn>,
    host_down: bool,
    local: Option<Conn>,
}

/// Hostin kysely ei saa jumittaa asiakasta, jos hostin editori on kiireinen.
const HOST_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

impl Router {
    pub fn new() -> Router {
        Router { t: targets(), host: None, host_down: false, local: None }
    }

    /// Onko käytössä kaksi editoria (kontti + host)?
    pub fn hybrid(&self) -> bool {
        self.t.host.is_some()
    }

    fn host_conn(&mut self) -> Option<&mut Conn> {
        if self.host.is_none() && !self.host_down {
            let path = self.t.host.as_ref()?;
            match open_conn_timeout(path, HOST_PROBE_TIMEOUT) {
                Ok(c) => self.host = Some(c),
                Err(_) => self.host_down = true,
            }
        }
        self.host.as_mut()
    }

    fn call_host(&mut self, req: &Request) -> Option<Response> {
        let resp = self.host_conn()?.call(req);
        match resp {
            Ok(r) => Some(r),
            Err(_) => {
                // Aikakatkaisu tai katkennut yhteys: ei käytetä hostia tämän ajon aikana.
                self.host = None;
                self.host_down = true;
                None
            }
        }
    }

    fn local_conn(&mut self, allow_spawn: bool) -> Result<&mut Conn, String> {
        if self.local.is_none() {
            self.local = Some(connect_local(&self.t, allow_spawn)?);
        }
        Ok(self.local.as_mut().expect("asetettu yllä"))
    }

    fn call_local(&mut self, req: &Request, allow_spawn: bool) -> Result<Response, String> {
        self.local_conn(allow_spawn)?.call(req).map_err(|e| e.to_string())
    }

    /// Onko polku auki hostin editorissa? Vanha host, joka ei tunne kyselyä, = ei.
    fn open_on_host(&mut self, path: &str) -> bool {
        if !self.hybrid() {
            return false;
        }
        let resp = self.call_host(&Request::IsOpen { path: path.to_owned() });
        resp.filter(|r| r.ok)
            .and_then(|r| r.result)
            .and_then(|v| v.get("open").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    /// Lähettää pyynnön oikeaan editoriin. `allow_spawn`: saako oman editorin käynnistää.
    pub fn send(&mut self, req: &Request, allow_spawn: bool) -> Result<Response, String> {
        let path = match req {
            Request::Open { path, .. } | Request::Highlight { path, .. } => Some(path.as_str()),
            Request::ClearHighlights { path: Some(p) } => Some(p.as_str()),
            _ => None,
        };
        match req {
            _ if !self.hybrid() => self.call_local(req, allow_spawn),
            Request::GetState {} => Ok(self.combined_state()),
            Request::ClearHighlights { path: None } => {
                let host = self.call_host(req);
                let local = self.call_local(req, false);
                match (host, local) {
                    (Some(r), Err(_)) => Ok(r),
                    (_, Ok(r)) => Ok(r),
                    (None, Err(e)) => Err(e),
                }
            }
            _ => {
                if let Some(p) = path {
                    if self.open_on_host(p) {
                        if let Some(r) = self.call_host(req) {
                            return Ok(r);
                        }
                    }
                }
                self.call_local(req, allow_spawn)
            }
        }
    }

    /// Molempien editorien tila omilla otsikoillaan. Pyyntö ei käynnistä kumpaakaan.
    fn combined_state(&mut self) -> Response {
        let req = Request::GetState {};
        let one = |r: Option<Result<Response, String>>| -> Value {
            match r {
                Some(Ok(r)) if r.ok => {
                    let mut v = r.result.unwrap_or(Value::Null);
                    if let Some(o) = v.as_object_mut() {
                        o.insert("running".into(), Value::Bool(true));
                    }
                    v
                }
                Some(Ok(r)) => json!({ "running": true, "error": r.error }),
                Some(Err(e)) => json!({ "running": false, "error": e }),
                None => json!({ "running": false }),
            }
        };
        let host = one(self.call_host(&req).map(Ok));
        let local = one(Some(self.call_local(&req, false)));
        if host["running"] != Value::Bool(true) && local["running"] != Value::Bool(true) {
            return Response::err(crate::tr!("editori ei ole käynnissä", "the editor is not running"));
        }
        Response::ok(json!({
            "note": "Two liitu editors: host_editor is the user's own editor on the host (container paths, only files inside this container's mounts are shown); container_editor runs inside this container. Highlights go to the host editor when the file is already open there, otherwise to the container editor.",
            "host_editor": host,
            "container_editor": local,
        }))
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

    let mut router = Router::new();
    let mut code = ExitCode::SUCCESS;
    for r in &requests {
        match router.send(r, true) {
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
