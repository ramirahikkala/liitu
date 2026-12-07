//! Yksi välilehti: GtkSourceView, korostukset ja markdown-esikatselu.

use gtk::prelude::*;
use gtk::{gio, glib};
use sourceview5::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use super::gitview::{BlameMode, DiffRenderer, LiituView};
use super::theme::{rgba, Palette};
use crate::git;
use crate::paths::canonicalize_lenient;

/// Asetukset, jotka ikkuna antaa uudelle välilehdelle.
pub struct TabOptions {
    pub scheme: Option<sourceview5::StyleScheme>,
    pub palette: &'static Palette,
    pub blame_mode: BlameMode,
    pub minimap: bool,
}

/// Git-tila välilehdelle: HEAD-versio välimuistissa, jotta muutosmerkit voidaan
/// laskea jokaisen näppäilyn jälkeen ilman git-prosessia.
#[derive(Default)]
struct GitState {
    root: Option<PathBuf>,
    head: Option<String>,
    head_loaded: bool,
    branch: Option<String>,
    generation: u64,
}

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
    pub view: LiituView,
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
    map_box: gtk::Box,
    diff: DiffRenderer,
    hunks: RefCell<Vec<git::Hunk>>,
    palette: &'static Palette,
    /// Diff-välilehti: näytettävä nimi ja tiedosto, jonka muutoksia se näyttää.
    pub diff_of: RefCell<Option<PathBuf>>,
    /// Kiinteä otsikko (esim. commit-näkymä)
    pub fixed_title: RefCell<Option<String>>,
    /// Esikatseluvälilehti: seuraava esikatseluavaus korvaa sen (kursiivi otsikko)
    pub transient: Cell<bool>,
    pub action_group: RefCell<Option<gio::SimpleActionGroup>>,
    pending_first_change: Cell<bool>,
    /// Avoin muutosikkuna: (popover, lohkon alkurivi, hover-tilassa avattu)
    popover: RefCell<Option<(gtk::Popover, usize, bool)>>,
    hover_timer: RefCell<Option<glib::SourceId>>,
    close_timer: RefCell<Option<glib::SourceId>>,
    git: RefCell<GitState>,
    diff_timer: RefCell<Option<glib::SourceId>>,
    blame_timer: RefCell<Option<glib::SourceId>>,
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
        opts: &TabOptions,
        untitled_no: u32,
    ) -> Rc<Tab> {
        let buffer = sourceview5::Buffer::new(None::<&gtk::TextTagTable>);
        buffer.set_highlight_matching_brackets(true);
        if let Some(s) = &opts.scheme {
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

        let view = LiituView::new(&buffer);
        view.set_blame_mode(opts.blame_mode);
        view.set_blame_color(rgba(opts.palette.faint));
        view.set_show_line_numbers(true);
        view.set_highlight_current_line(true);
        view.set_auto_indent(true);
        view.set_indent_on_tab(true);
        view.set_smart_backspace(true);
        view.set_tab_width(4);
        view.set_insert_spaces_instead_of_tabs(!uses_tabs(text));
        view.set_monospace(true);
        view.set_left_margin(8);
        view.set_bottom_margin(200);
        view.add_css_class("liitu-editor");

        // Muutospalkit rivinumeroiden ja tekstin väliin
        let p = opts.palette;
        let diff = DiffRenderer::new([rgba(p.git_added), rgba(p.git_modified), rgba(p.git_deleted)]);
        ViewExt::gutter(&view, gtk::TextWindowType::Left).insert(&diff, -10);

        // Minikartta korvaa pystyvierityspalkin (vieritys toimii edelleen)
        let scroller = gtk::ScrolledWindow::builder()
            .child(&view)
            .hexpand(true)
            .vexpand(true)
            .vscrollbar_policy(gtk::PolicyType::External)
            .build();
        let map = sourceview5::Map::new();
        map.set_view(&view);
        map.add_css_class("liitu-map");
        let map_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        map_box.add_css_class("liitu-map-box");
        map_box.append(&map);
        map_box.set_visible(opts.minimap);
        let editor_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        editor_box.append(&scroller);
        editor_box.append(&map_box);

        let paned = gtk::Paned::builder()
            .orientation(gtk::Orientation::Horizontal)
            .start_child(&editor_box)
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
        let note_clear = gtk::Button::with_label(crate::trs!("Tyhjennä (Esc)", "Clear (Esc)"));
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
        let mut hl = rgba(p.accent);
        hl.set_alpha(if p.dark { 0.16 } else { 0.22 });
        hl_attrs.set_background(&hl);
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
            map_box,
            diff,
            hunks: RefCell::new(Vec::new()),
            palette: opts.palette,
            diff_of: RefCell::new(None),
            fixed_title: RefCell::new(None),
            transient: Cell::new(false),
            action_group: RefCell::new(None),
            pending_first_change: Cell::new(false),
            popover: RefCell::new(None),
            hover_timer: RefCell::new(None),
            close_timer: RefCell::new(None),
            git: RefCell::new(GitState::default()),
            diff_timer: RefCell::new(None),
            blame_timer: RefCell::new(None),
        });

        // Klikkaus muutospalkkiin: näytä, mitä riveillä oli ennen
        let weak = Rc::downgrade(&tab);
        tab.diff.connect_activate_line(move |line, area| {
            if let Some(t) = weak.upgrade() {
                t.show_hunk_popover(line, area, false);
            }
        });

        // Hover muutospalkin päällä avaa muutosikkunan ilman klikkausta
        let gutter: gtk::Widget = ViewExt::gutter(&tab.view, gtk::TextWindowType::Left).upcast();
        let motion = gtk::EventControllerMotion::new();
        let (weak, g) = (Rc::downgrade(&tab), gutter.downgrade());
        motion.connect_motion(move |_, x, y| {
            if let (Some(t), Some(g)) = (weak.upgrade(), g.upgrade()) {
                t.on_gutter_motion(&g, x, y);
            }
        });
        let weak = Rc::downgrade(&tab);
        motion.connect_leave(move |_| {
            if let Some(t) = weak.upgrade() {
                if let Some(id) = t.hover_timer.borrow_mut().take() {
                    id.remove();
                }
                t.schedule_popover_close();
            }
        });
        gutter.add_controller(motion);

        // Git: muutosmerkit päivittyvät kirjoittaessa, blame hieman viiveellä
        let weak = Rc::downgrade(&tab);
        tab.buffer.connect_changed(move |_| {
            if let Some(t) = weak.upgrade() {
                t.schedule_git_update();
            }
        });
        // Kursorin rivin blame piirretään uudelleen, kun kursori liikkuu
        let weak = tab.view.downgrade();
        tab.buffer.connect_mark_set(move |buf, _, mark| {
            if mark == &buf.get_insert() {
                if let Some(v) = weak.upgrade() {
                    if v.blame_mode() == BlameMode::Line {
                        v.queue_draw();
                    }
                }
            }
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
        tab.git_refresh();
        tab
    }

    /// Muuttaa välilehden vain luku -tilaiseksi diff-näkymäksi.
    pub fn make_diff_view(&self, of: PathBuf, diff: &str) {
        *self.diff_of.borrow_mut() = Some(of);
        let lm = sourceview5::LanguageManager::default();
        self.buffer.set_language(lm.language("diff").as_ref());
        self.set_diff_text(diff);
        self.view.set_editable(false);
        self.view.set_blame_mode(BlameMode::Off);
        self.update_label();
    }

    /// Vain luku -näkymä commitin sisällöstä (`git show`).
    pub fn make_commit_view(&self, title: String, tooltip: &str, text: &str) {
        *self.fixed_title.borrow_mut() = Some(title);
        let lm = sourceview5::LanguageManager::default();
        self.buffer.set_language(lm.language("diff").as_ref());
        self.buffer.begin_irreversible_action();
        self.buffer.set_text(text);
        self.buffer.end_irreversible_action();
        self.buffer.set_modified(false);
        self.buffer.place_cursor(&self.buffer.start_iter());
        self.view.set_editable(false);
        self.view.set_blame_mode(BlameMode::Off);
        self.update_label();
        self.label.set_tooltip_text(Some(tooltip));
    }

    pub fn set_diff_text(&self, diff: &str) {
        let text = if diff.trim().is_empty() { crate::trs!("Ei commitoimattomia muutoksia.", "No uncommitted changes.") } else { diff };
        self.buffer.begin_irreversible_action();
        self.buffer.set_text(text);
        self.buffer.end_irreversible_action();
        self.buffer.set_modified(false);
        self.buffer.place_cursor(&self.buffer.start_iter());
    }

    pub fn set_minimap(&self, visible: bool) {
        self.map_box.set_visible(visible);
    }

    pub fn set_blame_mode(&self, mode: BlameMode) {
        self.view.set_blame_mode(mode);
    }

    pub fn branch(&self) -> Option<String> {
        self.git.borrow().branch.clone()
    }

    fn text(&self) -> String {
        let (s, e) = self.buffer.bounds();
        self.buffer.text(&s, &e, true).to_string()
    }

    /// Lukee HEAD-version ja blamen uudelleen (avattaessa, tallennettaessa,
    /// ikkunan saadessa fokuksen – käyttäjä on voinut commitoida terminaalissa).
    pub fn git_refresh(self: &Rc<Self>) {
        let Some(path) = self.path.borrow().clone() else { return };
        let Some(root) = git::repo_root(&path) else {
            *self.git.borrow_mut() = GitState::default();
            self.diff.set_status(Vec::new());
            self.view.set_blame(None);
            return;
        };
        let generation = {
            let mut g = self.git.borrow_mut();
            g.root = Some(root.clone());
            g.branch = git::branch(&root);
            g.generation += 1;
            g.generation
        };
        let text = self.text();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let job = gio::spawn_blocking(move || {
                let head = git::head_content(&root, &path).ok().flatten();
                let blame = git::blame(&root, &path, &text).ok();
                (head, blame)
            });
            let Ok((head, blame)) = job.await else { return };
            let Some(t) = weak.upgrade() else { return };
            if t.git.borrow().generation != generation {
                return; // uudempi päivitys on jo menossa
            }
            {
                let mut g = t.git.borrow_mut();
                g.head = head;
                g.head_loaded = true;
            }
            t.update_diff();
            t.view.set_blame(blame);
        });
    }

    fn update_diff(&self) {
        let g = self.git.borrow();
        if g.root.is_none() || !g.head_loaded {
            return;
        }
        let (status, hunks) = git::line_status(g.head.as_deref(), &self.text());
        drop(g);
        let changed = !hunks.is_empty();
        self.diff.set_status(status);
        *self.hunks.borrow_mut() = hunks;
        if self.pending_first_change.replace(false) {
            self.buffer.place_cursor(&self.buffer.start_iter());
            self.goto_change(true);
        }
        // Välilehden nimi värjätään, jos tiedostossa on commitoimattomia muutoksia
        if changed {
            self.label.add_css_class("liitu-tab-changed");
        } else {
            self.label.remove_css_class("liitu-tab-changed");
        }
    }

    fn hunk_index_at(&self, line: usize) -> Option<usize> {
        let n = self.line_count() as usize;
        self.hunks.borrow().iter().position(|h| h.contains(line, n))
    }

    /// Ponnahdusikkuna: muutoslohkon vanha sisältö (HEAD) klikatun rivin kohdalla
    /// ja napit lohkon palauttamiseen ja muutoksesta toiseen siirtymiseen.
    fn show_hunk_popover(self: &Rc<Self>, line: u32, area: gtk::gdk::Rectangle, hover: bool) {
        let Some(idx) = self.hunk_index_at(line as usize) else { return };
        // Rivi näkymän ulkopuolella: ikkuna menisi väärään paikkaan (esim. ruudun kulmaan)
        if area.y() + area.height() < 0 || area.y() > self.diff.height() {
            return;
        }
        let h = self.hunks.borrow()[idx].clone();
        // Vain yksi muutosikkuna kerrallaan
        // Lainaus vapautettava ennen popdownia: se laukaisee closed-käsittelijän,
        // joka lainaa samaa RefCelliä.
        let old = self.popover.borrow_mut().take();
        if let Some((old, _, _)) = old {
            old.popdown();
        }
        self.cancel_popover_close();
        let p = self.palette;
        let esc = |s: &str| glib::markup_escape_text(s).to_string();
        let mut markup = String::new();
        let range = match h.new_len {
            0 => String::new(),
            1 => crate::tr!(" (rivi {})", " (line {})", h.new_start + 1),
            n => crate::tr!(" (rivit {}–{})", " (lines {}–{})", h.new_start + 1, h.new_start + n),
        };
        if h.old.is_empty() {
            markup.push_str(&crate::tr!(
                "<span foreground=\"{}\">Uutta{range} – ei ollut HEADissa</span>", "<span foreground=\"{}\">New{range} – not in HEAD</span>",
                p.git_added
            ));
        } else {
            let what = if h.new_len == 0 { crate::tr!("Poistettu tästä kohdasta", "Removed here") } else { crate::tr!("Ennen muutosta", "Before the change") };
            markup.push_str(&format!("<span foreground=\"{}\">{what}{range}:</span>\n", p.dim));
            const MAX: usize = 40;
            for l in h.old.iter().take(MAX) {
                let l = l.trim_end_matches('\n');
                markup.push_str(&format!("<span foreground=\"{}\">- {}</span>\n", p.git_deleted, esc(l)));
            }
            if h.old.len() > MAX {
                markup.push_str(&crate::tr!(
                    "<span foreground=\"{}\">… {} riviä lisää</span>", "<span foreground=\"{}\">… {} more lines</span>",
                    p.dim,
                    h.old.len() - MAX
                ));
            }
        }
        let label = gtk::Label::builder()
            .use_markup(true)
            .label(markup.trim_end())
            .xalign(0.0)
            .selectable(true)
            .css_classes(["liitu-hunk"])
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .child(&label)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .max_content_height(500)
            .max_content_width(900)
            .build();
        let revert = gtk::Button::with_label(crate::trs!("Palauta tämä muutos", "Revert this change"));
        revert.set_tooltip_text(Some(crate::tr!("Palauttaa rivit HEADin mukaisiksi (Ctrl+Z kumoaa)", "Restores the lines from HEAD (Ctrl+Z undoes)").as_str()));
        let prev = gtk::Button::with_label(crate::trs!("↑ Edellinen", "↑ Previous"));
        prev.set_tooltip_text(Some(crate::tr!("Edellinen muutos (Shift+F8)", "Previous change (Shift+F8)").as_str()));
        let next = gtk::Button::with_label(crate::trs!("Seuraava ↓", "Next ↓"));
        next.set_tooltip_text(Some(crate::tr!("Seuraava muutos (F8)", "Next change (F8)").as_str()));
        for b in [&revert, &prev, &next] {
            b.add_css_class("flat");
        }
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        buttons.add_css_class("liitu-hunk-buttons");
        buttons.append(&revert);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        buttons.append(&spacer);
        buttons.append(&prev);
        buttons.append(&next);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.append(&scroller);
        content.append(&buttons);
        let popover = gtk::Popover::builder()
            .child(&content)
            .position(gtk::PositionType::Right)
            .has_arrow(true)
            // Hover-ikkuna ei kaappaa fokusta eikä klikkauksia: editori pysyy käytettävänä
            .autohide(!hover)
            .build();
        popover.set_parent(&self.diff);
        popover.set_pointing_to(Some(&area));
        let weak = Rc::downgrade(self);
        popover.connect_closed(move |p| {
            if let Some(t) = weak.upgrade() {
                let mut slot = t.popover.borrow_mut();
                if slot.as_ref().is_some_and(|(cur, _, _)| cur == p) {
                    slot.take();
                }
            }
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        if hover {
            // Pysyy auki, kun hiiri on ikkunan päällä (napit käytettävissä)
            let motion = gtk::EventControllerMotion::new();
            let weak = Rc::downgrade(self);
            motion.connect_enter(move |_, _, _| {
                if let Some(t) = weak.upgrade() {
                    t.cancel_popover_close();
                }
            });
            let weak = Rc::downgrade(self);
            motion.connect_leave(move |_| {
                if let Some(t) = weak.upgrade() {
                    t.schedule_popover_close();
                }
            });
            popover.add_controller(motion);
        }
        *self.popover.borrow_mut() = Some((popover.clone(), h.new_start, hover));

        // Ikkuna seuraa riviä vieritettäessä; rivin poistuessa näkyvistä ikkuna sulkeutuu
        let anchor_line = (line as i32).min(self.buffer.line_count() - 1);
        let mark = self.buffer.iter_at_line(anchor_line).map(|it| self.buffer.create_mark(None, &it, true));
        if let (Some(adj), Some(mark)) = (self.view.vadjustment(), mark) {
            let (weak, pop, m) = (Rc::downgrade(self), popover.downgrade(), mark.clone());
            let handler = adj.connect_value_changed(move |_| {
                let (Some(t), Some(p)) = (weak.upgrade(), pop.upgrade()) else { return };
                let area = t.marker_area(&t.buffer.iter_at_mark(&m));
                if area.y() + area.height() < 0 || area.y() > t.diff.height() {
                    p.popdown();
                } else {
                    p.set_pointing_to(Some(&area));
                }
            });
            let handler = RefCell::new(Some(handler));
            let buffer = self.buffer.clone();
            popover.connect_closed(move |_| {
                if let Some(h) = handler.borrow_mut().take() {
                    adj.disconnect(h);
                }
                if !mark.is_deleted() {
                    buffer.delete_mark(&mark);
                }
            });
        }
        let (weak, pop) = (Rc::downgrade(self), popover.downgrade());
        revert.connect_clicked(move |_| {
            if let Some(p) = pop.upgrade() {
                p.popdown();
            }
            if let Some(t) = weak.upgrade() {
                t.revert_hunk(&h);
            }
        });
        for (button, forward) in [(&prev, false), (&next, true)] {
            let (weak, pop) = (Rc::downgrade(self), popover.downgrade());
            button.connect_clicked(move |_| {
                if let Some(p) = pop.upgrade() {
                    p.popdown();
                }
                if let Some(t) = weak.upgrade() {
                    if t.goto_change(forward) {
                        t.peek_when_visible(hover);
                    }
                }
            });
        }
        popover.popup();
    }

    /// Avaa kursorin rivin muutosikkunan vasta, kun vieritys on vienyt rivin näkyviin.
    /// GtkTextView vierittää seuraavissa ruuduissa, joten sijainti lasketaan vasta silloin.
    fn peek_when_visible(self: &Rc<Self>, hover: bool) {
        let weak = Rc::downgrade(self);
        let frames = Cell::new(0u32);
        let stable = Cell::new(0u32);
        let last_y = Cell::new(i32::MIN);
        self.view.add_tick_callback(move |view, _| {
            let Some(t) = weak.upgrade() else { return glib::ControlFlow::Break };
            frames.set(frames.get() + 1);
            let iter = t.buffer.iter_at_mark(&t.buffer.get_insert());
            let (y, h) = view.line_yrange(&iter);
            let r = view.visible_rect();
            let visible = y >= r.y() && y + h <= r.y() + r.height();
            // Rivin paikka näkymässä: vieritys tapahtuu useassa vaiheessa (ensin arvio,
            // sitten tarkka asettelu), joten odotetaan, että paikka pysyy samana.
            let screen_y = y - r.y();
            if screen_y == last_y.get() {
                stable.set(stable.get() + 1);
            } else {
                stable.set(0);
                last_y.set(screen_y);
            }
            if visible && stable.get() >= 3 {
                t.peek_change_at_cursor(hover);
                return glib::ControlFlow::Break;
            }
            if frames.get() > 120 {
                return glib::ControlFlow::Break; // ~2 s: luovuta
            }
            glib::ControlFlow::Continue
        });
    }

    /// Muutospalkin alue (renderöijän koordinaateissa) rivin kohdalla.
    fn marker_area(&self, iter: &gtk::TextIter) -> gtk::gdk::Rectangle {
        let (y, h) = self.view.line_yrange(iter);
        let (_, wy) = self.view.buffer_to_window_coords(gtk::TextWindowType::Widget, 0, y);
        let point = self
            .view
            .compute_point(&self.diff, &gtk::graphene::Point::new(0.0, wy as f32))
            .map(|p| p.y() as i32)
            .unwrap_or(wy);
        gtk::gdk::Rectangle::new(0, point, self.diff.width().max(1), h.max(1))
    }

    /// Hiiren liike gutterissa: muutospalkin päällä viipyminen avaa muutosikkunan.
    fn on_gutter_motion(self: &Rc<Self>, gutter: &gtk::Widget, x: f64, y: f64) {
        let pt = gtk::graphene::Point::new(x as f32, y as f32);
        let over_marker = gutter
            .compute_point(&self.diff, &pt)
            .is_some_and(|p| p.x() >= -2.0 && p.x() <= self.diff.width() as f32 + 2.0);
        let line = gutter.compute_point(&self.view, &pt).map(|p| {
            let (_, by) = self.view.window_to_buffer_coords(gtk::TextWindowType::Widget, 0, p.y() as i32);
            self.view.line_at_y(by).0
        });
        let hunk = match (over_marker, &line) {
            (true, Some(iter)) => self.hunk_index_at(iter.line() as usize).map(|i| self.hunks.borrow()[i].new_start),
            _ => None,
        };
        let Some(start) = hunk else {
            if let Some(id) = self.hover_timer.borrow_mut().take() {
                id.remove();
            }
            self.schedule_popover_close();
            return;
        };
        if self.popover.borrow().as_ref().is_some_and(|(_, s, _)| *s == start) {
            self.cancel_popover_close();
            return;
        }
        if let Some(id) = self.hover_timer.borrow_mut().take() {
            id.remove();
        }
        let iter = line.expect("hunk vaatii rivin");
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(350), move || {
            if let Some(t) = weak.upgrade() {
                t.hover_timer.borrow_mut().take();
                let area = t.marker_area(&iter);
                t.show_hunk_popover(iter.line() as u32, area, true);
            }
        });
        *self.hover_timer.borrow_mut() = Some(id);
    }

    fn cancel_popover_close(&self) {
        if let Some(id) = self.close_timer.borrow_mut().take() {
            id.remove();
        }
    }

    /// Sulkee hover-ikkunan pienen viiveen jälkeen (ehtii siirtää hiiren ikkunaan).
    fn schedule_popover_close(self: &Rc<Self>) {
        let is_hover = self.popover.borrow().as_ref().is_some_and(|(_, _, hover)| *hover);
        if !is_hover || self.close_timer.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(300), move || {
            if let Some(t) = weak.upgrade() {
                t.close_timer.borrow_mut().take();
                let current = t.popover.borrow_mut().take();
                match current {
                    Some((p, _, true)) => p.popdown(),
                    // Klikkauksella avattu ikkuna jää auki
                    other => *t.popover.borrow_mut() = other,
                }
            }
        });
        *self.close_timer.borrow_mut() = Some(id);
    }

    /// Korvaa lohkon nykyiset rivit HEADin riveillä (yksi kumottava toiminto).
    fn revert_hunk(&self, h: &git::Hunk) {
        let lines = self.buffer.line_count() as usize;
        let at = |line: usize| {
            if line >= lines {
                self.buffer.end_iter()
            } else {
                self.buffer.iter_at_line(line as i32).unwrap_or_else(|| self.buffer.end_iter())
            }
        };
        let mut start = at(h.new_start);
        let mut end = at(h.new_start + h.new_len);
        self.buffer.begin_user_action();
        self.buffer.delete(&mut start, &mut end);
        self.buffer.insert(&mut start, &h.old_text());
        self.buffer.end_user_action();
        let line = h.new_start.min(self.buffer.line_count().max(1) as usize - 1) as i32;
        if let Some(it) = self.buffer.iter_at_line(line) {
            self.buffer.place_cursor(&it);
        }
        self.view.grab_focus();
    }

    /// Siirtää kursorin seuraavaan/edelliseen muutokseen (kiertää ympäri). false = ei muutoksia.
    pub fn goto_change(&self, forward: bool) -> bool {
        let n = self.line_count() as usize;
        let cursor = self.cursor_line() as usize - 1;
        let anchors: Vec<usize> = self.hunks.borrow().iter().map(|h| h.anchor(n)).collect();
        let (Some(&first), Some(&last)) = (anchors.first(), anchors.last()) else {
            return false;
        };
        let target = if forward {
            anchors.iter().copied().find(|&a| a > cursor).unwrap_or(first)
        } else {
            anchors.iter().rev().copied().find(|&a| a < cursor).unwrap_or(last)
        };
        self.goto(target as u32 + 1, None);
        true
    }

    /// Hyppää ensimmäiseen muutokseen heti, kun muutokset on laskettu.
    pub fn jump_to_first_change(&self) {
        if self.git.borrow().head_loaded {
            self.buffer.place_cursor(&self.buffer.start_iter());
            self.goto_change(true);
        } else {
            self.pending_first_change.set(true);
        }
    }

    /// Sama ponnahdusikkuna näppäimistöltä: kursorin rivin muutos. false = rivillä ei muutosta.
    pub fn peek_change_at_cursor(self: &Rc<Self>, hover: bool) -> bool {
        let iter = self.buffer.iter_at_mark(&self.buffer.get_insert());
        if self.hunk_index_at(iter.line() as usize).is_none() {
            return false;
        }
        let area = self.marker_area(&iter);
        self.show_hunk_popover(iter.line() as u32, area, hover);
        true
    }

    fn schedule_git_update(self: &Rc<Self>) {
        if self.git.borrow().root.is_none() {
            return;
        }
        if let Some(id) = self.diff_timer.borrow_mut().take() {
            id.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(150), move || {
            if let Some(t) = weak.upgrade() {
                t.diff_timer.borrow_mut().take();
                t.update_diff();
            }
        });
        *self.diff_timer.borrow_mut() = Some(id);

        if let Some(id) = self.blame_timer.borrow_mut().take() {
            id.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(900), move || {
            if let Some(t) = weak.upgrade() {
                t.blame_timer.borrow_mut().take();
                t.refresh_blame();
            }
        });
        *self.blame_timer.borrow_mut() = Some(id);
    }

    fn refresh_blame(self: &Rc<Self>) {
        let (Some(path), Some(root)) = (self.path.borrow().clone(), self.git.borrow().root.clone()) else {
            return;
        };
        let generation = self.git.borrow().generation;
        let text = self.text();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let job = gio::spawn_blocking(move || git::blame(&root, &path, &text).ok());
            let Ok(blame) = job.await else { return };
            let Some(t) = weak.upgrade() else { return };
            if t.git.borrow().generation == generation {
                t.view.set_blame(blame);
            }
        });
    }

    pub fn display_name(&self) -> String {
        if let Some(t) = &*self.fixed_title.borrow() {
            return t.clone();
        }
        if let Some(p) = &*self.diff_of.borrow() {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            return crate::tr!("{name} (muutokset)", "{name} (changes)");
        }
        match &*self.path.borrow() {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string()),
            None => match self.untitled_no.get() {
                0 | 1 => crate::tr!("Nimetön", "Untitled"),
                n => crate::tr!("Nimetön {n}", "Untitled {n}"),
            },
        }
    }

    pub fn close_popover(&self) {
        let p = self.popover.borrow_mut().take();
        if let Some((p, _, _)) = p {
            p.popdown();
        }
    }

    pub fn set_preview(&self, preview: bool) {
        self.transient.set(preview);
        if preview {
            self.label.add_css_class("liitu-tab-preview");
        } else {
            self.label.remove_css_class("liitu-tab-preview");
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
            return Err(crate::tr!("tiedostossa on vain {lines} riviä", "the file has only {lines} lines"));
        }
        let end = end.min(lines).min(start + MAX_HL_LINES - 1);
        for l in start..=end {
            self.buffer.create_source_mark(None, HL_CATEGORY, &self.line_iter(l));
        }
        let s = self.line_iter(start);
        self.highlights.borrow_mut().push((start, end));

        let range = if start == end { crate::tr!("Rivi {start}", "Line {start}") } else { crate::tr!("Rivit {start}–{end}", "Lines {start}–{end}") };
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
        let path = self.path.borrow().clone().ok_or(crate::tr!("tiedostolla ei ole nimeä", "the file has no name"))?;
        if let Some(roots) = &*self.guard.borrow() {
            // Kontista avattu: varmista, ettei polkua ole sittemmin vaihdettu symlinkiksi.
            let now = canonicalize_lenient(&path).map_err(|e| e.to_string())?;
            if now != path || !roots.iter().any(|r| now.starts_with(r)) {
                return Err(crate::tr!(
                    "{}: polku on muuttunut avaamisen jälkeen, tallennus estetty", "{}: the path changed after opening, save blocked",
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

    /// Kun tiedosto tallennettiin uuteen paikkaan, git-tila haetaan uudelleen.
    pub fn after_path_change(self: &Rc<Self>) {
        self.git_refresh();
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
        scroller.add_css_class("liitu-preview-box");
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
