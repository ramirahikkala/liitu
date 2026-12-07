# liitu

Nopea tekstieditori Linuxille. Rust + GTK4 + GtkSourceView 5. Ei AI-plugareita,
mutta AI-työkalut (esim. Claude Code) voivat ohjata sitä MCP:n kautta: avata
tiedostoja, korostaa koodialueita ja lukea, mitä käyttäjä on valinnut.

![Liitutaulu-teema](docs/liitutaulu.png)

## Ominaisuudet

- **Ilme:** *Liitutaulu* (tumma, oletus) ja *Paperi* (vaalea). Sama paletti värittää
  editorin, välilehdet, puun ja tilarivin.
- **Minikartta** oikeassa reunassa: koko tiedosto pienoiskoossa, liukusäädin näyttää
  näkyvän alueen. Klikkaa tai vedä siirtyäksesi.
- **Git-muutokset rivinumeroiden vieressä:** vihreä = uusi rivi, keltainen = muutettu,
  punainen viiva = rivejä poistettu. Päivittyy kirjoittaessa (verrataan HEADiin).
  Klikkaa palkkia (tai Ctrl+Alt+C) → näet, mitä riveillä oli ennen, ja voit palauttaa
  lohkon HEADin mukaiseksi (Ctrl+Z kumoaa). F8 / Shift+F8 siirtyy muutoksesta toiseen.
- **Blame:** himmeästi rivin perässä tekijä, aika ja viimeisen commitin otsikko.
  Oletuksena kursorin rivillä; Ctrl+Alt+B vaihtaa: kaikki rivit / pois / nykyinen.
- **Muutetut tiedostot:** sivupalkin MUUTOKSET-lista, puussa värit ja M/U/A/D-merkit
  (kansioissa piste), välilehden nimi keltaisena, jos tiedostossa on commitoimatonta.
  Muutoslistan klikkaus avaa tiedoston sellaisenaan ensimmäisen muutoksen kohdalta;
  rivin ±-nappi avaa diffin omaan välilehteen. Ctrl+Alt+D vaihtaa tiedosto ↔ diff.
- **Pikahaku (Ctrl+P / Ctrl+O):** sumea haku projektin tiedostoista (git-repossa
  `git ls-files`, joten .gitignore huomioidaan). `nimi:42` avaa riviltä, `:42` siirtyy
  riville nykyisessä tiedostossa, välilyönti erottaa hakusanat (`ui tab`).
- **Esikatseluvälilehdet (kuten VS Code):** yhden klikkauksen avaus puusta, muutoslistasta,
  historiasta tai pikahausta korvaa edellisen esikatselun (kursiivi otsikko). Muokkaus,
  tuplaklikkaus tai "Pidä auki" tekee välilehdestä pysyvän. Oikea klikkaus välilehteen:
  sulje / muut / oikealla olevat / tallennetut / kaikki, kopioi polku. Keskiklikkaus sulkee.
- **Historia ja pull requestit:** sivupalkin alaosassa commit-graafi (haarat, yhdistämiset,
  haara- ja tagimerkit; klikkaus avaa commitin sisällön) ja avoimet PR:t. PR:t haetaan
  `origin`-remoten mukaan: GitHub `gh`:lla, Azure DevOps `az repos`illa (vaatii
  `az extension add --name azure-devops` ja `az login`). Jos pääsy puuttuu, osiossa lukee
  mitä tehdä. Klikkaus avaa PR:n selaimessa; lista päivittyy 3 min välein.
- **Esikatselu:** markdown natiivisti viereen, HTML omaan ikkunaan.

| Paperi + blame kaikilla riveillä | Commitoimattomat muutokset |
|---|---|
| ![Paperi](docs/paperi.png) | ![Muutokset](docs/muutokset.png) |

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
| Ctrl+P tai Ctrl+O | pikahaku: etsi tiedosto (haussa Ctrl+O = selaa levyltä) |
| Ctrl+N / Ctrl+Shift+O | uusi välilehti / avaa kansio |
| Ctrl+S / Ctrl+Shift+S | tallenna / tallenna nimellä |
| Ctrl+W / Ctrl+Q | sulje välilehti / lopeta |
| Ctrl+F, Enter, Shift+Enter | etsi, seuraava, edellinen |
| Ctrl+Shift+V | esikatselu: markdown viereen, HTML omaan ikkunaan |
| Ctrl+B / Ctrl+Shift+M | tiedostopuu / minikartta näkyviin tai piiloon |
| Ctrl+Alt+D | vaihda: tiedosto ↔ sen commitoimattomat muutokset (diff) |
| Ctrl+Alt+C | muutos kursorin rivillä (sama kuin muutospalkin klikkaus) |
| F8 / Shift+F8 | seuraava / edellinen muutos |
| Ctrl+Alt+B | blame: nykyinen rivi → kaikki rivit → pois |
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
  git.rs        git status / blame / diff ja rivien muutostila (similar-crate)
  ui/           GTK: sovellus, ikkuna, välilehti, sivupalkki,
                theme.rs (paletit → värimaailma + CSS), gitview.rs (blame ja muutospalkit)
crates/liitu-html/  HTML-esikatselu omana prosessinaan (WebKitGTK), jotta
                    liitu ei linkitä WebKitiä
```

## Kehitys

- `LIITU_TIMING=1` kirjoittaa lokiin, montako ms kului ensimmäiseen ruutuun.
- `LIITU_SCREENSHOT=/tmp/x.png` (+ `LIITU_SCREENSHOT_DELAY_MS`,
  `LIITU_SCREENSHOT_ACTION=win.quick-open,win.x`, `LIITU_SCREENSHOT_TYPE=teksti`) ottaa
  kuvakaappauksen ensimmäisestä ikkunasta; näkyvät popoverit tallentuvat omiin kuviinsa.
- Kontissa ilman GPU:ta `GSK_RENDERER=cairo` on selvästi nopein (≈100 ms ensimmäiseen ruutuun).

## Tunnetut rajoitukset

- Ei korvaa-toimintoa, siirry riville -toimintoa eikä ulkoisten muutosten tunnistusta vielä.
- Git-tila päivittyy avattaessa, tallennettaessa, ikkunan saadessa fokuksen ja 5 s välein
  (muutoslista), ei tiedostojärjestelmän muutosten perusteella.
- Markdown-esikatselu ei näytä kuvia eikä vieritä editorin mukana.
- Teema valitaan käynnistyksessä (`theme`-asetus); GTK 4.14 ei seuraa työpöydän tummaa tilaa itse.
- Rajatarkistuksen ja tiedoston lukemisen välissä on pieni aikaikkuna (TOCTOU), jossa
  kontti voisi vaihtaa polun symlinkiksi. Tallennus tarkistaa uudelleen; täysi korjaus
  vaatisi `openat2(RESOLVE_BENEATH)`-pohjaisen tiedostokäsittelyn.
