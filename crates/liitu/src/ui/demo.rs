//! Kehityskäyttöön: demoskripti kuvakaappauksia ja README-animaatiota varten.
//!
//! `LIITU_DEMO=skripti.txt LIITU_DEMO_OUT=hakemisto liitu kansio`
//!
//! Komennot (yksi per rivi, `#` kommentti):
//! - `wait MS` – odota
//! - `action win.x` – aja ikkunan toiminto
//! - `type TEKSTI` – kirjoita fokusoituun kenttään kerralla
//! - `typeslow TEKSTI` – kirjoita merkki kerrallaan, kuva jokaisesta
//! - `enter` – aktivoi fokusoitu kenttä (Enter)
//! - `down N` – siirrä pikahaun valintaa (nuoli alas)
//! - `open POLKU[:RIVI]` – avaa tiedosto
//! - `goto RIVI` – siirrä kursori riville
//! - `scroll RIVI` – vieritä riville (kursori mukana)
//! - `escape` – sulje ponnahdusikkunat
//! - `shot [NIMI]` – kuva: NIMI.png tai frame-NNNN.png (lisätään frames.txt:hen)
//! - `hold MS` – edellisen ruudun näyttöaika animaatiossa
//! - `quit` – lopeta
//!
//! frames.txt: "tiedosto viive_sadasosina" per rivi → ImageMagickille.

use gtk::prelude::*;
use gtk::glib;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use super::window::Win;
use super::App;

pub fn run(app: Rc<App>, win: Rc<Win>, script: String, out: PathBuf) {
    glib::spawn_future_local(async move {
        std::fs::create_dir_all(&out).ok();
        let mut frames: Vec<(String, u32)> = Vec::new();
        let mut n = 0;
        // Odotetaan, että ikkuna on piirretty
        glib::timeout_future(Duration::from_millis(900)).await;
        for raw in script.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (cmd, arg) = line.split_once(' ').unwrap_or((line, ""));
            match cmd {
                "wait" => glib::timeout_future(Duration::from_millis(arg.parse().unwrap_or(300))).await,
                "action" => {
                    WidgetExt::activate_action(&win.window, arg, None).ok();
                    glib::timeout_future(Duration::from_millis(150)).await;
                }
                "type" => set_focused_text(&win, arg),
                "typeslow" => {
                    let mut acc = String::new();
                    for c in arg.chars() {
                        acc.push(c);
                        set_focused_text(&win, &acc);
                        glib::timeout_future(Duration::from_millis(120)).await;
                        n += 1;
                        let name = format!("frame-{n:04}.png");
                        shot(&win, &out.join(&name));
                        frames.push((name, 9));
                    }
                }
                "enter" => {
                    if let Some(f) = gtk::prelude::GtkWindowExt::focus(&win.window) {
                        if let Some(e) = f.ancestor(gtk::SearchEntry::static_type()).or(Some(f)) {
                            e.emit_by_name::<()>("activate", &[]);
                        }
                    }
                    glib::timeout_future(Duration::from_millis(250)).await;
                }
                "down" => {
                    for _ in 0..arg.parse().unwrap_or(1) {
                        win.quick_open_step(1);
                        glib::timeout_future(Duration::from_millis(60)).await;
                    }
                }
                "escape" => {
                    win.close_popovers();
                    glib::timeout_future(Duration::from_millis(150)).await;
                }
                "open" => {
                    let (p, l) = match arg.rsplit_once(':') {
                        Some((p, l)) if l.parse::<u32>().is_ok() => (p, l.parse().ok()),
                        _ => (arg, None),
                    };
                    app.open_path(PathBuf::from(p), l, None, None).ok();
                    glib::timeout_future(Duration::from_millis(400)).await;
                }
                "goto" | "scroll" => {
                    if let (Some(t), Ok(l)) = (win.current_tab(), arg.parse::<u32>()) {
                        t.goto(l, None);
                        t.view.grab_focus();
                    }
                    glib::timeout_future(Duration::from_millis(300)).await;
                }
                "shot" => {
                    let name = if arg.is_empty() {
                        n += 1;
                        format!("frame-{n:04}.png")
                    } else {
                        format!("{arg}.png")
                    };
                    shot(&win, &out.join(&name));
                    if arg.is_empty() {
                        frames.push((name, 8));
                    }
                }
                "hold" => {
                    if let Some(f) = frames.last_mut() {
                        f.1 = arg.parse::<u32>().unwrap_or(1000) / 10;
                    }
                }
                "changeselect" => {
                    win.change_select(arg.parse().unwrap_or(0));
                    glib::timeout_future(Duration::from_millis(500)).await;
                    eprintln!("liitu demo: fokus {}", win.focus_name());
                }
                "treeselect" => {
                    win.tree_select(arg.parse().unwrap_or(0));
                    glib::timeout_future(Duration::from_millis(400)).await;
                    eprintln!("liitu demo: fokus {}", win.focus_name());
                }
                "quit" => break,
                other => eprintln!("liitu demo: tuntematon komento {other}"),
            }
        }
        let mut list = String::new();
        for (f, d) in &frames {
            let _ = writeln!(list, "{f} {d}");
        }
        std::fs::write(out.join("frames.txt"), list).ok();
        eprintln!("liitu demo: valmis, {} ruutua", frames.len());
        std::process::exit(0);
    });
}

fn shot(win: &Win, path: &std::path::Path) {
    if let Err(e) = super::screenshot(&win.window, path) {
        eprintln!("liitu demo: {e}");
    }
}

fn set_focused_text(win: &Win, text: &str) {
    let Some(f) = gtk::prelude::GtkWindowExt::focus(&win.window) else { return };
    if let Some(e) = f.ancestor(gtk::Editable::static_type()).or(Some(f)).and_downcast::<gtk::Editable>() {
        e.set_text(text);
        e.set_position(-1);
    }
}
