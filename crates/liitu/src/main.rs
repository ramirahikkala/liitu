mod client;
#[cfg(feature = "gui")]
mod config;
#[cfg(feature = "gui")]
mod fuzzy;
#[cfg(feature = "gui")]
mod git;
#[cfg(feature = "gui")]
mod graph;
#[cfg(feature = "gui")]
mod markdown;
mod mcp;
#[cfg(feature = "gui")]
mod paths;
#[cfg(feature = "gui")]
mod prs;
mod protocol;
#[cfg(feature = "gui")]
mod server;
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
menevät samaan prosessiin. Kontissa (jos /run/liitu on olemassa) avaukset
menevät hostin editoriin.

Ympäristö:
  LIITU_SOCKET   käytä tätä socketia
  LIITU_TIMING   tulosta käynnistysaika lokiin

Asetukset: ~/.config/liitu/config.toml
";

fn main() -> ExitCode {
    let started = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        #[cfg(feature = "gui")]
        Some("--server") => ui::run_server(started),
        #[cfg(not(feature = "gui"))]
        Some("--server") => {
            let _ = started;
            eprintln!("liitu: tämä on asiakasversio ilman editoria (käännetty ilman gui-featurea)");
            ExitCode::FAILURE
        }
        Some("mcp") => mcp::run(),
        Some("-h" | "--help") => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Some("-V" | "--version") => {
            println!("liitu {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => client::run_cli(&args),
    }
}
