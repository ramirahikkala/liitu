//! Yksi välilehti: GtkSourceView, korostukset ja markdown-esikatselu.

use gtk::prelude::*;
use gtk::{gio, glib};
use sourceview5::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use crate::paths::canonicalize_lenient;

const HL_CATEGORY: &str = "liitu-highlight";
/// Yksi korostus voi kattaa enintään näin monta riviä.
const MAX_HL_LINES: u32 = 10_000;

pub struct Preview {
    scroller: gtk::ScrolledWindow,
    changed_handler: glib::SignalHandlerId,
    timer: Rc<RefCell<Option<glib::SourceId>>>,
}

pub struct Tab {
    pub path: RefCell<Option<PathBuf>>,
    /// Sallitut juuret, jos tiedosto avattiin kontista. Tarkistetaan uudelleen tallennettaessa.
    pub guard: RefCell<Option<Vec<PathBuf>>>,
    pub buffer: sourceview5::Buffer,
    pub view: sourceview5::View,
    /// Notebookin sivu.
    pub root: gtk::Box,
    pub label: gtk::Label,
    pub close_button: gtk::Button,
    paned: gtk::Paned,
    highlights: RefCell<Vec<(u32, u32)>>,
    note_revealer: gtk::Revealer,
    note_label: gtk::Label,
    preview: RefCell<Option<Preview>>,
    search: RefCell<Option<sourceview5::SearchContext>>,
    untitled_no: Cell<u32>,
}

pub fn guess_language(path: Option<&Path>, text: &str) -> Option<sourceview5::Language> {
    let lm = sourceview5::LanguageManager::default();
    let name = path.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
    if let Some(l) = lm.guess_language(name.as_deref(), None) {
        return Some(l);
    }
    // Sisällön perusteella (shebang, tiedostot ilman päätettä)
    let head = &text.as_bytes()[..text.len().min(4096)];
    let (ct, _) = gio::content_type_guess(name.as_deref(), head);
    lm.guess_language(name.as_deref(), Some(&ct))
}

/// Käyttääkö tiedosto sarkaimia sisennykseen?
fn uses_tabs(text: &str) -> bool {
    let (mut tabs, mut spaces) = (0, 0);
    for line in text.lines().take(2000) {
        if line.starts_with('\t') {
            tabs += 1;
        } else if line.starts_with("  ") {
            spaces += 1;
        }
    }
    tabs > spaces
}

impl Tab {
    pub fn new(
        path: Option<PathBuf>,
        text: &str,
        scheme: Option<&sourceview5::StyleScheme>,
        untitled_no: u32,
    ) -> Rc<Tab> {
        let buffer = sourceview5::Buffer::new(None::<&gtk::TextTagTable>);
        buffer.set_highlight_matching_brackets(true);
        if let Some(s) = scheme {
            buffer.set_style_scheme(Some(s));
        }
        if let Some(lang) = guess_language(path.as_deref(), text) {
            buffer.set_language(Some(&lang));
        }
        buffer.begin_irreversible_action();
        buffer.set_text(text);
        buffer.end_irreversible_action();
        buffer.set_modified(false);
        buffer.place_cursor(&buffer.start_iter());

        let view = sourceview5::View::with_buffer(&buffer);
        view.set_show_line_numbers(true);
        view.set_highlight_current_line(true);
        view.set_auto_indent(true);
        view.set_indent_on_tab(true);
        view.set_smart_backspace(true);
        view.set_tab_width(4);
        view.set_insert_spaces_instead_of_tabs(!uses_tabs(text));
        view.set_monospace(true);
        view.set_left_margin(6);
        view.set_bottom_margin(200);
        view.add_css_class("liitu-editor");

        let scroller = gtk::ScrolledWindow::builder()
            .child(&view)
            .hexpand(true)
            .vexpand(true)
            .build();
        let paned = gtk::Paned::builder()
            .orientation(gtk::Orientation::Horizontal)
            .start_child(&scroller)
            .resize_start_child(true)
            .shrink_start_child(false)
            .vexpand(true)
            .build();

        let note_label = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .selectable(true)
            .build();
        let note_clear = gtk::Button::with_label("Tyhjennä (Esc)");
        note_clear.add_css_class("flat");
        let note_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        note_box.add_css_class("liitu-note");
        note_box.append(&note_label);
        note_box.append(&note_clear);
        let note_revealer = gtk::Revealer::builder()
            .child(&note_box)
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .transition_duration(120)
            .build();

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&paned);
        root.append(&note_revealer);

        // Korostus rivimerkinnöillä: värittää koko rivin (myös tyhjät) ja seuraa muokkauksia.
        let hl_attrs = sourceview5::MarkAttributes::new();
        hl_attrs.set_background(&gtk::gdk::RGBA::new(1.0, 0.75, 0.0, 0.22));
        view.set_mark_attributes(HL_CATEGORY, &hl_attrs, 10);

        let label = gtk::Label::new(None);
        let close_button = gtk::Button::with_label("×");
        close_button.add_css_class("flat");
        close_button.add_css_class("liitu-tab-close");

        let tab = Rc::new(Tab {
            path: RefCell::new(path),
            guard: RefCell::new(None),
            buffer,
            view,
            root,
            label,
            close_button,
            paned,
            highlights: RefCell::new(Vec::new()),
            note_revealer,
            note_label,
            preview: RefCell::new(None),
            search: RefCell::new(None),
            untitled_no: Cell::new(untitled_no),
        });

        let weak = Rc::downgrade(&tab);
        note_clear.connect_clicked(move |_| {
            if let Some(t) = weak.upgrade() {
                t.clear_highlights();
            }
        });
        let weak = Rc::downgrade(&tab);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                if let Some(t) = weak.upgrade() {
                    if !t.highlights.borrow().is_empty() {
                        t.clear_highlights();
                        return glib::Propagation::Stop;
                    }
                }
            }
            glib::Propagation::Proceed
        });
        tab.view.add_controller(keys);
        tab.update_label();
        tab
    }

    pub fn display_name(&self) -> String {
        match &*self.path.borrow() {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string()),
            None => match self.untitled_no.get() {
                0 | 1 => "Nimetön".into(),
                n => format!("Nimetön {n}"),
            },
        }
    }

    pub fn update_label(&self) {
        let mut name = self.display_name();
        if self.buffer.is_modified() {
            name.push_str(" •");
        }
        self.label.set_text(&name);
        if let Some(p) = &*self.path.borrow() {
            self.label.set_tooltip_text(Some(&p.display().to_string()));
        }
    }

    pub fn line_count(&self) -> u32 {
        self.buffer.line_count().max(1) as u32
    }

    fn line_iter(&self, line: u32) -> gtk::TextIter {
        let l = line.saturating_sub(1).min(self.line_count() - 1) as i32;
        self.buffer.iter_at_line(l).unwrap_or_else(|| self.buffer.end_iter())
    }

    fn line_end_iter(&self, line: u32) -> gtk::TextIter {
        let mut it = self.line_iter(line);
        if !it.ends_line() {
            it.forward_to_line_end();
        }
        it
    }

    /// Vierittää rivin näkyviin (keskelle) heti, kun näkymä on asemoitu.
    pub fn scroll_to_line(&self, line: u32) {
        let mark = self.buffer.create_mark(None, &self.line_iter(line), true);
        let view = self.view.clone();
        let buffer = self.buffer.clone();
        glib::idle_add_local_once(move || {
            view.scroll_to_mark(&mark, 0.0, true, 0.0, 0.35);
            buffer.delete_mark(&mark);
        });
    }

    pub fn goto(&self, line: u32, end_line: Option<u32>) {
        let start = self.line_iter(line);
        match end_line {
            Some(e) if e > line => {
                let mut end = self.line_end_iter(e);
                if !end.is_end() {
                    end.forward_char();
                }
                self.buffer.select_range(&start, &end);
            }
            _ => self.buffer.place_cursor(&start),
        }
        self.scroll_to_line(line);
    }

    pub fn add_highlight(&self, start: u32, end: u32, note: Option<&str>) -> Result<(), String> {
        let lines = self.line_count();
        if start > lines {
            return Err(format!("tiedostossa on vain {lines} riviä"));
        }
        let end = end.min(lines).min(start + MAX_HL_LINES - 1);
        for l in start..=end {
            self.buffer.create_source_mark(None, HL_CATEGORY, &self.line_iter(l));
        }
        let s = self.line_iter(start);
        self.highlights.borrow_mut().push((start, end));

        let range = if start == end { format!("Rivi {start}") } else { format!("Rivit {start}–{end}") };
        let text = match note {
            Some(n) if !n.trim().is_empty() => format!("{range}: {}", n.trim()),
            _ => range,
        };
        let prev = self.note_label.text();
        let combined = if self.note_revealer.reveals_child() && !prev.is_empty() {
            format!("{prev}\n{text}")
        } else {
            text
        };
        self.note_label.set_text(&combined);
        self.note_revealer.set_reveal_child(true);
        self.buffer.place_cursor(&s);
        self.scroll_to_line(start);
        Ok(())
    }

    pub fn clear_highlights(&self) {
        let (s, e) = self.buffer.bounds();
        self.buffer.remove_source_marks(&s, &e, Some(HL_CATEGORY));
        self.highlights.borrow_mut().clear();
        self.note_revealer.set_reveal_child(false);
        self.note_label.set_text("");
    }

    pub fn highlights(&self) -> Vec<(u32, u32)> {
        self.highlights.borrow().clone()
    }

    pub fn cursor_line(&self) -> u32 {
        self.buffer.iter_at_mark(&self.buffer.get_insert()).line() as u32 + 1
    }

    /// (alkurivi, loppurivi, teksti) tai None, jos mitään ei ole valittu.
    pub fn selection(&self) -> Option<(u32, u32, String)> {
        let (s, e) = self.buffer.selection_bounds()?;
        let text = self.buffer.text(&s, &e, false).to_string();
        Some((s.line() as u32 + 1, e.line() as u32 + 1, text))
    }

    pub fn save(&self) -> Result<(), String> {
        let path = self.path.borrow().clone().ok_or("tiedostolla ei ole nimeä")?;
        if let Some(roots) = &*self.guard.borrow() {
            // Kontista avattu: varmista, ettei polkua ole sittemmin vaihdettu symlinkiksi.
            let now = canonicalize_lenient(&path).map_err(|e| e.to_string())?;
            if now != path || !roots.iter().any(|r| now.starts_with(r)) {
                return Err(format!(
                    "{}: polku on muuttunut avaamisen jälkeen, tallennus estetty",
                    path.display()
                ));
            }
        }
        let (s, e) = self.buffer.bounds();
        let text = self.buffer.text(&s, &e, true);
        std::fs::write(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
        self.buffer.set_modified(false);
        Ok(())
    }

    /// Tallenna-nimellä: uusi polku, kieli päätellään uudelleen.
    pub fn set_path(&self, path: PathBuf) {
        let (s, e) = self.buffer.bounds();
        let text = self.buffer.text(&s, &e, false);
        if let Some(lang) = guess_language(Some(&path), &text) {
            self.buffer.set_language(Some(&lang));
        }
        *self.path.borrow_mut() = Some(path);
        *self.guard.borrow_mut() = None;
        self.update_label();
    }

    fn language_id(&self) -> Option<String> {
        self.buffer.language().map(|l| l.id().to_string())
    }

    pub fn is_markdown(&self) -> bool {
        self.language_id().as_deref() == Some("markdown")
            || self.path.borrow().as_ref().is_some_and(|p| {
                matches!(p.extension().and_then(|e| e.to_str()), Some("md" | "markdown"))
            })
    }

    pub fn is_html(&self) -> bool {
        self.language_id().as_deref() == Some("html")
            || self.path.borrow().as_ref().is_some_and(|p| {
                matches!(p.extension().and_then(|e| e.to_str()), Some("html" | "htm"))
            })
    }

    pub fn search_context(&self, settings: &sourceview5::SearchSettings) -> sourceview5::SearchContext {
        self.search
            .borrow_mut()
            .get_or_insert_with(|| {
                let ctx = sourceview5::SearchContext::new(&self.buffer, Some(settings));
                ctx.set_highlight(true);
                ctx
            })
            .clone()
    }

    pub fn has_preview(&self) -> bool {
        self.preview.borrow().is_some()
    }

    pub fn toggle_markdown_preview(&self) {
        if let Some(p) = self.preview.borrow_mut().take() {
            self.buffer.disconnect(p.changed_handler);
            if let Some(id) = p.timer.borrow_mut().take() {
                id.remove();
            }
            self.paned.set_end_child(None::<&gtk::Widget>);
            drop(p.scroller);
            return;
        }
        let view = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(24)
            .right_margin(24)
            .top_margin(16)
            .bottom_margin(32)
            .pixels_below_lines(2)
            .build();
        view.add_css_class("liitu-preview");
        crate::markdown::setup_tags(&view.buffer());
        let (s, e) = self.buffer.bounds();
        crate::markdown::render(&self.buffer.text(&s, &e, false), &view.buffer());
        let scroller = gtk::ScrolledWindow::builder()
            .child(&view)
            .hexpand(true)
            .vexpand(true)
            .build();
        self.paned.set_end_child(Some(&scroller));
        let width = self.paned.width();
        self.paned.set_position(if width > 0 { width / 2 } else { 550 });

        let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let (t, pv, sc) = (timer.clone(), view.clone(), scroller.clone());
        let changed_handler = self.buffer.connect_changed(move |buf| {
            if let Some(id) = t.borrow_mut().take() {
                id.remove();
            }
            let (buf, pv, sc, t2) = (buf.clone(), pv.clone(), sc.clone(), t.clone());
            let id = glib::timeout_add_local_once(Duration::from_millis(150), move || {
                t2.borrow_mut().take();
                let pos = sc.vadjustment().value();
                let (s, e) = buf.bounds();
                crate::markdown::render(&buf.text(&s, &e, false), &pv.buffer());
                let sc2 = sc.clone();
                glib::idle_add_local_once(move || sc2.vadjustment().set_value(pos));
            });
            *t.borrow_mut() = Some(id);
        });
        *self.preview.borrow_mut() = Some(Preview { scroller, changed_handler, timer });
    }
}
