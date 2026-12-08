mod client;
#[cfg(feature = "gui")]
mod config;
#[cfg(feature = "gui")]
mod fuzzy;
#[cfg(feature = "gui")]
mod git;
#[cfg(feature = "gui")]
mod graph;
mod i18n;
#[cfg(feature = "gui")]
mod markdown;
mod mcp;
#[cfg(feature = "gui")]
mod paths;
#[cfg(feature = "gui")]
mod prs;
mod protocol;
#[cfg(feature = "gui")]
mod search;
#[cfg(feature = "gui")]
mod server;
#[cfg(feature = "gui")]
mod symbols;
#[cfg(feature = "gui")]
mod ui;

use std::process::ExitCode;
use std::time::Instant;

const HELP: &str = "\
liitu – nopea tekstieditori

Käyttö:
  liitu                      uusi ikkuna
  liitu TIEDOSTO[:RIVI] ...  avaa tiedosto(t), esim. src/main.rs:42
  liitu +RIVI TIEDOSTO       avaa riviltä RIVI
  liitu KANSIO               avaa kansio tiedostopuun kanssa
  liitu mcp                  MCP-palvelin (stdio) AI-työkaluille
  liitu -- -tiedosto         polku, joka alkaa viivalla

Editori käynnistyy taustalle ensimmäisellä kerralla; seuraavat avaukset
menevät samaan prosessiin. Kontissa (jos /run/liitu on olemassa) pyyntö
menee hostin editoriin, jos tiedosto näkyy siellä jo (välilehti tai avoin
projektikansio); muuten käytetään kontin omaa editoria.

Ympäristö:
  LIITU_SOCKET   käytä tätä socketia
  LIITU_LANG     kieli: fi | en
  LIITU_TIMING   tulosta käynnistysaika lokiin

Asetukset: ~/.config/liitu/config.toml
";
const HELP_EN: &str = "\
liitu – a fast text editor

Usage:
  liitu                      new window
  liitu FILE[:LINE] ...      open file(s), e.g. src/main.rs:42
  liitu +LINE FILE           open at LINE
  liitu FOLDER               open a folder with the file tree
  liitu mcp                  MCP server (stdio) for AI tools
  liitu -- -file             a path starting with a dash

The editor starts in the background the first time; later opens go to the
same process. In a container (if /run/liitu exists) a request goes to the host
editor if the file is already visible there (a tab or an open project folder);
otherwise the container's own editor is used.

Environment:
  LIITU_SOCKET   use this socket
  LIITU_LANG     language: fi | en
  LIITU_TIMING   log the startup time

Settings: ~/.config/liitu/config.toml
";

fn main() -> ExitCode {
    let started = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Komentorivin kieli: LIITU_LANG tai järjestelmän kieli (editori lukee myös asetustiedoston)
    i18n::init(None);
    match args.first().map(String::as_str) {
        #[cfg(feature = "gui")]
        Some("--server") => ui::run_server(started),
        #[cfg(not(feature = "gui"))]
        Some("--server") => {
            let _ = started;
            eprintln!(
                "{}",
                tr!(
                    "liitu: tämä on asiakasversio ilman editoria (käännetty ilman gui-featurea)",
                    "liitu: this is a client-only build without the editor (built without the gui feature)"
                )
            );
            ExitCode::FAILURE
        }
        Some("mcp") => mcp::run(),
        Some("-h" | "--help") => {
            print!("{}", if i18n::is_en() { HELP_EN } else { HELP });
            ExitCode::SUCCESS
        }
        Some("-V" | "--version") => {
            println!("liitu {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => client::run_cli(&args),
    }
}
