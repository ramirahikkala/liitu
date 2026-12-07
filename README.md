# liitu

Nopea tekstieditori Linuxille. Rust + GTK4 + GtkSourceView 5. Ei AI-plugareita,
mutta AI-työkalut (esim. Claude Code) voivat ohjata sitä MCP:n kautta: avata
tiedostoja, korostaa koodialueita ja lukea, mitä käyttäjä on valinnut.

## Käyttö

```
liitu                      uusi ikkuna
liitu TIEDOSTO[:RIVI] ...  avaa tiedosto(t), esim. src/main.rs:42
liitu +RIVI TIEDOSTO       avaa riviltä
liitu KANSIO               avaa kansio tiedostopuun kanssa
liitu mcp                  MCP-palvelin (stdio)
```

Ensimmäinen kutsu käynnistää editorin taustalle; seuraavat avaukset menevät
samaan prosessiin socketin kautta (`$XDG_RUNTIME_DIR/liitu/liitu.sock`).
Editori sammuu, kun viimeinen ikkuna suljetaan. Loki: `$XDG_RUNTIME_DIR/liitu/liitu.log`.

| Näppäin | Toiminto |
|---|---|
| Ctrl+N / Ctrl+O / Ctrl+Shift+O | uusi välilehti / avaa tiedosto / avaa kansio |
| Ctrl+S / Ctrl+Shift+S | tallenna / tallenna nimellä |
| Ctrl+W / Ctrl+Q | sulje välilehti / lopeta |
| Ctrl+F, Enter, Shift+Enter | etsi, seuraava, edellinen |
| Ctrl+Shift+V | esikatselu: markdown viereen, HTML omaan ikkunaan |
| Ctrl+B | tiedostopuu näkyviin/piiloon |
| Ctrl+PgUp / Ctrl+PgDn | edellinen / seuraava välilehti |
| Esc (editorissa) | poista korostukset |

## Rakentaminen

```sh
cargo build --release                 # target/release/liitu ja liitu-html
cargo test
# Konttiin: pelkkä asiakas + MCP-silta, staattinen, ei GTK-riippuvuuksia (~640 kt)
cargo build --release -p liitu --no-default-features --target x86_64-unknown-linux-musl
```

Hostille: käännä hostilla (tai samalla/vanhemmalla distrolla), jotta glibc- ja
GTK-versiot täsmäävät. `liitu-html` etsitään `liitu`-binäärin vierestä tai PATHista.

Riippuvuudet (Debian/Ubuntu): `libgtk-4-dev libgtksourceview-5-dev`, HTML-esikatseluun
`libwebkitgtk-6.0-dev`.

## Asetukset: `~/.config/liitu/config.toml`

Katso [`config.example.toml`](config.example.toml).

## MCP (Claude Code)

```sh
claude mcp add --scope user liitu -- /polku/liitu mcp
```

Työkalut: `open_file`, `highlight` (rivialue + huomautus editorin alareunaan),
`clear_highlights`, `get_editor_state` (avoimet tiedostot, kursori, valinta).
`open_file` ja `highlight` käynnistävät editorin tarvittaessa.

## Kontit

Kontissa ajettu `liitu tiedosto` tai `liitu mcp` puhuu hostin editorille.

```
 KONTTI                                  HOST
 liitu /workspace/x.rs ──► /run/liitu/liitu.sock  ═══ bind-mount ═══
                                         ~/.local/state/liitu/remote/<nimi>/liitu.sock
                                         editori: /workspace/x.rs → ~/proj/x.rs
```

- Jokaisella kontilla on **oma socket-hakemisto**. Editori päättelee pyynnön
  lähteen siitä, mihin sockettiin yhteys tuli – ei koskaan asiakkaan väitteistä.
- Polku käsitellään järjestyksessä: normalisointi (`..` pois) → muunnos mountin
  perusteella → **realpath hostilla** → tarkistus, että tulos on saman kontin
  mountin sisällä. Symlinkit mountin ulkopuolelle ja roikkuvat symlinkit hylätään.
- Kontti näkee `get_editor_state`-vastauksessa vain omien mounttiensa tiedostot,
  kontin poluilla. Hostin muut tiedostot ja niiden valinnat eivät näy.
- Kontista avattu tiedosto tarkistetaan uudelleen ennen tallennusta (jos polku
  on vaihdettu symlinkiksi välissä, tallennus estetään).
- Protokolla: yksi JSON-rivi per pyyntö, max 64 kt, tuntemattomat kentät ja
  komennot hylätään.

### Devenvin ylläpidolle

1. Hostilla **ennen kontin käynnistystä**: `mkdir -p ~/.local/state/liitu/remote/<nimi>`
   (muuten Docker luo hakemiston rootin omistamana, eikä editori voi luoda socketia).
2. Liitä **hakemisto** (ei socket-tiedostoa) konttiin polkuun `/run/liitu`.
   Editori luo socketin uudelleen joka käynnistyksellä, joten tiedostotason
   mount katkeaisi.
3. Kopioi staattinen asiakas konttiin PATHiin, esim. `/usr/local/bin/liitu`.
4. Hostin `config.toml`:iin `[[remote]]`-merkintä samalla nimellä ja samoilla
   mounteilla kuin compose-tiedostossa. Editori pitää käynnistää uudelleen, jotta
   uusi remote otetaan käyttöön.
5. Kontin käyttäjän uid:n pitää saada yhdistää socketiin (sama uid kuin hostin
   käyttäjällä, tai hakemiston oikeudet sen mukaan).

Kun `/run/liitu` on olemassa, asiakas ei koskaan käynnistä editoria kontissa,
vaan ilmoittaa, jos hostin editori ei ole käynnissä.

## Rakenne

```
crates/liitu/src/
  main.rs       komentorivi
  client.rs     asiakas: yhdistää tai käynnistää editorin (ei GTK:ta)
  protocol.rs   socket-protokolla ja validointi
  paths.rs      polkujen muunnos ja rajatarkistus (+ testit)
  config.rs     asetukset
  server.rs     socket-kuuntelijat (säikeet → GTK:n pääsäie)
  mcp.rs        MCP-silta
  markdown.rs   natiivi markdown-esikatselu (pulldown-cmark → GtkTextView)
  ui/           GTK: sovellus, ikkuna, välilehti, tiedostopuu
crates/liitu-html/  HTML-esikatselu omana prosessinaan (WebKitGTK), jotta
                    liitu ei linkitä WebKitiä
```

## Kehitys

- `LIITU_TIMING=1` kirjoittaa lokiin, montako ms kului ensimmäiseen ruutuun.
- `LIITU_SCREENSHOT=/tmp/x.png` (+ `LIITU_SCREENSHOT_DELAY_MS`,
  `LIITU_SCREENSHOT_ACTION=win.preview`) ottaa kuvakaappauksen ensimmäisestä ikkunasta.
- Kontissa ilman GPU:ta `GSK_RENDERER=cairo` on selvästi nopein (≈100 ms ensimmäiseen ruutuun).

## Tunnetut rajoitukset

- Ei korvaa-toimintoa, siirry riville -toimintoa eikä ulkoisten muutosten tunnistusta vielä.
- Markdown-esikatselu ei näytä kuvia eikä vieritä editorin mukana.
- Teema valitaan käynnistyksessä (`theme`-asetus); GTK 4.14 ei seuraa työpöydän tummaa tilaa itse.
- Rajatarkistuksen ja tiedoston lukemisen välissä on pieni aikaikkuna (TOCTOU), jossa
  kontti voisi vaihtaa polun symlinkiksi. Tallennus tarkistaa uudelleen; täysi korjaus
  vaatisi `openat2(RESOLVE_BENEATH)`-pohjaisen tiedostokäsittelyn.
