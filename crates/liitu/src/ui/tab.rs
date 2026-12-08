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
    scroll_handler: Option<(gtk::Adjustment, glib::SignalHandlerId)>,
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
    palette: Cell<&'static Palette>,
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
    /// Levyn tiedoston tila (muutosaika, koko) viimeksi luettaessa/tallennettaessa
    disk_stamp: Cell<Option<(std::time::SystemTime, u64)>>,
    monitor: RefCell<Option<gio::FileMonitor>>,
    disk_timer: RefCell<Option<glib::SourceId>>,
    disk_bar: gtk::Revealer,
    disk_label: gtk::Label,
    disk_reload: gtk::Button,
    /// Varmuuskopion tunniste (tallentamattomat muutokset talteen kaatumisen varalta)
    backup_id: RefCell<Option<String>>,
    backup_timer: RefCell<Option<glib::SourceId>>,
    /// Kuvanäkymä (kuvatiedosto): tekstieditorin tilalla
    image: RefCell<Option<gtk::Picture>>,
    /// Blame-tekstin klikkaus: (repo, commit, otsikko)
    pub on_blame_click: RefCell<Option<Box<dyn Fn(PathBuf, String, String)>>>,
}

/// Kuvatiedostot avataan kuvana eikä tekstinä.
pub fn is_image_path(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" | "tif" | "tiff"))
}

fn disk_stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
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
        // Proosa rivitetään oletuksena, koodi ei (Alt+Z vaihtaa)
        let prose = match buffer.language().map(|l| l.id().to_string()) {
            None => path.as_ref().is_some_and(|p| p.extension().is_none_or(|e| e == "txt")),
            Some(id) => matches!(id.as_str(), "markdown" | "rst" | "asciidoc" | "latex"),
        };
        if prose {
            view.set_wrap_mode(gtk::WrapMode::WordChar);
        }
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

        // Ilmoitus: tiedostoa muutettiin levyllä, kun siinä on omia tallentamattomia muutoksia
        let disk_label = gtk::Label::builder().xalign(0.0).hexpand(true).wrap(true).build();
        let disk_reload = gtk::Button::with_label(crate::trs!("Lataa levyltä", "Reload from disk"));
        let disk_keep = gtk::Button::with_label(crate::trs!("Pidä omat muutokset", "Keep my changes"));
        disk_keep.add_css_class("flat");
        let disk_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        disk_box.add_css_class("liitu-disk-bar");
        disk_box.append(&disk_label);
        disk_box.append(&disk_reload);
        disk_box.append(&disk_keep);
        let disk_bar = gtk::Revealer::builder()
            .child(&disk_box)
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(120)
            .build();

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&disk_bar);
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
            palette: Cell::new(opts.palette),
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
            disk_stamp: Cell::new(None),
            monitor: RefCell::new(None),
            disk_timer: RefCell::new(None),
            disk_bar,
            disk_label,
            disk_reload: disk_reload.clone(),
            backup_id: RefCell::new(None),
            backup_timer: RefCell::new(None),
            image: RefCell::new(None),
            on_blame_click: RefCell::new(None),
        });
        // Blame-teksti on linkki: klikkaus avaa commitin, osoitin vaihtuu sen päällä
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&tab);
        click.connect_pressed(move |g, n, x, y| {
            let Some(t) = weak.upgrade() else { return };
            if n != 1 {
                return;
            }
            let Some(c) = t.view.blame_hit(x, y) else { return };
            let Some(repo) = t.git.borrow().root.clone() else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            if let Some(f) = &*t.on_blame_click.borrow() {
                f(repo, c.hash.clone(), c.summary.clone());
            }
        });
        tab.view.add_controller(click);
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(&tab);
        motion.connect_motion(move |_, x, y| {
            let Some(t) = weak.upgrade() else { return };
            let name = if t.view.blame_hit(x, y).is_some() { "pointer" } else { "text" };
            if t.view.cursor().and_then(|c| c.name()).as_deref() != Some(name) {
                t.view.set_cursor_from_name(Some(name));
            }
        });
        tab.view.add_controller(motion);
        // Tallentamattomat muutokset varmuuskopioon pienellä viiveellä; tallennus poistaa kopion
        let weak = Rc::downgrade(&tab);
        tab.buffer.connect_changed(move |_| {
            if let Some(t) = weak.upgrade() {
                t.schedule_backup();
            }
        });
        let weak = Rc::downgrade(&tab);
        tab.buffer.connect_modified_changed(move |b| {
            if let Some(t) = weak.upgrade() {
                if !b.is_modified() {
                    t.drop_backup();
                }
            }
        });
        let weak = Rc::downgrade(&tab);
        disk_reload.connect_clicked(move |_| {
            if let Some(t) = weak.upgrade() {
                t.reload_from_disk();
            }
        });
        let weak = Rc::downgrade(&tab);
        disk_keep.connect_clicked(move |_| {
            if let Some(t) = weak.upgrade() {
                // Hyväksytään levyn nykytila: seuraava tallennus kirjoittaa omat muutokset
                let p = t.path.borrow().clone();
                t.disk_stamp.set(p.as_deref().and_then(disk_stamp));
                t.disk_bar.set_reveal_child(false);
            }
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
        tab.watch();
        tab
    }

    /// Teeman vaihto lennossa (työpöydän tumma/vaalea tila).
    pub fn set_palette(&self, p: &'static Palette, scheme: Option<&sourceview5::StyleScheme>) {
        self.palette.set(p);
        if let Some(s) = scheme {
            self.buffer.set_style_scheme(Some(s));
        }
        self.view.set_blame_color(rgba(p.faint));
        self.diff.set_colors([rgba(p.git_added), rgba(p.git_modified), rgba(p.git_deleted)]);
        let mut hl = rgba(p.accent);
        hl.set_alpha(if p.dark { 0.16 } else { 0.22 });
        let attrs = sourceview5::MarkAttributes::new();
        attrs.set_background(&hl);
        self.view.set_mark_attributes(HL_CATEGORY, &attrs, 10);
    }

    /// Rivitys päälle/pois (Alt+Z).
    pub fn toggle_wrap(&self) -> bool {
        let on = self.view.wrap_mode() == gtk::WrapMode::None;
        self.view.set_wrap_mode(if on { gtk::WrapMode::WordChar } else { gtk::WrapMode::None });
        on
    }

    /// Onko tämä tavallinen tiedosto- tai nimetön välilehti (ei diff-, commit- tai kuvanäkymä).
    pub fn is_document(&self) -> bool {
        self.diff_of.borrow().is_none() && self.fixed_title.borrow().is_none() && self.image.borrow().is_none()
    }

    pub fn is_image(&self) -> bool {
        self.image.borrow().is_some()
    }

    /// Näyttää kuvatiedoston editorin tilalla (sovitettuna, ei suurenneta yli luonnollisen koon).
    pub fn make_image_view(&self, path: &Path) {
        let picture = gtk::Picture::for_filename(path);
        picture.set_content_fit(gtk::ContentFit::ScaleDown);
        picture.set_can_shrink(true);
        picture.add_css_class("liitu-image");
        let sc = gtk::ScrolledWindow::builder().child(&picture).hexpand(true).vexpand(true).build();
        sc.add_css_class("liitu-image-box");
        self.paned.set_start_child(Some(&sc));
        self.view.set_editable(false);
        *self.image.borrow_mut() = Some(picture);
        self.update_label();
    }

    /// Kuvan koko tilariville.
    pub fn image_info(&self) -> Option<String> {
        let path = self.path.borrow().clone()?;
        self.image.borrow().as_ref()?;
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let kb = if size >= 1_048_576 { format!("{:.1} MB", size as f64 / 1_048_576.0) } else { format!("{} kB", size.div_ceil(1024)) };
        match gtk::gdk_pixbuf::Pixbuf::file_info(&path) {
            Some((_, w, h)) => Some(format!("{w} × {h} px · {kb}")),
            None => Some(kb),
        }
    }

    /// Varmuuskopion tunniste: tiedostolle polusta, nimettömälle uusi.
    pub fn backup_id(&self) -> String {
        if let Some(p) = &*self.path.borrow() {
            return super::session::backup_id_for_path(p);
        }
        self.backup_id
            .borrow_mut()
            .get_or_insert_with(|| super::session::backup_id_untitled(self.untitled_no.get()))
            .clone()
    }

    /// Palautettu nimetön välilehti jatkaa samalla varmuuskopiolla.
    pub fn set_backup_id(&self, id: String) {
        *self.backup_id.borrow_mut() = Some(id);
    }

    fn schedule_backup(self: &Rc<Self>) {
        if !super::session::enabled() || !self.is_document() {
            return;
        }
        if let Some(id) = self.backup_timer.borrow_mut().take() {
            id.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
            if let Some(t) = weak.upgrade() {
                *t.backup_timer.borrow_mut() = None;
                t.write_backup_now();
            }
        });
        *self.backup_timer.borrow_mut() = Some(id);
    }

    /// Kirjoittaa varmuuskopion heti, jos välilehdellä on tallentamattomia muutoksia.
    pub fn write_backup_now(&self) {
        if !super::session::enabled() || !self.is_document() {
            return;
        }
        if self.buffer.is_modified() {
            super::session::write_backup(&self.backup_id(), &self.text());
        } else {
            self.drop_backup();
        }
    }

    pub fn drop_backup(&self) {
        if let Some(id) = self.backup_timer.borrow_mut().take() {
            id.remove();
        }
        if super::session::enabled() && self.is_document() {
            super::session::remove_backup(&self.backup_id());
        }
    }

    /// Korvaa sisällön varmuuskopiolla (kaatumisen jälkeen); välilehti näkyy muokattuna.
    pub fn apply_backup(&self, text: &str) {
        if text == self.text() {
            return;
        }
        self.buffer.begin_irreversible_action();
        self.buffer.set_text(text);
        self.buffer.end_irreversible_action();
        self.buffer.set_modified(true);
        self.update_label();
    }

    /// Seuraa tiedostoa levyllä: ulkoinen muutos (AI-agentti, git checkout, toinen editori)
    /// ladataan automaattisesti, jos omia muutoksia ei ole; muuten kysytään.
    pub fn watch(self: &Rc<Self>) {
        *self.monitor.borrow_mut() = None;
        let Some(path) = self.path.borrow().clone() else { return };
        self.disk_stamp.set(disk_stamp(&path));
        let Ok(monitor) = gio::File::for_path(&path).monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) else {
            return;
        };
        let weak = Rc::downgrade(self);
        monitor.connect_changed(move |_, _, _, _| {
            let Some(t) = weak.upgrade() else { return };
            // Kirjoitus tulee usein useana tapahtumana: odotetaan hetki
            if let Some(id) = t.disk_timer.borrow_mut().take() {
                id.remove();
            }
            let weak = Rc::downgrade(&t);
            let id = glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
                if let Some(t) = weak.upgrade() {
                    *t.disk_timer.borrow_mut() = None;
                    t.check_disk();
                }
            });
            *t.disk_timer.borrow_mut() = Some(id);
        });
        *self.monitor.borrow_mut() = Some(monitor);
    }

    fn check_disk(self: &Rc<Self>) {
        let Some(path) = self.path.borrow().clone() else { return };
        if let Some(p) = &*self.image.borrow() {
            p.set_filename(Some(&path));
            self.disk_stamp.set(disk_stamp(&path));
            return;
        }
        let now = disk_stamp(&path);
        if now == self.disk_stamp.get() {
            return; // oma tallennus tai ei todellista muutosta
        }
        match now {
            None => {
                self.disk_label.set_text(&crate::tr!(
                    "Tiedosto poistettiin levyltä. Tallenna luodaksesi sen uudelleen.",
                    "The file was deleted on disk. Save to create it again."
                ));
                self.disk_reload.set_visible(false);
                self.disk_bar.set_reveal_child(true);
            }
            Some(_) if !self.buffer.is_modified() => self.reload_from_disk(),
            Some(_) => {
                self.disk_label.set_text(&crate::tr!(
                    "Tiedostoa muutettiin levyllä, ja sinulla on tallentamattomia muutoksia.",
                    "The file changed on disk and you have unsaved changes."
                ));
                self.disk_reload.set_visible(true);
                self.disk_bar.set_reveal_child(true);
            }
        }
    }

    /// Lataa tiedoston levyltä; kursori ja vieritys pysyvät paikallaan.
    pub fn reload_from_disk(self: &Rc<Self>) {
        let Some(path) = self.path.borrow().clone() else { return };
        let Ok(bytes) = std::fs::read(&path) else { return };
        let Ok(text) = String::from_utf8(bytes) else { return };
        let stamp = disk_stamp(&path);
        let cur = self.buffer.iter_at_mark(&self.buffer.get_insert());
        let (line, col) = (cur.line(), cur.line_offset());
        let vadj = self.view.vadjustment();
        let scroll = vadj.as_ref().map(|a| a.value());
        self.buffer.begin_irreversible_action();
        self.buffer.set_text(&text);
        self.buffer.end_irreversible_action();
        self.buffer.set_modified(false);
        if let Some(mut it) = self.buffer.iter_at_line(line.min(self.buffer.line_count() - 1)) {
            let max = it.chars_in_line().max(1) - 1;
            it.set_line_offset(col.min(max));
            self.buffer.place_cursor(&it);
        }
        if let (Some(a), Some(v)) = (vadj, scroll) {
            // Uusi sisältö mitoitetaan vasta piirrossa: palautetaan vieritys seuraavalla kierroksella
            glib::idle_add_local_once(move || a.set_value(v));
        }
        self.disk_stamp.set(stamp);
        self.disk_bar.set_reveal_child(false);
        self.git_refresh();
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
        if self.is_image() {
            return;
        }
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
        let p = self.palette.get();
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
        // Ei kirjoiteta toisen tekemän muutoksen päälle huomaamatta
        let now = disk_stamp(&path);
        if self.disk_stamp.get().is_some() && now.is_some() && now != self.disk_stamp.get() {
            self.disk_label.set_text(&crate::tr!(
                "Tiedostoa muutettiin levyllä tallennuksen jälkeen. Valitse, kumpi versio pidetään.",
                "The file changed on disk since it was opened. Choose which version to keep."
            ));
            self.disk_reload.set_visible(true);
            self.disk_bar.set_reveal_child(true);
            return Err(crate::tr!("Tiedostoa muutettiin levyllä – tallennusta ei tehty", "The file changed on disk – not saved"));
        }
        let (s, e) = self.buffer.bounds();
        let text = self.buffer.text(&s, &e, true);
        std::fs::write(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
        self.disk_stamp.set(disk_stamp(&path));
        self.disk_bar.set_reveal_child(false);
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
        // Uusi kohde: vanhan tiedoston levytila ei saa estää tallennusta
        self.disk_stamp.set(None);
        self.update_label();
    }

    /// Kun tiedosto tallennettiin uuteen paikkaan, git-tila haetaan uudelleen.
    pub fn after_path_change(self: &Rc<Self>) {
        self.git_refresh();
        self.watch();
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
            if let Some((adj, h)) = p.scroll_handler {
                adj.disconnect(h);
            }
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
        let base: Option<PathBuf> = self.path.borrow().as_ref().and_then(|p| p.parent().map(Path::to_path_buf));
        let line_map = Rc::new(RefCell::new(crate::markdown::render(&self.buffer.text(&s, &e, false), &view.buffer(), base.as_deref())));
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
        let (t, pv, sc, lm) = (timer.clone(), view.clone(), scroller.clone(), line_map.clone());
        let changed_handler = self.buffer.connect_changed(move |buf| {
            if let Some(id) = t.borrow_mut().take() {
                id.remove();
            }
            let (buf, pv, sc, t2, lm, base) = (buf.clone(), pv.clone(), sc.clone(), t.clone(), lm.clone(), base.clone());
            let id = glib::timeout_add_local_once(Duration::from_millis(150), move || {
                t2.borrow_mut().take();
                let pos = sc.vadjustment().value();
                let (s, e) = buf.bounds();
                *lm.borrow_mut() = crate::markdown::render(&buf.text(&s, &e, false), &pv.buffer(), base.as_deref());
                let sc2 = sc.clone();
                glib::idle_add_local_once(move || sc2.vadjustment().set_value(pos));
            });
            *t.borrow_mut() = Some(id);
        });
        // Esikatselu vierii editorin mukana: editorin ylin näkyvä rivi → vastaava kohta esikatselussa
        let scroll_handler = self.view.vadjustment().map(|adj| {
            let (ev, pv, sc, lm) = (self.view.downgrade(), view.clone(), scroller.clone(), line_map.clone());
            let h = adj.connect_value_changed(move |a| {
                let Some(ev) = ev.upgrade() else { return };
                let (it, top) = ev.line_at_y(a.value() as i32);
                let (_, h) = ev.line_yrange(&it);
                let frac = if h > 0 { (a.value() - top as f64) / h as f64 } else { 0.0 };
                let line = it.line() as f64 + 1.0 + frac.clamp(0.0, 1.0);
                let pa = sc.vadjustment();
                let target = if a.value() <= 0.0 {
                    0.0
                } else if a.value() + a.page_size() >= a.upper() - 1.0 {
                    pa.upper() - pa.page_size() // lopussa: esikatselukin loppuun
                } else {
                    let Some(off) = crate::markdown::offset_for_line(&lm.borrow(), line) else { return };
                    let b = pv.buffer();
                    let (y0, _) = pv.line_yrange(&b.iter_at_offset(off.floor() as i32));
                    let (y1, _) = pv.line_yrange(&b.iter_at_offset(off.ceil() as i32));
                    y0 as f64 + (y1 - y0) as f64 * off.fract()
                };
                pa.set_value(target);
            });
            (adj, h)
        });
        *self.preview.borrow_mut() = Some(Preview { scroller, changed_handler, timer, scroll_handler });
    }
}
