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
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::fuzzy;

const MAX_RESULTS: usize = 60;
const MAX_WALK_FILES: usize = 100_000;
const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", "__pycache__", ".venv", "dist", "build"];

/// Tiedostot hakemiston alta suhteellisina polkuina.
pub fn list_files(base: &Path) -> Vec<String> {
    if crate::git::repo_root_of_dir(base).is_some() {
        let out = Command::new("git")
            .arg("-C")
            .arg(base)
            .args(["ls-files", "-z", "--cached", "--others", "--exclude-standard"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        if let Ok(out) = out {
            if out.status.success() {
                let mut files: Vec<String> = String::from_utf8_lossy(&out.stdout)
                    .split('\0')
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect();
                files.sort();
                files.dedup();
                return files;
            }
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
}

impl QuickOpen {
    pub fn new(
        parent: &impl IsA<gtk::Widget>,
        on_open: impl Fn(PathBuf, Option<u32>) + 'static,
        on_goto_line: impl Fn(u32) + 'static,
        on_browse: impl Fn() + 'static,
    ) -> Rc<QuickOpen> {
        let entry = gtk::SearchEntry::builder()
            .placeholder_text("Etsi tiedosto…   (nimi:rivi avaa riviltä, :rivi siirtyy riville)")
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
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.add_css_class("liitu-quickopen");
        content.set_width_request(640);
        content.append(&entry);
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
        });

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

    /// Avaa haun. `base`: hakemisto, jonka tiedostoista haetaan.
    pub fn show(self: &Rc<Self>, base: Option<PathBuf>, open_tabs: Vec<PathBuf>) {
        *self.open_tabs.borrow_mut() = open_tabs;
        if let Some(base) = base {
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
        self.entry.set_text("");
        self.refilter();
        self.popover.popup();
        self.entry.grab_focus();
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

    fn refilter(&self) {
        let text = self.entry.text();
        let (query, line) = split_query(text.trim());
        let mut items = Vec::new();
        let mut rows: Vec<(String, String, Vec<usize>)> = Vec::new(); // nimi, hakemisto, korostukset

        if query.is_empty() {
            if let Some(l) = line {
                items.push(Item::GotoLine(l));
                rows.push((format!("Siirry riville {l}"), String::new(), Vec::new()));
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
        self.hint.set_text(&if loading && count == 0 {
            "Luetaan tiedostoja…".to_string()
        } else {
            format!("{count} tiedostoa · Enter avaa · ↑↓ valitse · Ctrl+O selaa levyltä · Esc sulje")
        });
        drop(index);
        drop(tabs);

        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        for (name, dir, _) in &rows {
            let name_l = gtk::Label::builder().use_markup(true).label(name).xalign(0.0).build();
            let dir_l = gtk::Label::builder()
                .label(dir)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::Start)
                .css_classes(["liitu-quickopen-dir"])
                .build();
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            b.append(&name_l);
            b.append(&dir_l);
            self.list.append(&gtk::ListBoxRow::builder().child(&b).build());
        }
        if let Some(first) = self.list.row_at_index(0) {
            self.list.select_row(Some(&first));
        }
        *self.items.borrow_mut() = items;
    }

    fn move_selection(&self, step: i32) {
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

/// Polku → (nimi markupina osumat lihavoituina, hakemisto, -).
fn split_name(rel: &str, idx: &[usize]) -> (String, String, Vec<usize>) {
    let name_start = rel.rfind('/').map(|i| i + 1).unwrap_or(0);
    let mut name = String::new();
    for (b, c) in rel[name_start..].char_indices() {
        let esc = glib::markup_escape_text(&c.to_string()).to_string();
        if idx.contains(&(b + name_start)) {
            name.push_str(&format!("<b><u>{esc}</u></b>"));
        } else {
            name.push_str(&esc);
        }
    }
    let dir = rel[..name_start].trim_end_matches('/').to_string();
    (name, dir, Vec::new())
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
