//! Pikahaku (Ctrl+P / Ctrl+O): tiedostot ikkunan kontekstista sumealla haulla.
//!
//! - `nimi` → tiedostot, paras osuma ensin
//! - `nimi:42` → avaa tiedosto riviltä 42
//! - `:42` → siirry riville nykyisessä tiedostossa
//!
//! Tiedostolista: `git ls-files` (huomioi .gitignoren) tai hakemistojen läpikäynti,
//! haetaan taustalla ja pidetään välimuistissa.

use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::{fuzzy, search, symbols};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    /// Tiedostot (ja `@` symbolit, `:` rivi)
    Files,
    /// Teksti projektin tiedostoista
    Text,
    /// Kuten Text, lisäksi korvausrivi
    Replace,
}

impl Mode {
    fn is_text(self) -> bool {
        matches!(self, Mode::Text | Mode::Replace)
    }
}

/// Nykyinen tiedosto symbolihakua varten: (teksti, kielitunniste, polku).
pub type Current = (String, String, String);

const MAX_RESULTS: usize = 60;
const MAX_WALK_FILES: usize = 100_000;
const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", "__pycache__", ".venv", "dist", "build"];

/// Tiedostot hakemiston alta suhteellisina polkuina.
pub fn list_files(base: &Path) -> Vec<String> {
    if crate::git::repo_root_of_dir(base).is_some() {
        // Seuratut tiedostot alimoduuleineen + seuraamattomat (git ei salli molempia yhdessä kutsussa)
        let run = |args: &[&str]| -> Option<Vec<String>> {
            let out = Command::new("git").arg("-C").arg(base).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
            out.status.success().then(|| {
                String::from_utf8_lossy(&out.stdout).split('\0').filter(|s| !s.is_empty()).map(String::from).collect()
            })
        };
        if let Some(mut files) = run(&["ls-files", "-z", "--cached", "--recurse-submodules"]) {
            files.extend(run(&["ls-files", "-z", "--others", "--exclude-standard"]).unwrap_or_default());
            files.sort();
            files.dedup();
            return files;
        }
    }
    let mut files = Vec::new();
    let mut stack = vec![base.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !name.starts_with('.') && !SKIP_DIRS.contains(&name.as_ref()) {
                    stack.push(e.path());
                }
            } else if let Ok(rel) = e.path().strip_prefix(base) {
                files.push(rel.to_string_lossy().into_owned());
                if files.len() >= MAX_WALK_FILES {
                    return files;
                }
            }
        }
    }
    files.sort();
    files
}

/// `nimi:42` → ("nimi", Some(42)); `:42` → ("", Some(42)).
fn split_query(q: &str) -> (&str, Option<u32>) {
    match q.rsplit_once(':') {
        Some((head, tail)) if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) => {
            (head, tail.parse().ok().filter(|&n| n > 0))
        }
        _ => (q, None),
    }
}

enum Item {
    File { path: PathBuf, line: Option<u32> },
    GotoLine(u32),
}

struct Index {
    base: PathBuf,
    files: Rc<Vec<String>>,
    loaded: Instant,
}

pub struct QuickOpen {
    popover: gtk::Popover,
    entry: gtk::SearchEntry,
    list: gtk::ListBox,
    hint: gtk::Label,
    items: RefCell<Vec<Item>>,
    index: RefCell<Option<Index>>,
    loading: RefCell<Option<PathBuf>>,
    /// Avoimet välilehdet (tyhjällä haulla ensin)
    open_tabs: RefCell<Vec<PathBuf>>,
    on_open: Box<dyn Fn(PathBuf, Option<u32>)>,
    on_goto_line: Box<dyn Fn(u32)>,
    on_browse: Box<dyn Fn()>,
    mode: Cell<Mode>,
    base: RefCell<Option<PathBuf>>,
    current: RefCell<Option<Current>>,
    symbols: RefCell<Option<Vec<symbols::Symbol>>>,
    search_gen: Cell<u64>,
    search_timer: RefCell<Option<glib::SourceId>>,
    replace_row: gtk::Box,
    replace_entry: gtk::Entry,
    replace_btn: gtk::Button,
    /// Onko polulla tallentamattomia muutoksia välilehdessä (niitä ei korvata levyllä)
    is_dirty: RefCell<Option<Box<dyn Fn(&Path) -> bool>>>,
}

impl QuickOpen {
    pub fn new(
        parent: &impl IsA<gtk::Widget>,
        on_open: impl Fn(PathBuf, Option<u32>) + 'static,
        on_goto_line: impl Fn(u32) + 'static,
        on_browse: impl Fn() + 'static,
    ) -> Rc<QuickOpen> {
        let entry = gtk::SearchEntry::builder()
            .placeholder_text(crate::tr!("Etsi tiedosto…   (nimi:rivi avaa riviltä, :rivi siirtyy riville)", "Find file…"))
            .hexpand(true)
            .build();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Browse)
            .activate_on_single_click(true)
            .css_classes(["liitu-quickopen-list"])
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .min_content_width(640)
            .max_content_height(440)
            .build();
        let hint = gtk::Label::builder().xalign(0.0).css_classes(["liitu-quickopen-hint"]).build();
        let replace_entry = gtk::Entry::builder()
            .placeholder_text(crate::tr!("Korvaa tällä…", "Replace with…"))
            .hexpand(true)
            .build();
        let replace_btn = gtk::Button::with_label(crate::trs!("Korvaa kaikki", "Replace all"));
        replace_btn.set_sensitive(false);
        let replace_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        replace_row.append(&replace_entry);
        replace_row.append(&replace_btn);
        replace_row.set_visible(false);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.add_css_class("liitu-quickopen");
        content.set_width_request(640);
        content.append(&entry);
        content.append(&replace_row);
        content.append(&scroller);
        content.append(&hint);
        let popover = gtk::Popover::builder()
            .child(&content)
            .position(gtk::PositionType::Bottom)
            .has_arrow(false)
            .autohide(true)
            .build();
        popover.set_parent(parent);

        let qo = Rc::new(QuickOpen {
            popover,
            entry,
            list,
            hint,
            items: RefCell::new(Vec::new()),
            index: RefCell::new(None),
            loading: RefCell::new(None),
            open_tabs: RefCell::new(Vec::new()),
            on_open: Box::new(on_open),
            on_goto_line: Box::new(on_goto_line),
            on_browse: Box::new(on_browse),
            mode: Cell::new(Mode::Files),
            base: RefCell::new(None),
            current: RefCell::new(None),
            symbols: RefCell::new(None),
            search_gen: Cell::new(0),
            search_timer: RefCell::new(None),
            replace_row,
            replace_entry,
            replace_btn,
            is_dirty: RefCell::new(None),
        });
        let w = Rc::downgrade(&qo);
        qo.replace_btn.connect_clicked(move |_| {
            if let Some(q) = w.upgrade() {
                q.replace_all();
            }
        });
        // Esc korvauskentässä sulkee
        let keys = gtk::EventControllerKey::new();
        let w = Rc::downgrade(&qo);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                if let Some(q) = w.upgrade() {
                    q.popover.popdown();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        qo.replace_entry.add_controller(keys);

        let w = Rc::downgrade(&qo);
        qo.entry.connect_search_changed(move |_| {
            if let Some(q) = w.upgrade() {
                q.refilter();
            }
        });
        let w = Rc::downgrade(&qo);
        qo.entry.connect_activate(move |_| {
            if let Some(q) = w.upgrade() {
                let idx = q.list.selected_row().map(|r| r.index()).unwrap_or(0);
                q.activate(idx.max(0) as usize);
            }
        });
        let w = Rc::downgrade(&qo);
        qo.list.connect_row_activated(move |_, row| {
            if let Some(q) = w.upgrade() {
                q.activate(row.index().max(0) as usize);
            }
        });
        // Nuolinäppäimet listassa, vaikka fokus on hakukentässä
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let w = Rc::downgrade(&qo);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(q) = w.upgrade() else { return glib::Propagation::Proceed };
            use gtk::gdk::Key;
            let step = match key {
                // SearchEntry nielaisee Escin itse; suljetaan haku suoraan
                Key::Escape => {
                    q.popover.popdown();
                    return glib::Propagation::Stop;
                }
                Key::Down => 1,
                Key::Up => -1,
                Key::Page_Down => 10,
                Key::Page_Up => -10,
                Key::o if state.contains(gtk::gdk::ModifierType::CONTROL_MASK) => {
                    q.popover.popdown();
                    (q.on_browse)();
                    return glib::Propagation::Stop;
                }
                _ => return glib::Propagation::Proceed,
            };
            q.move_selection(step);
            glib::Propagation::Stop
        });
        qo.entry.add_controller(keys);
        let w = Rc::downgrade(&qo);
        qo.entry.connect_stop_search(move |_| {
            if let Some(q) = w.upgrade() {
                q.popover.popdown();
            }
        });
        qo
    }

    pub fn set_dirty_check(&self, f: impl Fn(&Path) -> bool + 'static) {
        *self.is_dirty.borrow_mut() = Some(Box::new(f));
    }

    /// Korvaa kaikki osumat projektin tiedostoissa levyllä. Avoimet, muuttamattomat
    /// välilehdet päivittyvät tiedostovahdin kautta; tallentamattomat ohitetaan.
    fn replace_all(self: &Rc<Self>) {
        let Some(base) = self.base.borrow().clone() else { return };
        let query = self.entry.text().trim().to_string();
        let repl = self.replace_entry.text().to_string();
        if query.chars().count() < 2 {
            return;
        }
        let files = match search::files_matching(&base, &query) {
            Ok(f) => f,
            Err(e) => return self.hint.set_text(&e),
        };
        let dirty = self.is_dirty.borrow();
        let skip = |p: &Path| dirty.as_ref().is_some_and(|f| f(p));
        let (hits, changed, skipped) = search::replace_in_files(&files, &query, &repl, &skip);
        drop(dirty);
        let mut msg = crate::tr!("Korvattiin {} osumaa {} tiedostossa", "Replaced {} matches in {} files", hits, changed);
        if !skipped.is_empty() {
            msg += &crate::tr!(
                " · ohitettiin {} tallentamatonta tiedostoa",
                " · skipped {} files with unsaved changes",
                skipped.len()
            );
        }
        self.refilter();
        // Haku tyhjenee korvauksen jälkeen; näytetään tulos sen sijaan
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(400), move || {
            if let Some(q) = weak.upgrade() {
                q.hint.set_text(&msg);
            }
        });
    }

    /// Avaa haun. `base`: hakemisto, jonka tiedostoista haetaan.
    pub fn show(
        self: &Rc<Self>,
        mode: Mode,
        base: Option<PathBuf>,
        open_tabs: Vec<PathBuf>,
        current: Option<Current>,
        initial: &str,
    ) {
        self.mode.set(mode);
        *self.open_tabs.borrow_mut() = open_tabs;
        *self.current.borrow_mut() = current;
        *self.symbols.borrow_mut() = None;
        *self.base.borrow_mut() = base.clone();
        self.entry.set_placeholder_text(Some(&match mode {
            Mode::Files => crate::tr!("Etsi tiedosto…   @symboli · :rivi · nimi:rivi", "Find file…   @symbol · :line · name:line"),
            Mode::Text | Mode::Replace => crate::tr!("Hae projektin tiedostoista…", "Search in project files…"),
        }));
        self.replace_row.set_visible(mode == Mode::Replace);
        if let (Mode::Files, Some(base)) = (mode, base) {
            let stale = match &*self.index.borrow() {
                Some(i) => i.base != base || i.loaded.elapsed() > Duration::from_secs(5),
                None => true,
            };
            if stale {
                self.load(base);
            }
        }
        let parent = self.popover.parent().expect("popoverilla on vanhempi");
        let w = parent.width();
        self.popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(w / 2, 8, 1, 1)));
        // Tyhjennetään vanhat tulokset ennen avausta
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        self.items.borrow_mut().clear();
        self.entry.set_text(initial);
        self.refilter();
        self.popover.popup();
        self.entry.grab_focus();
        if initial == "@" {
            self.entry.set_position(-1);
        } else {
            self.entry.select_region(0, -1);
        }
    }

    fn load(self: &Rc<Self>, base: PathBuf) {
        if self.loading.borrow().as_ref() == Some(&base) {
            return;
        }
        *self.loading.borrow_mut() = Some(base.clone());
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let b = base.clone();
            let Ok(files) = gio::spawn_blocking(move || list_files(&b)).await else { return };
            let Some(q) = weak.upgrade() else { return };
            *q.loading.borrow_mut() = None;
            *q.index.borrow_mut() = Some(Index { base, files: Rc::new(files), loaded: Instant::now() });
            if q.popover.is_visible() {
                q.refilter();
            }
        });
    }

    fn refilter(self: &Rc<Self>) {
        let text = self.entry.text();
        if self.mode.get().is_text() {
            return self.schedule_text_search(text.to_string());
        }
        if let Some(q) = text.trim_start().strip_prefix('@') {
            return self.filter_symbols(q.trim());
        }
        self.filter_files(&text);
    }

    fn filter_symbols(&self, query: &str) {
        if self.symbols.borrow().is_none() {
            let syms = self.current.borrow().as_ref().map(|(t, l, p)| symbols::extract(t, l, p)).unwrap_or_default();
            *self.symbols.borrow_mut() = Some(syms);
        }
        let syms = self.symbols.borrow();
        let syms = syms.as_deref().unwrap_or(&[]);
        let mut scored: Vec<(i32, &symbols::Symbol, Vec<usize>)> = syms
            .iter()
            .filter_map(|s| fuzzy::score(query, &s.name).map(|(sc, idx)| (sc, s, idx)))
            .collect();
        if !query.is_empty() {
            scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.line.cmp(&b.1.line)));
        }
        let mut items = Vec::new();
        let mut rows = Vec::new();
        for (_, s, idx) in scored.into_iter().take(MAX_RESULTS * 4) {
            let indent = "  ".repeat(if query.is_empty() { s.depth.min(6) } else { 0 });
            rows.push((
                format!("{indent}{}", mark(&s.name, &idx)),
                format!("{} · {}", glib::markup_escape_text(&s.kind), s.line),
            ));
            items.push(Item::GotoLine(s.line));
        }
        let hint = if self.current.borrow().is_none() {
            crate::tr!("Ei avointa tiedostoa", "No open file")
        } else if syms.is_empty() {
            crate::tr!("Tiedostosta ei löytynyt symboleita", "No symbols found in this file")
        } else {
            crate::tr!("{} symbolia · Enter siirtyy · Esc sulje", "{} symbols · Enter jumps · Esc closes", syms.len())
        };
        self.set_rows(rows, items, &hint);
    }

    fn schedule_text_search(self: &Rc<Self>, query: String) {
        if let Some(id) = self.search_timer.borrow_mut().take() {
            id.remove();
        }
        let generation = self.search_gen.get() + 1;
        self.search_gen.set(generation);
        let Some(base) = self.base.borrow().clone() else {
            return self.set_rows(Vec::new(), Vec::new(), &crate::tr!("Ei kansiota, josta hakea", "No folder to search"));
        };
        self.replace_btn.set_sensitive(false);
        if query.trim().chars().count() < 2 {
            return self.set_rows(Vec::new(), Vec::new(), &crate::tr!("Kirjoita vähintään 2 merkkiä", "Type at least 2 characters"));
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(150), move || {
            let Some(q) = weak.upgrade() else { return };
            *q.search_timer.borrow_mut() = None;
            q.hint.set_text(&crate::tr!("Haetaan…", "Searching…"));
            let weak = Rc::downgrade(&q);
            glib::spawn_future_local(async move {
                let (b, qs) = (base.clone(), query.clone());
                let res = gio::spawn_blocking(move || search::search(&b, &qs)).await;
                let Some(q) = weak.upgrade() else { return };
                if q.search_gen.get() != generation {
                    return; // uudempi haku jo käynnissä
                }
                let (matches, truncated) = match res {
                    Ok(Ok(r)) => r,
                    Ok(Err(e)) => return q.set_rows(Vec::new(), Vec::new(), &e),
                    Err(_) => return,
                };
                let files: std::collections::HashSet<&str> = matches.iter().map(|m| m.path.as_str()).collect();
                let hint = if matches.is_empty() {
                    crate::tr!("Ei osumia", "No matches")
                } else if truncated {
                    crate::tr!("Yli {} osumaa – tarkenna hakua", "Over {} matches – refine your search", search::MAX_RESULTS)
                } else {
                    crate::tr!(
                        "{} osumaa {} · Enter avaa · Esc sulje",
                        "{} matches in {} · Enter opens · Esc closes",
                        matches.len(),
                        if files.len() == 1 { crate::tr!("1 tiedostossa", "1 file") } else { crate::tr!("{} tiedostossa", "{} files", files.len()) }
                    )
                };
                q.replace_btn.set_sensitive(!matches.is_empty());
                q.replace_btn.set_label(&if matches.is_empty() || truncated {
                    crate::tr!("Korvaa kaikki", "Replace all")
                } else if files.len() == 1 {
                    crate::tr!("Korvaa kaikki (1 tiedosto)", "Replace all (1 file)")
                } else {
                    crate::tr!("Korvaa kaikki ({} tiedostoa)", "Replace all ({} files)", files.len())
                });
                let mut rows = Vec::new();
                let mut items = Vec::new();
                for m in &matches {
                    let ranges = search::highlight_ranges(&m.text, query.trim());
                    rows.push((mark_ranges(&m.text, &ranges), format!("{}:{}", glib::markup_escape_text(&m.path), m.line)));
                    items.push(Item::File { path: search::full_path(&base, m), line: Some(m.line) });
                }
                q.set_rows(rows, items, &hint);
            });
        });
        *self.search_timer.borrow_mut() = Some(id);
    }

    /// Täyttää listan: (pääteksti markupina, lisätieto markupina).
    fn set_rows(&self, rows: Vec<(String, String)>, items: Vec<Item>, hint: &str) {
        self.hint.set_text(hint);
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let text_mode = self.mode.get().is_text();
        for (name, detail) in &rows {
            let name_l = gtk::Label::builder()
                .use_markup(true)
                .label(name)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            let dir_l = gtk::Label::builder()
                .use_markup(true)
                .label(detail)
                .xalign(if text_mode { 1.0 } else { 0.0 })
                .hexpand(!text_mode)
                .ellipsize(gtk::pango::EllipsizeMode::Start)
                .css_classes(["liitu-quickopen-dir"])
                .build();
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            if text_mode {
                name_l.set_hexpand(true);
                name_l.add_css_class("liitu-quickopen-code");
                dir_l.set_max_width_chars(36);
            }
            b.append(&name_l);
            b.append(&dir_l);
            self.list.append(&gtk::ListBoxRow::builder().child(&b).build());
        }
        if let Some(first) = self.list.row_at_index(0) {
            self.list.select_row(Some(&first));
        }
        *self.items.borrow_mut() = items;
    }

    fn filter_files(&self, text: &str) {
        let (query, line) = split_query(text.trim());
        let mut items = Vec::new();
        let mut rows: Vec<(String, String)> = Vec::new(); // nimi, hakemisto (markup)

        if query.is_empty() {
            if let Some(l) = line {
                items.push(Item::GotoLine(l));
                rows.push((crate::tr!("Siirry riville {}", "Go to line {}", l), String::new()));
            }
        }

        let index = self.index.borrow();
        let base = index.as_ref().map(|i| i.base.clone());
        let tabs = self.open_tabs.borrow();
        if query.is_empty() && line.is_none() {
            // Tyhjä haku: avoimet välilehdet, sitten tiedostot aakkosjärjestyksessä
            for p in tabs.iter() {
                let rel = display_rel(p, base.as_deref());
                items.push(Item::File { path: p.clone(), line: None });
                rows.push(split_name(&rel, &[]));
            }
            if let Some(i) = index.as_ref() {
                for f in i.files.iter() {
                    if rows.len() >= MAX_RESULTS {
                        break;
                    }
                    let p = i.base.join(f);
                    if tabs.contains(&p) {
                        continue;
                    }
                    items.push(Item::File { path: p, line: None });
                    rows.push(split_name(f, &[]));
                }
            }
        } else if !query.is_empty() {
            let mut scored: Vec<(i32, PathBuf, String, Vec<usize>)> = Vec::new();
            if let Some(i) = index.as_ref() {
                for f in i.files.iter() {
                    if let Some((s, idx)) = fuzzy::score(query, f) {
                        scored.push((s, i.base.join(f), f.clone(), idx));
                    }
                }
            }
            // Avoimet välilehdet, jotka eivät ole indeksissä (eri kansio)
            for p in tabs.iter() {
                if scored.iter().any(|(_, sp, _, _)| sp == p) {
                    continue;
                }
                let rel = display_rel(p, base.as_deref());
                if let Some((s, idx)) = fuzzy::score(query, &rel) {
                    scored.push((s, p.clone(), rel, idx));
                }
            }
            // Avoimet välilehdet pienellä bonuksella
            for (s, p, _, _) in scored.iter_mut() {
                if tabs.contains(p) {
                    *s += 5;
                }
            }
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.len().cmp(&b.2.len())).then_with(|| a.2.cmp(&b.2)));
            for (_, p, rel, idx) in scored.into_iter().take(MAX_RESULTS) {
                items.push(Item::File { path: p, line });
                rows.push(split_name(&rel, &idx));
            }
        }

        let count = index.as_ref().map(|i| i.files.len()).unwrap_or(0);
        let loading = self.loading.borrow().is_some();
        let hint = if loading && count == 0 {
            crate::tr!("Luetaan tiedostoja…", "Reading files…")
        } else {
            crate::tr!(
                "{} tiedostoa · Enter avaa · @ symbolit · Ctrl+Shift+F hae tekstiä · Esc sulje",
                "{} files · Enter opens · @ symbols · Ctrl+Shift+F search text · Esc closes",
                count
            )
        };
        drop(index);
        drop(tabs);
        self.set_rows(rows, items, &hint);
    }

    pub fn move_selection(&self, step: i32) {
        let n = self.items.borrow().len() as i32;
        if n == 0 {
            return;
        }
        let cur = self.list.selected_row().map(|r| r.index()).unwrap_or(0);
        let next = (cur + step).clamp(0, n - 1);
        if let Some(row) = self.list.row_at_index(next) {
            self.list.select_row(Some(&row));
            // Rivin fokusointi vierittää sen näkyviin; fokus takaisin hakukenttään
            row.grab_focus();
            self.entry.grab_focus();
            self.entry.set_position(-1);
        }
    }

    pub fn close(&self) {
        self.popover.popdown();
    }

    fn activate(&self, idx: usize) {
        let item = {
            let items = self.items.borrow();
            match items.get(idx) {
                Some(Item::File { path, line }) => Item::File { path: path.clone(), line: *line },
                Some(Item::GotoLine(l)) => Item::GotoLine(*l),
                None => return,
            }
        };
        self.popover.popdown();
        match item {
            Item::File { path, line } => (self.on_open)(path, line),
            Item::GotoLine(l) => (self.on_goto_line)(l),
        }
    }
}

fn display_rel(p: &Path, base: Option<&Path>) -> String {
    match base.and_then(|b| p.strip_prefix(b).ok()) {
        Some(rel) => rel.to_string_lossy().into_owned(),
        None => p.to_string_lossy().into_owned(),
    }
}

/// Teksti markupiksi, annetut tavuindeksit lihavoituina.
fn mark(text: &str, idx: &[usize]) -> String {
    let mut out = String::new();
    for (b, c) in text.char_indices() {
        let esc = glib::markup_escape_text(&c.to_string()).to_string();
        if idx.contains(&b) {
            out.push_str(&format!("<b><u>{esc}</u></b>"));
        } else {
            out.push_str(&esc);
        }
    }
    out
}

/// Teksti markupiksi, tavuvälit korostettuina.
fn mark_ranges(text: &str, ranges: &[(usize, usize)]) -> String {
    let mut out = String::new();
    let mut pos = 0;
    for &(s, e) in ranges {
        if s < pos || e > text.len() || !text.is_char_boundary(s) || !text.is_char_boundary(e) {
            continue;
        }
        out.push_str(&glib::markup_escape_text(&text[pos..s]));
        out.push_str(&format!("<span weight=\"bold\" underline=\"single\">{}</span>", glib::markup_escape_text(&text[s..e])));
        pos = e;
    }
    out.push_str(&glib::markup_escape_text(&text[pos..]));
    out
}

/// Polku → (nimi markupina osumat lihavoituina, hakemisto markupina).
fn split_name(rel: &str, idx: &[usize]) -> (String, String) {
    let name_start = rel.rfind('/').map(|i| i + 1).unwrap_or(0);
    let shifted: Vec<usize> = idx.iter().filter(|&&i| i >= name_start).map(|i| i - name_start).collect();
    let name = mark(&rel[name_start..], &shifted);
    let dir = glib::markup_escape_text(rel[..name_start].trim_end_matches('/')).to_string();
    (name, dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_line_suffix() {
        assert_eq!(split_query("tab.rs:42"), ("tab.rs", Some(42)));
        assert_eq!(split_query(":7"), ("", Some(7)));
        assert_eq!(split_query("tab"), ("tab", None));
        assert_eq!(split_query("a:b"), ("a:b", None));
    }
}
