//! Editori-ikkuna: (valinnainen) tiedostopuu, välilehdet, haku ja tilarivi.

use gtk::prelude::*;
use gtk::{gio, glib};
use sourceview5::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

use super::tab::Tab;
use super::App;

const MAX_FILE_SIZE: u64 = 64 * 1024 * 1024;

pub struct Win {
    pub app: Weak<App>,
    pub window: gtk::ApplicationWindow,
    pub root: Option<PathBuf>,
    notebook: gtk::Notebook,
    stack: gtk::Stack,
    tabs: RefCell<Vec<Rc<Tab>>>,
    sidebar: Option<gtk::Widget>,
    search_bar: gtk::SearchBar,
    search_entry: gtk::SearchEntry,
    search_settings: sourceview5::SearchSettings,
    status: gtk::Label,
    status_revealer: gtk::Revealer,
    status_gen: Rc<Cell<u64>>,
    force_close: Cell<bool>,
    untitled_counter: Cell<u32>,
}

impl Win {
    pub fn new(app: &Rc<App>, root: Option<PathBuf>) -> Rc<Win> {
        let window = gtk::ApplicationWindow::builder()
            .application(&app.gtk_app)
            .default_width(1150)
            .default_height(780)
            .build();

        let menu = gio::Menu::new();
        let file_section = gio::Menu::new();
        file_section.append(Some("Uusi välilehti"), Some("win.new-tab"));
        file_section.append(Some("Avaa tiedosto…"), Some("win.open"));
        file_section.append(Some("Avaa kansio…"), Some("win.open-folder"));
        file_section.append(Some("Tallenna"), Some("win.save"));
        file_section.append(Some("Tallenna nimellä…"), Some("win.save-as"));
        menu.append_section(None, &file_section);
        let view_section = gio::Menu::new();
        view_section.append(Some("Etsi"), Some("win.find"));
        view_section.append(Some("Esikatselu (md/html)"), Some("win.preview"));
        view_section.append(Some("Näytä/piilota tiedostopuu"), Some("win.toggle-sidebar"));
        view_section.append(Some("Tyhjennä korostukset"), Some("win.clear-highlights"));
        menu.append_section(None, &view_section);
        let app_section = gio::Menu::new();
        app_section.append(Some("Sulje välilehti"), Some("win.close-tab"));
        app_section.append(Some("Lopeta"), Some("app.quit"));
        menu.append_section(None, &app_section);

        let menu_button = gtk::MenuButton::builder().label("☰").menu_model(&menu).build();
        let header = gtk::HeaderBar::new();
        header.pack_end(&menu_button);
        window.set_titlebar(Some(&header));

        let search_entry = gtk::SearchEntry::builder()
            .placeholder_text("Etsi (Enter = seuraava, Shift+Enter = edellinen)")
            .width_chars(40)
            .build();
        let search_bar = gtk::SearchBar::builder().child(&search_entry).show_close_button(true).build();
        search_bar.connect_entry(&search_entry);
        let search_settings = sourceview5::SearchSettings::new();
        search_settings.set_wrap_around(true);

        let notebook = gtk::Notebook::builder()
            .scrollable(true)
            .show_border(false)
            .hexpand(true)
            .vexpand(true)
            .build();
        let empty = gtk::Label::builder()
            .label("Avaa tiedosto puusta tai Ctrl+O · Uusi välilehti Ctrl+N")
            .css_classes(["dim-label"])
            .build();
        let stack = gtk::Stack::new();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&notebook, Some("tabs"));

        let status = gtk::Label::builder().xalign(0.0).wrap(true).build();
        status.add_css_class("liitu-status");
        let status_revealer = gtk::Revealer::builder()
            .child(&status)
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .build();

        let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
        vbox.append(&search_bar);

        let win_cell: Rc<RefCell<Weak<Win>>> = Rc::new(RefCell::new(Weak::new()));
        let sidebar = root.as_ref().map(|r| {
            let wc = win_cell.clone();
            super::tree::build(
                r,
                Rc::new(move |p: PathBuf| {
                    if let Some(w) = wc.borrow().upgrade() {
                        w.open_from_tree(p);
                    }
                }),
            )
        });
        match &sidebar {
            Some(sb) => {
                let paned = gtk::Paned::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .start_child(sb)
                    .end_child(&stack)
                    .position(250)
                    .resize_start_child(false)
                    .shrink_start_child(false)
                    .vexpand(true)
                    .build();
                vbox.append(&paned);
            }
            None => {
                stack.set_vexpand(true);
                vbox.append(&stack);
            }
        }
        vbox.append(&status_revealer);
        window.set_child(Some(&vbox));

        let win = Rc::new(Win {
            app: Rc::downgrade(app),
            window,
            root,
            notebook,
            stack,
            tabs: RefCell::new(Vec::new()),
            sidebar,
            search_bar,
            search_entry,
            search_settings,
            status,
            status_revealer,
            status_gen: Rc::new(Cell::new(0)),
            force_close: Cell::new(false),
            untitled_counter: Cell::new(0),
        });
        *win_cell.borrow_mut() = Rc::downgrade(&win);
        win.connect_signals();
        win.add_actions();
        win.update_title();
        win
    }

    fn connect_signals(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.notebook.connect_switch_page(move |_, page, _| {
            if let Some(w) = w.upgrade() {
                let tab = w.tabs.borrow().iter().find(|t| t.root.upcast_ref::<gtk::Widget>() == page).cloned();
                w.update_title_for(tab.as_deref());
                if let Some(t) = tab {
                    if w.search_bar.is_search_mode() {
                        t.search_context(&w.search_settings);
                    }
                }
            }
        });
        let w = Rc::downgrade(self);
        let on_pages_changed = move |nb: &gtk::Notebook| {
            if let Some(w) = w.upgrade() {
                w.stack.set_visible_child_name(if nb.n_pages() == 0 { "empty" } else { "tabs" });
                if nb.n_pages() == 0 {
                    w.update_title_for(None);
                }
            }
        };
        let f = on_pages_changed.clone();
        self.notebook.connect_page_added(move |nb, _, _| f(nb));
        self.notebook.connect_page_removed(move |nb, _, _| on_pages_changed(nb));

        // Haku
        let w = Rc::downgrade(self);
        self.search_entry.connect_search_changed(move |e| {
            if let Some(w) = w.upgrade() {
                let text = e.text();
                w.search_settings.set_search_text(if text.is_empty() { None } else { Some(&text) });
                w.find(true, true);
            }
        });
        let w = Rc::downgrade(self);
        self.search_entry.connect_activate(move |_| {
            if let Some(w) = w.upgrade() {
                w.find(true, false);
            }
        });
        let w = Rc::downgrade(self);
        self.search_entry.connect_next_match(move |_| {
            if let Some(w) = w.upgrade() {
                w.find(true, false);
            }
        });
        let w = Rc::downgrade(self);
        self.search_entry.connect_previous_match(move |_| {
            if let Some(w) = w.upgrade() {
                w.find(false, false);
            }
        });
        let keys = gtk::EventControllerKey::new();
        let w = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            if key == gtk::gdk::Key::Return && state.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
                if let Some(w) = w.upgrade() {
                    w.find(false, false);
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.search_entry.add_controller(keys);
        let w = Rc::downgrade(self);
        self.search_bar.connect_search_mode_enabled_notify(move |bar| {
            if let Some(w) = w.upgrade() {
                if !bar.is_search_mode() {
                    w.search_settings.set_search_text(None);
                    if let Some(t) = w.current_tab() {
                        t.view.grab_focus();
                    }
                }
            }
        });

        // Tallentamattomat muutokset suljettaessa
        let w = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            let Some(w) = w.upgrade() else { return glib::Propagation::Proceed };
            if w.force_close.get() {
                return glib::Propagation::Proceed;
            }
            let dirty: Vec<String> = w
                .tabs
                .borrow()
                .iter()
                .filter(|t| t.buffer.is_modified())
                .map(|t| t.display_name())
                .collect();
            if dirty.is_empty() {
                return glib::Propagation::Proceed;
            }
            let dialog = gtk::AlertDialog::builder()
                .message("Tallentamattomia muutoksia")
                .detail(dirty.join(", "))
                .buttons(["Peruuta", "Sulje tallentamatta"])
                .cancel_button(0)
                .default_button(0)
                .modal(true)
                .build();
            let w2 = Rc::downgrade(&w);
            dialog.choose(Some(&w.window), gio::Cancellable::NONE, move |res| {
                if res == Ok(1) {
                    if let Some(w) = w2.upgrade() {
                        w.force_close.set(true);
                        w.window.close();
                    }
                }
            });
            glib::Propagation::Stop
        });
        let w = Rc::downgrade(self);
        self.window.connect_destroy(move |_| {
            if let Some(w) = w.upgrade() {
                if let Some(app) = w.app.upgrade() {
                    app.remove_window(&w);
                }
            }
        });
    }

    fn add_action(self: &Rc<Self>, name: &str, f: impl Fn(&Rc<Win>) + 'static) {
        let action = gio::SimpleAction::new(name, None);
        let w = Rc::downgrade(self);
        action.connect_activate(move |_, _| {
            if let Some(w) = w.upgrade() {
                f(&w);
            }
        });
        self.window.add_action(&action);
    }

    fn add_actions(self: &Rc<Self>) {
        self.add_action("new-tab", |w| {
            let n = w.untitled_counter.get() + 1;
            w.untitled_counter.set(n);
            let tab = Tab::new(None, "", w.scheme().as_ref(), n);
            w.add_tab(tab);
        });
        self.add_action("open", |w| {
            let dialog = gtk::FileDialog::builder().title("Avaa tiedosto").modal(true).build();
            if let Some(dir) = w.dialog_dir() {
                dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
            }
            let w2 = Rc::downgrade(w);
            dialog.open(Some(&w.window), gio::Cancellable::NONE, move |res| {
                if let (Some(w), Ok(Some(path))) = (w2.upgrade(), res.map(|f| f.path())) {
                    if let Some(app) = w.app.upgrade() {
                        if let Err(e) = app.open_path(path, None, None, None) {
                            w.show_status(&e);
                        }
                    }
                }
            });
        });
        self.add_action("open-folder", |w| {
            let dialog = gtk::FileDialog::builder().title("Avaa kansio").modal(true).build();
            let w2 = Rc::downgrade(w);
            dialog.select_folder(Some(&w.window), gio::Cancellable::NONE, move |res| {
                if let (Some(w), Ok(Some(path))) = (w2.upgrade(), res.map(|f| f.path())) {
                    if let Some(app) = w.app.upgrade() {
                        if let Err(e) = app.open_path(path, None, None, None) {
                            w.show_status(&e);
                        }
                    }
                }
            });
        });
        self.add_action("save", |w| w.save_current(false));
        self.add_action("save-as", |w| w.save_current(true));
        self.add_action("close-tab", |w| {
            if let Some(t) = w.current_tab() {
                w.close_tab(&t);
            }
        });
        self.add_action("find", |w| {
            if let Some(t) = w.current_tab() {
                if let Some((s, e)) = t.buffer.selection_bounds() {
                    let sel = t.buffer.text(&s, &e, false);
                    if !sel.contains('\n') {
                        w.search_entry.set_text(&sel);
                    }
                }
                t.search_context(&w.search_settings);
            }
            w.search_bar.set_search_mode(true);
            w.search_entry.grab_focus();
        });
        self.add_action("preview", |w| {
            let Some(t) = w.current_tab() else { return };
            if t.is_markdown() || t.has_preview() {
                t.toggle_markdown_preview();
            } else if t.is_html() {
                w.open_html_preview(&t);
            } else {
                w.show_status("Esikatselu toimii markdown- ja HTML-tiedostoille");
            }
        });
        self.add_action("toggle-sidebar", |w| {
            if let Some(sb) = &w.sidebar {
                sb.set_visible(!sb.is_visible());
            }
        });
        self.add_action("clear-highlights", |w| {
            for t in w.tabs.borrow().iter() {
                t.clear_highlights();
            }
        });
    }

    pub fn scheme(&self) -> Option<sourceview5::StyleScheme> {
        self.app.upgrade().and_then(|a| a.scheme.borrow().clone())
    }

    fn dialog_dir(&self) -> Option<PathBuf> {
        self.current_tab()
            .and_then(|t| t.path.borrow().as_ref().and_then(|p| p.parent().map(Path::to_path_buf)))
            .or_else(|| self.root.clone())
    }

    pub fn tabs(&self) -> Vec<Rc<Tab>> {
        self.tabs.borrow().clone()
    }

    pub fn current_tab(&self) -> Option<Rc<Tab>> {
        let page = self.notebook.nth_page(self.notebook.current_page())?;
        self.tabs.borrow().iter().find(|t| t.root.upcast_ref::<gtk::Widget>() == &page).cloned()
    }

    pub fn find_tab(&self, path: &Path) -> Option<Rc<Tab>> {
        self.tabs.borrow().iter().find(|t| t.path.borrow().as_deref() == Some(path)).cloned()
    }

    pub fn focus_tab(&self, tab: &Tab) {
        if let Some(n) = self.notebook.page_num(&tab.root) {
            self.notebook.set_current_page(Some(n));
        }
        tab.view.grab_focus();
    }

    fn open_from_tree(self: &Rc<Self>, path: PathBuf) {
        let result = match self.find_tab(&path) {
            Some(t) => {
                self.focus_tab(&t);
                Ok(())
            }
            None => self.open_file(path, None).map(|_| ()),
        };
        if let Err(e) = result {
            self.show_status(&e);
        }
    }

    pub fn open_file(self: &Rc<Self>, path: PathBuf, guard: Option<Vec<PathBuf>>) -> Result<Rc<Tab>, String> {
        let text = match std::fs::metadata(&path) {
            Ok(m) if m.len() > MAX_FILE_SIZE => {
                return Err(format!("{}: liian suuri ({} Mt)", path.display(), m.len() / 1_048_576));
            }
            Ok(_) => {
                let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                String::from_utf8(bytes)
                    .map_err(|_| format!("{}: ei UTF-8-tekstiä (binääritiedosto?)", path.display()))?
            }
            // Uusi tiedosto: avataan tyhjänä, luodaan tallennettaessa.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let tab = Tab::new(Some(path), &text, self.scheme().as_ref(), 0);
        *tab.guard.borrow_mut() = guard;
        self.add_tab(tab.clone());
        Ok(tab)
    }

    pub fn add_tab(self: &Rc<Self>, tab: Rc<Tab>) {
        let tab_label = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        tab_label.append(&tab.label);
        tab_label.append(&tab.close_button);
        // Lisätään listaan ennen notebookia, jotta switch-page löytää välilehden.
        self.tabs.borrow_mut().push(tab.clone());
        let n = self.notebook.append_page(&tab.root, Some(&tab_label));
        self.notebook.set_tab_reorderable(&tab.root, true);

        let (w, t) = (Rc::downgrade(self), Rc::downgrade(&tab));
        tab.close_button.connect_clicked(move |_| {
            if let (Some(w), Some(t)) = (w.upgrade(), t.upgrade()) {
                w.close_tab(&t);
            }
        });
        let (w, t) = (Rc::downgrade(self), Rc::downgrade(&tab));
        tab.buffer.connect_modified_changed(move |_| {
            if let (Some(w), Some(t)) = (w.upgrade(), t.upgrade()) {
                t.update_label();
                w.update_title();
            }
        });
        self.notebook.set_current_page(Some(n));
        tab.view.grab_focus();
    }

    pub fn close_tab(self: &Rc<Self>, tab: &Rc<Tab>) {
        if !tab.buffer.is_modified() {
            self.remove_tab(tab);
            return;
        }
        let dialog = gtk::AlertDialog::builder()
            .message(format!("Tallennetaanko muutokset tiedostoon {}?", tab.display_name()))
            .buttons(["Peruuta", "Hylkää", "Tallenna"])
            .cancel_button(0)
            .default_button(2)
            .modal(true)
            .build();
        let (w, t) = (Rc::downgrade(self), Rc::downgrade(tab));
        dialog.choose(Some(&self.window), gio::Cancellable::NONE, move |res| {
            let (Some(w), Some(t)) = (w.upgrade(), t.upgrade()) else { return };
            match res {
                Ok(1) => w.remove_tab(&t),
                Ok(2) => {
                    if t.path.borrow().is_none() {
                        w.focus_tab(&t);
                        w.save_current(true);
                    } else {
                        match t.save() {
                            Ok(()) => w.remove_tab(&t),
                            Err(e) => w.show_status(&e),
                        }
                    }
                }
                _ => {}
            }
        });
    }

    fn remove_tab(&self, tab: &Rc<Tab>) {
        self.tabs.borrow_mut().retain(|t| !Rc::ptr_eq(t, tab));
        if let Some(n) = self.notebook.page_num(&tab.root) {
            self.notebook.remove_page(Some(n));
        }
        if let Some(t) = self.current_tab() {
            t.view.grab_focus();
        }
    }

    fn save_current(self: &Rc<Self>, save_as: bool) {
        let Some(tab) = self.current_tab() else { return };
        if !save_as && tab.path.borrow().is_some() {
            match tab.save() {
                Ok(()) => self.show_status(&format!("Tallennettu {}", tab.display_name())),
                Err(e) => self.show_status(&e),
            }
            return;
        }
        let dialog = gtk::FileDialog::builder().title("Tallenna nimellä").modal(true).build();
        if let Some(dir) = self.dialog_dir() {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }
        let (w, t) = (Rc::downgrade(self), Rc::downgrade(&tab));
        dialog.save(Some(&self.window), gio::Cancellable::NONE, move |res| {
            let (Some(w), Some(t), Ok(Some(path))) = (w.upgrade(), t.upgrade(), res.map(|f| f.path())) else {
                return;
            };
            t.set_path(path);
            match t.save() {
                Ok(()) => {
                    w.update_title();
                    w.show_status(&format!("Tallennettu {}", t.display_name()));
                }
                Err(e) => w.show_status(&e),
            }
        });
    }

    fn find(&self, forward: bool, from_selection_start: bool) {
        let Some(tab) = self.current_tab() else { return };
        let ctx = tab.search_context(&self.search_settings);
        let buf = &tab.buffer;
        let (sel_start, sel_end) = buf
            .selection_bounds()
            .unwrap_or_else(|| {
                let i = buf.iter_at_mark(&buf.get_insert());
                (i, i)
            });
        let found = if forward {
            ctx.forward(if from_selection_start { &sel_start } else { &sel_end })
        } else {
            ctx.backward(&sel_start)
        };
        if let Some((s, e, _wrapped)) = found {
            buf.select_range(&s, &e);
            tab.view.scroll_to_mark(&buf.get_insert(), 0.1, false, 0.0, 0.0);
        }
    }

    fn open_html_preview(&self, tab: &Tab) {
        let Some(path) = tab.path.borrow().clone() else {
            self.show_status("Tallenna tiedosto ensin");
            return;
        };
        if tab.buffer.is_modified() {
            if let Err(e) = tab.save() {
                self.show_status(&e);
                return;
            }
        }
        let sibling = std::env::current_exe().ok().map(|e| e.with_file_name("liitu-html"));
        let exe = sibling.filter(|p| p.exists()).unwrap_or_else(|| PathBuf::from("liitu-html"));
        match std::process::Command::new(&exe).arg(&path).spawn() {
            Ok(_) => self.show_status("HTML-esikatselu avautuu omaan ikkunaan (päivittyy tallennettaessa)"),
            Err(e) => self.show_status(&format!("liitu-html ei käynnistynyt: {e}")),
        }
    }

    pub fn show_status(&self, msg: &str) {
        self.status.set_text(msg);
        self.status_revealer.set_reveal_child(true);
        let generation = self.status_gen.get() + 1;
        self.status_gen.set(generation);
        let (rev, current) = (self.status_revealer.clone(), self.status_gen.clone());
        glib::timeout_add_local_once(Duration::from_secs(5), move || {
            if current.get() == generation {
                rev.set_reveal_child(false);
            }
        });
    }

    pub fn update_title(&self) {
        let tab = self.current_tab();
        self.update_title_for(tab.as_deref());
    }

    fn update_title_for(&self, tab: Option<&Tab>) {
        let mut parts = Vec::new();
        if let Some(t) = tab {
            let mut name = t.display_name();
            if t.buffer.is_modified() {
                name.push_str(" •");
            }
            parts.push(name);
        }
        if let Some(r) = &self.root {
            parts.push(r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into()));
        }
        parts.push("liitu".into());
        self.window.set_title(Some(&parts.join(" — ")));
    }

}
