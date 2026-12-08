//! Editori-ikkuna: (valinnainen) tiedostopuu, välilehdet, haku ja tilarivi.

use gtk::prelude::*;
use gtk::{gio, glib};
use sourceview5::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

use super::quickopen::{Mode as QuickMode, QuickOpen};
use super::tab::{Tab, TabOptions};

fn group_action(tab: &Tab, name: &str) -> Option<gio::SimpleAction> {
    tab.action_group.borrow().as_ref()?.lookup_action(name).and_downcast::<gio::SimpleAction>()
}
use super::App;

const MAX_FILE_SIZE: u64 = 64 * 1024 * 1024;

pub struct Win {
    pub app: Weak<App>,
    pub window: gtk::ApplicationWindow,
    pub root: Option<PathBuf>,
    notebook: gtk::Notebook,
    stack: gtk::Stack,
    tabs: RefCell<Vec<Rc<Tab>>>,
    sidebar: Option<super::tree::Sidebar>,
    history: Option<super::history::History>,
    /// Koko sivupalkki (puu + historia), Ctrl+B piilottaa
    side: Option<gtk::Widget>,
    quick_open: Rc<QuickOpen>,
    search_bar: gtk::SearchBar,
    search_entry: gtk::SearchEntry,
    search_settings: sourceview5::SearchSettings,
    replace_row: gtk::Box,
    replace_entry: gtk::Entry,
    match_label: gtk::Label,
    status: gtk::Label,
    status_pos: gtk::Label,
    status_lang: gtk::Label,
    status_branch: gtk::Label,
    status_gen: Rc<Cell<u64>>,
    minimap: Cell<bool>,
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
        file_section.append(Some(crate::tr!("Uusi välilehti", "New tab").as_str()), Some("win.new-tab"));
        file_section.append(Some(crate::tr!("Etsi tiedosto…", "Find file…").as_str()), Some("win.quick-open"));
        file_section.append(Some(crate::tr!("Avaa levyltä…", "Open from disk…").as_str()), Some("win.open"));
        file_section.append(Some(crate::tr!("Hae projektista…", "Search in project…").as_str()), Some("win.find-in-project"));
        file_section.append(Some(crate::tr!("Siirry symboliin…", "Go to symbol…").as_str()), Some("win.goto-symbol"));
        file_section.append(Some(crate::tr!("Avaa kansio…", "Open folder…").as_str()), Some("win.open-folder"));
        file_section.append(Some(crate::tr!("Tallenna", "Save").as_str()), Some("win.save"));
        file_section.append(Some(crate::tr!("Tallenna nimellä…", "Save as…").as_str()), Some("win.save-as"));
        menu.append_section(None, &file_section);
        let view_section = gio::Menu::new();
        view_section.append(Some(crate::tr!("Etsi", "Find").as_str()), Some("win.find"));
        view_section.append(Some(crate::tr!("Esikatselu (md/html)", "Preview (md/html)").as_str()), Some("win.preview"));
        view_section.append(Some(crate::tr!("Näytä/piilota tiedostopuu", "Show/hide sidebar").as_str()), Some("win.toggle-sidebar"));
        view_section.append(Some(crate::tr!("Näytä/piilota minikartta", "Show/hide minimap").as_str()), Some("win.toggle-minimap"));
        view_section.append(Some(crate::tr!("Rivitys", "Word wrap").as_str()), Some("win.toggle-wrap"));
        view_section.append(Some(crate::tr!("Vertaa haaraan…", "Compare with branch…").as_str()), Some("win.compare-base"));
        view_section.append(Some(crate::tr!("Suurenna tekstiä", "Zoom in").as_str()), Some("win.zoom-in"));
        view_section.append(Some(crate::tr!("Pienennä tekstiä", "Zoom out").as_str()), Some("win.zoom-out"));
        view_section.append(Some(crate::tr!("Vaihda: tiedosto / diff", "Toggle: file / diff").as_str()), Some("win.show-diff"));
        view_section.append(Some(crate::tr!("Näytä muutos kursorin rivillä", "Show change at cursor").as_str()), Some("win.peek-change"));
        view_section.append(Some(crate::tr!("Seuraava muutos", "Next change").as_str()), Some("win.next-change"));
        view_section.append(Some(crate::tr!("Edellinen muutos", "Previous change").as_str()), Some("win.prev-change"));
        view_section.append(Some(crate::tr!("Vaihda blame-tila", "Cycle blame mode").as_str()), Some("win.cycle-blame"));
        view_section.append(Some(crate::tr!("Tyhjennä korostukset", "Clear highlights").as_str()), Some("win.clear-highlights"));
        menu.append_section(None, &view_section);
        let app_section = gio::Menu::new();
        app_section.append(Some(crate::tr!("Asetukset", "Settings").as_str()), Some("win.settings"));
        app_section.append(Some(crate::tr!("Sulje välilehti", "Close tab").as_str()), Some("win.close-tab"));
        app_section.append(Some(crate::tr!("Lopeta", "Quit").as_str()), Some("app.quit"));
        menu.append_section(None, &app_section);

        let menu_button = gtk::MenuButton::builder().label("☰").menu_model(&menu).build();
        let header = gtk::HeaderBar::new();
        header.pack_end(&menu_button);
        window.set_titlebar(Some(&header));

        let search_entry = gtk::SearchEntry::builder()
            .placeholder_text(crate::tr!("Etsi (Enter = seuraava, Shift+Enter = edellinen)", "Find (Enter = next, Shift+Enter = previous)"))
            .width_chars(40)
            .build();
        let win_cell: Rc<RefCell<Weak<Win>>> = Rc::new(RefCell::new(Weak::new()));
        let search_settings = sourceview5::SearchSettings::new();
        search_settings.set_wrap_around(true);
        // Haun valinnat: kirjainkoko, kokonaiset sanat, säännöllinen lauseke
        let toggle = |label: &str, tip: String, prop: &str| {
            let b = gtk::ToggleButton::builder().label(label).tooltip_text(tip).css_classes(["flat", "liitu-search-toggle"]).build();
            b.bind_property("active", &search_settings, prop).sync_create().bidirectional().build();
            b
        };
        let case_btn = toggle("Aa", crate::tr!("Kirjainkoko", "Match case"), "case-sensitive");
        let word_btn = toggle("ab", crate::tr!("Kokonaiset sanat", "Whole words"), "at-word-boundaries");
        let regex_btn = toggle(".*", crate::tr!("Säännöllinen lauseke", "Regular expression"), "regex-enabled");
        let match_label = gtk::Label::builder().css_classes(["liitu-match-count"]).width_chars(9).build();
        let find_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        find_row.append(&search_entry);
        find_row.append(&match_label);
        find_row.append(&case_btn);
        find_row.append(&word_btn);
        find_row.append(&regex_btn);
        let replace_entry = gtk::Entry::builder()
            .placeholder_text(crate::tr!("Korvaa (regex: \\1 viittaa ryhmään)", "Replace (regex: \\1 refers to a group)"))
            .width_chars(40)
            .build();
        let replace_one = gtk::Button::with_label(crate::trs!("Korvaa", "Replace"));
        let replace_all = gtk::Button::with_label(crate::trs!("Korvaa kaikki", "Replace all"));
        let replace_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        replace_row.append(&replace_entry);
        replace_row.append(&replace_one);
        replace_row.append(&replace_all);
        replace_row.set_visible(false);
        let wc = win_cell.clone();
        replace_one.connect_clicked(move |_| {
            if let Some(w) = wc.borrow().upgrade() {
                w.replace_current();
            }
        });
        let wc = win_cell.clone();
        replace_all.connect_clicked(move |_| {
            if let Some(w) = wc.borrow().upgrade() {
                w.replace_all();
            }
        });
        let wc = win_cell.clone();
        replace_entry.connect_activate(move |_| {
            if let Some(w) = wc.borrow().upgrade() {
                w.replace_current();
            }
        });
        let wc = win_cell.clone();
        search_settings.connect_notify_local(None, move |_, _| {
            if let Some(w) = wc.borrow().upgrade() {
                w.update_match_count();
            }
        });
        let search_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
        search_box.append(&find_row);
        search_box.append(&replace_row);
        let search_bar = gtk::SearchBar::builder().child(&search_box).show_close_button(true).build();
        search_bar.connect_entry(&search_entry);

        let notebook = gtk::Notebook::builder()
            .scrollable(true)
            .show_border(false)
            .hexpand(true)
            .vexpand(true)
            .build();
        let empty = gtk::Label::builder()
            .label(crate::tr!("Ctrl+P etsi tiedosto · Ctrl+N uusi välilehti", "Ctrl+P find file · Ctrl+Shift+F search project · Ctrl+N new tab"))
            .css_classes(["dim-label"])
            .build();
        let stack = gtk::Stack::new();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&notebook, Some("tabs"));

        // Tilarivi: viesti | rivi ja sarake | kieli | git-haara
        let status = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["liitu-status-msg"])
            .build();
        let status_pos = gtk::Label::new(None);
        let status_lang = gtk::Label::new(None);
        let status_branch = gtk::Label::builder()
            .css_classes(["liitu-branch"])
            .tooltip_text(crate::tr!("Vertaa haaraan… (muutosmerkit ja muutoslista)", "Compare with branch… (change markers and changes list)"))
            .build();
        let click = gtk::GestureClick::new();
        click.connect_released(|g, _, _, _| {
            if let Some(w) = g.widget() {
                WidgetExt::activate_action(&w, "win.compare-base", None).ok();
            }
        });
        status_branch.add_controller(click);
        let statusbar = gtk::Box::new(gtk::Orientation::Horizontal, 18);
        statusbar.add_css_class("liitu-statusbar");
        statusbar.append(&status);
        statusbar.append(&status_pos);
        statusbar.append(&status_lang);
        statusbar.append(&status_branch);

        let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
        vbox.append(&search_bar);

        let sidebar = root.as_ref().map(|r| {
            let (wc, wc2, wc3, wc4) = (win_cell.clone(), win_cell.clone(), win_cell.clone(), win_cell.clone());
            super::tree::build(
                r,
                Rc::new(move |p: PathBuf| {
                    if let Some(w) = wc.borrow().upgrade() {
                        w.tree_preview(p);
                    }
                }),
                {
                    let wc = wc4.clone();
                    Rc::new(move |p: PathBuf| {
                        if let Some(w) = wc.borrow().upgrade() {
                            w.tree_open(p);
                        }
                    })
                },
                Rc::new(move |p: PathBuf| {
                    if let Some(w) = wc3.borrow().upgrade() {
                        w.open_at_first_change(p);
                    }
                }),
                {
                    let wc = wc4.clone();
                    Rc::new(move |p: PathBuf| {
                        if let Some(w) = wc.borrow().upgrade() {
                            w.change_preview(p);
                        }
                    })
                },
                Rc::new(move |p: PathBuf| {
                    if let Some(w) = wc2.borrow().upgrade() {
                        w.show_diff(p);
                    }
                }),
            )
        });
        let palette = app.palette();
        let history = root.as_ref().filter(|r| crate::git::repo_root_of_dir(r).is_some()).map(|r| {
            let wc = win_cell.clone();
            super::history::build(r, palette, move |repo, hash, summary, pin| {
                if let Some(w) = wc.borrow().upgrade() {
                    w.show_commit(repo, hash, summary, pin);
                }
            })
        });
        // Sivupalkki: ylhäällä muutokset + tiedostopuu, alhaalla PR:t + historia (säädettävä jako)
        let side_widget: Option<gtk::Widget> = sidebar.as_ref().map(|sb| -> gtk::Widget { match &history {
            Some(h) => {
                let p = gtk::Paned::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .start_child(&sb.widget)
                    .end_child(&h.widget)
                    .resize_start_child(true)
                    .shrink_end_child(false)
                    .css_classes(["liitu-side-paned"])
                    .build();
                // Alkujako suhteessa korkeuteen, kun koko tiedetään (sen jälkeen käyttäjän säätämä)
                let done = Cell::new(false);
                p.connect_max_position_notify(move |p| {
                    if !done.get() && p.max_position() > 100 {
                        done.set(true);
                        p.set_position(p.max_position() * 62 / 100);
                    }
                });
                p.upcast()
            }
            None => sb.widget.clone(),
        }})
        // Sivupalkki ei vaadi leveyttä: kapeana sisältö lyhenee ja leikkautuu oikealta
        .map(|w| {
            let sw = gtk::ScrolledWindow::builder()
                .child(&w)
                .hscrollbar_policy(gtk::PolicyType::External)
                .vscrollbar_policy(gtk::PolicyType::Never)
                .build();
            // Ei koskaan vaakavieritystä (GTK vierittäisi fokusoidun rivin näkyviin → vasen reuna leikkautuu)
            sw.hadjustment().connect_value_changed(|a| {
                if a.value() != 0.0 {
                    a.set_value(0.0);
                }
            });
            sw.upcast()
        });
        match &side_widget {
            Some(side) => {
                let paned = gtk::Paned::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .start_child(side)
                    .end_child(&stack)
                    .position(250)
                    .resize_start_child(false)
                    // Sivupalkin saa kavennettua alle luonnollisen leveytensä (tekstit lyhenevät/leikkautuvat)
                    .shrink_start_child(true)
                    .shrink_end_child(false)
                    .vexpand(true)
                    .build();
                vbox.append(&paned);
            }
            None => {
                stack.set_vexpand(true);
                vbox.append(&stack);
            }
        }
        vbox.append(&statusbar);
        window.set_child(Some(&vbox));

        let (wc, wc2, wc3) = (win_cell.clone(), win_cell.clone(), win_cell.clone());
        let quick_open = QuickOpen::new(
            &vbox,
            move |path, line| {
                if let Some(w) = wc.borrow().upgrade() {
                    match w.open_preview(path) {
                        Ok(t) => {
                            if let Some(l) = line {
                                t.goto(l, None);
                            }
                        }
                        Err(e) => w.show_status(&e),
                    }
                }
            },
            move |line| {
                if let Some(t) = wc2.borrow().upgrade().and_then(|w| w.current_tab()) {
                    t.goto(line, None);
                    t.view.grab_focus();
                }
            },
            move || {
                if let Some(w) = wc3.borrow().upgrade() {
                    WidgetExt::activate_action(&w.window, "win.open", None).ok();
                }
            },
        );
        let wc = win_cell.clone();
        quick_open.set_dirty_check(move |p| {
            wc.borrow().upgrade().is_some_and(|w| {
                w.tabs.borrow().iter().any(|t| t.buffer.is_modified() && t.path.borrow().as_deref() == Some(p))
            })
        });
        window.add_css_class("liitu");

        let win = Rc::new(Win {
            app: Rc::downgrade(app),
            window,
            root,
            notebook,
            stack,
            tabs: RefCell::new(Vec::new()),
            sidebar,
            history,
            side: side_widget.clone(),
            quick_open,
            search_bar,
            search_entry,
            search_settings,
            replace_row,
            replace_entry: replace_entry.clone(),
            match_label,
            status,
            status_pos,
            status_lang,
            status_branch,
            status_gen: Rc::new(Cell::new(0)),
            minimap: Cell::new(app.minimap_default()),
            force_close: Cell::new(false),
            untitled_counter: Cell::new(0),
        });
        *win_cell.borrow_mut() = Rc::downgrade(&win);
        if let Some(sb) = &win.sidebar {
            // Uudelleennimetty tiedosto tai kansio: avoimet välilehdet uuteen polkuun
            let weak = Rc::downgrade(&win);
            sb.set_on_renamed(move |old, new| {
                let Some(w) = weak.upgrade() else { return };
                for t in w.tabs() {
                    let p = t.path.borrow().clone();
                    if let Some(rest) = p.as_ref().and_then(|p| p.strip_prefix(&old).ok()) {
                        let np = if rest.as_os_str().is_empty() { new.clone() } else { new.join(rest) };
                        t.set_path(np);
                        t.after_path_change();
                    }
                }
                w.update_title();
            });
        }
        win.connect_signals();
        // Git-tila päivittyy myös itsestään, kun ikkuna on aktiivinen
        let weak = Rc::downgrade(&win);
        glib::timeout_add_local(Duration::from_secs(5), move || {
            let Some(w) = weak.upgrade() else { return glib::ControlFlow::Break };
            if w.window.is_active() {
                if let Some(sb) = &w.sidebar {
                    sb.refresh();
                }
            }
            // Istunto talteen kaatumisen varalta (kirjoitetaan vain, jos se muuttui)
            w.save_session();
            glib::ControlFlow::Continue
        });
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
                w.update_statusbar_for(tab.as_deref());
                if let Some(t) = &tab {
                    t.git_refresh();
                    // Puu seuraa aktiivista välilehteä
                    if let (Some(sb), Some(p)) = (&w.sidebar, t.path.borrow().as_ref()) {
                        sb.reveal(p);
                    }
                }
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
                    w.replace_row.set_visible(false);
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
                .message(crate::tr!("Tallentamattomia muutoksia", "Unsaved changes"))
                .detail(dirty.join(", "))
                .buttons([crate::tr!("Peruuta", "Cancel"), crate::tr!("Sulje tallentamatta", "Close without saving")])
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
        // Fokus takaisin ikkunaan: käyttäjä on voinut commitoida terminaalissa
        let w = Rc::downgrade(self);
        self.window.connect_is_active_notify(move |win| {
            if win.is_active() {
                if let Some(w) = w.upgrade() {
                    w.refresh_git();
                }
            }
        });
        let w = Rc::downgrade(self);
        self.window.connect_destroy(move |_| {
            if let Some(w) = w.upgrade() {
                // "Sulje tallentamatta": varmuuskopiot pois, muuten ne jäävät palautettaviksi
                if w.force_close.get() {
                    for t in w.tabs.borrow().iter() {
                        t.drop_backup();
                        t.buffer.set_modified(false);
                    }
                }
                w.save_session();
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
            let tab = Tab::new(None, "", &w.tab_options(), n);
            w.add_tab(tab);
        });
        self.add_action("open", |w| {
            let dialog = gtk::FileDialog::builder().title(crate::tr!("Avaa tiedosto", "Open file")).modal(true).build();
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
        self.add_action("settings", |w| {
            // Asetukset ovat tiedosto: luodaan pohjasta, jos puuttuu, ja avataan liitussa
            let path = crate::config::config_path();
            if !path.exists() {
                let lang = if crate::i18n::is_en() { "language = \"en\"" } else { "language = \"fi\"" };
                let template = include_str!("../../../../config.example.toml").replace("language = \"fi\"", lang);
                let res = path.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| std::fs::write(&path, template));
                if let Err(e) = res {
                    return w.show_status(&format!("{}: {e}", path.display()));
                }
            }
            if let Some(app) = w.app.upgrade() {
                match app.open_path(path, None, None, None) {
                    Ok(_) => w.show_status(&crate::tr!(
                        "Asetukset tulevat voimaan, kun liitu käynnistetään uudelleen",
                        "Settings take effect when liitu is restarted"
                    )),
                    Err(e) => w.show_status(&e),
                }
            }
        });
        self.add_action("focus-sidebar", |w| {
            if let (Some(sb), Some(side)) = (&w.sidebar, &w.side) {
                side.set_visible(true);
                sb.focus_tree();
            }
        });
        self.add_action("quick-open", |w| w.show_quick_open(QuickMode::Files, ""));
        self.add_action("goto-symbol", |w| w.show_quick_open(QuickMode::Files, "@"));
        self.add_action("find-in-project", |w| {
            // Valinta (yksi rivi) hakusanaksi
            let sel = w
                .current_tab()
                .and_then(|t| t.buffer.selection_bounds().map(|(s, e)| t.buffer.text(&s, &e, false).to_string()))
                .filter(|s| !s.contains('\n'))
                .unwrap_or_default();
            w.show_quick_open(QuickMode::Text, &sel);
        });
        self.add_action("open-folder", |w| {
            let dialog = gtk::FileDialog::builder().title(crate::tr!("Avaa kansio", "Open folder")).modal(true).build();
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
        self.add_action("replace", |w| {
            WidgetExt::activate_action(&w.window, "win.find", None).ok();
            w.replace_row.set_visible(true);
        });
        self.add_action("replace-in-project", |w| {
            let sel = w
                .current_tab()
                .and_then(|t| t.buffer.selection_bounds().map(|(s, e)| t.buffer.text(&s, &e, false).to_string()))
                .filter(|s| !s.contains('\n'))
                .unwrap_or_default();
            w.show_quick_open(QuickMode::Replace, &sel);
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
                w.show_status(&crate::tr!("Esikatselu toimii markdown- ja HTML-tiedostoille", "Preview works for Markdown and HTML files"));
            }
        });
        self.add_action("toggle-sidebar", |w| {
            if let Some(side) = &w.side {
                side.set_visible(!side.is_visible());
            }
        });
        // Ctrl+Alt+D vaihtaa näkymää: tiedosto ↔ sen diff
        self.add_action("show-diff", |w| {
            let Some(t) = w.current_tab() else { return };
            let diff_of = t.diff_of.borrow().clone();
            if let Some(p) = diff_of {
                if p.exists() {
                    w.open_at_first_change(p);
                }
                return;
            }
            let path = t.path.borrow().clone();
            match path {
                Some(p) => w.show_diff(p),
                None => w.show_status(&crate::tr!("Tiedostoa ei ole tallennettu", "The file has not been saved")),
            }
        });
        self.add_action("next-change", |w| w.goto_change(true));
        self.add_action("prev-change", |w| w.goto_change(false));
        self.add_action("peek-change", |w| {
            if let Some(t) = w.current_tab() {
                if !t.peek_change_at_cursor(false) {
                    w.show_status(&crate::tr!("Tällä rivillä ei ole commitoimattomia muutoksia", "No uncommitted changes on this line"));
                }
            }
        });
        self.add_action("cycle-blame", |w| {
            if let Some(app) = w.app.upgrade() {
                let mode = app.blame_mode.get().next();
                app.set_blame_mode(mode);
                w.show_status(mode.label());
            }
        });
        for (name, delta) in [("zoom-in", 1.0), ("zoom-out", -1.0), ("zoom-reset", 0.0)] {
            self.add_action(name, move |w| {
                if let Some(app) = w.app.upgrade() {
                    let size = app.zoom(delta);
                    w.show_status(&crate::tr!("Tekstikoko {} pt", "Text size {} pt", size));
                }
            });
        }
        self.add_action("compare-base", |w| w.choose_compare_base());
        self.add_action("toggle-wrap", |w| {
            if let Some(t) = w.current_tab() {
                let on = t.toggle_wrap();
                w.show_status(if on { crate::trs!("Rivitys päällä", "Word wrap on") } else { crate::trs!("Rivitys pois", "Word wrap off") });
            }
        });
        self.add_action("toggle-minimap", |w| {
            let visible = !w.minimap.get();
            w.minimap.set(visible);
            for t in w.tabs.borrow().iter() {
                t.set_minimap(visible);
            }
        });
        self.add_action("clear-highlights", |w| {
            for t in w.tabs.borrow().iter() {
                t.clear_highlights();
            }
        });
    }

    fn tab_options(&self) -> TabOptions {
        let app = self.app.upgrade();
        TabOptions {
            scheme: app.as_ref().and_then(|a| a.scheme.borrow().clone()),
            palette: app.as_ref().map(|a| a.palette()).unwrap_or(&super::theme::LIITUTAULU),
            blame_mode: app.as_ref().map(|a| a.blame_mode.get()).unwrap_or_default(),
            minimap: self.minimap.get(),
        }
    }

    fn goto_change(&self, forward: bool) {
        let Some(t) = self.current_tab() else { return };
        if t.diff_of.borrow().is_some() {
            return;
        }
        if !t.goto_change(forward) {
            self.show_status(&crate::tr!("Ei commitoimattomia muutoksia", "No uncommitted changes"));
        }
    }

    /// Enter / tuplaklikkaus muutoslistassa: pysyvä välilehti ensimmäisen muutoksen kohdalta.
    pub fn open_at_first_change(self: &Rc<Self>, path: PathBuf) {
        match self.open_preview(path) {
            Ok(tab) => {
                tab.set_preview(false);
                tab.jump_to_first_change();
                tab.view.grab_focus();
            }
            Err(e) => self.show_status(&e),
        }
    }

    /// Valinta muutoslistassa: esikatselu ensimmäisen muutoksen kohdalta, fokus jää listaan.
    fn change_preview(self: &Rc<Self>, path: PathBuf) {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        match self.open_preview(path) {
            Ok(tab) => tab.jump_to_first_change(),
            Err(e) => self.show_status(&e),
        }
        if let Some(f) = focus {
            f.grab_focus();
        }
    }

    /// Vertailuhaaran valinta: HEAD (commitoimattomat) tai haara, kuten PR:ssä.
    fn choose_compare_base(self: &Rc<Self>) {
        let repo = self
            .current_tab()
            .and_then(|t| t.path.borrow().as_deref().and_then(crate::git::repo_root))
            .or_else(|| self.root.as_deref().and_then(crate::git::repo_root_of_dir));
        let Some(repo) = repo else {
            return self.show_status(&crate::tr!("Ei git-repoa", "Not a git repository"));
        };
        let current = crate::git::base();
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["liitu-base-list"]).build();
        let mut choices: Vec<Option<String>> = vec![None];
        choices.extend(crate::git::branches(&repo).into_iter().map(Some));
        for c in &choices {
            let text = match c {
                None => crate::tr!("HEAD – commitoimattomat muutokset", "HEAD – uncommitted changes"),
                Some(b) => b.clone(),
            };
            let mark = if *c == current { "✓ " } else { "   " };
            let l = gtk::Label::builder().label(format!("{mark}{text}")).xalign(0.0).build();
            list.append(&l);
        }
        let sc = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(360)
            .min_content_width(260)
            .build();
        let title = gtk::Label::builder()
            .label(crate::tr!("Vertaa haaraan", "Compare with"))
            .xalign(0.0)
            .css_classes(["liitu-tree-title"])
            .build();
        let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
        b.append(&title);
        b.append(&sc);
        let pop = gtk::Popover::builder().child(&b).position(gtk::PositionType::Top).build();
        pop.set_parent(&self.status_branch);
        pop.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        let (w, p) = (Rc::downgrade(self), pop.downgrade());
        list.connect_row_activated(move |_, row| {
            let choice = choices.get(row.index().max(0) as usize).cloned().flatten();
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
            if let Some(w) = w.upgrade() {
                w.set_compare_base(choice);
            }
        });
        pop.popup();
    }

    pub fn set_compare_base(&self, base: Option<String>) {
        crate::git::set_base(base.clone());
        // Kaikki ikkunat ja välilehdet vertaavat uuteen kohtaan
        if let Some(app) = self.app.upgrade() {
            app.refresh_all_git();
        }
        self.show_status(&match base {
            Some(b) => crate::tr!("Verrataan haaraan {}", "Comparing with {}", b),
            None => crate::tr!("Verrataan HEADiin (commitoimattomat muutokset)", "Comparing with HEAD (uncommitted changes)"),
        });
    }

    pub fn refresh_all_tabs_git(&self) {
        for t in self.tabs.borrow().iter() {
            t.git_refresh();
        }
        if let Some(sb) = &self.sidebar {
            sb.refresh();
        }
        self.update_statusbar_for(self.current_tab().as_deref());
    }

    fn refresh_git(&self) {
        if let Some(t) = self.current_tab() {
            t.git_refresh();
        }
        if let Some(sb) = &self.sidebar {
            sb.refresh();
        }
        if let Some(h) = &self.history {
            h.refresh();
        }
    }

    /// Avaa commitin sisällön vain luku -välilehteen (tai siirtyy olemassa olevaan).
    pub fn show_commit(self: &Rc<Self>, repo: PathBuf, hash: String, summary: String, pin: bool) {
        // Esikatselu (valinta listassa) jättää fokuksen listaan
        let keep_focus = if pin { None } else { gtk::prelude::GtkWindowExt::focus(&self.window) };
        let title = format!("{} {}", &hash[..7.min(hash.len())], summary);
        let title: String = if title.chars().count() > 40 {
            title.chars().take(39).collect::<String>() + "…"
        } else {
            title
        };
        let existing = self.tabs.borrow().iter().find(|t| t.fixed_title.borrow().as_deref() == Some(&title)).cloned();
        if let Some(t) = existing {
            self.focus_tab(&t);
            if pin {
                t.set_preview(false);
            } else if let Some(f) = keep_focus {
                f.grab_focus();
            }
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let h = hash.clone();
            let Ok(res) = gio::spawn_blocking(move || crate::git::show_commit(&repo, &h)).await else { return };
            let Some(w) = weak.upgrade() else { return };
            match res {
                Ok(text) => {
                    let tab = Tab::new(None, "", &w.tab_options(), 0);
                    tab.make_commit_view(title, &format!("{hash}\n{summary}"), &text);
                    w.add_tab_as(tab, !pin);
                    if let Some(f) = keep_focus {
                        f.grab_focus();
                    }
                }
                Err(e) => w.show_status(&e),
            }
        });
    }

    /// Demoskriptille: pikahaun valinnan siirto ja ponnahdusikkunoiden sulkeminen.
    pub fn quick_open_step(&self, step: i32) {
        self.quick_open.move_selection(step);
    }

    pub fn change_select(&self, n: i32) {
        if let Some(sb) = &self.sidebar {
            sb.select_change(n);
        }
    }

    pub fn tree_file_menu(&self, pos: u32) {
        if let Some(sb) = &self.sidebar {
            sb.file_menu(pos);
        }
    }

    pub fn tree_select(&self, pos: u32) {
        if let Some(sb) = &self.sidebar {
            sb.select(pos);
        }
    }

    pub fn focus_name(&self) -> String {
        gtk::prelude::GtkWindowExt::focus(&self.window).map(|f| f.type_().name().to_string()).unwrap_or_default()
    }

    pub fn close_popovers(&self) {
        self.quick_open.close();
        if let Some(t) = self.current_tab() {
            t.close_popover();
        }
    }

    fn show_quick_open(&self, mode: QuickMode, initial: &str) {
        // Haun konteksti: ikkunan kansio, muuten nykyisen tiedoston repo tai hakemisto
        let tab = self.current_tab();
        let current = tab.as_ref().and_then(|t| t.path.borrow().clone());
        let base = self.root.clone().or_else(|| {
            let p = current.as_ref()?;
            crate::git::repo_root(p).or_else(|| p.parent().map(Path::to_path_buf))
        });
        let tabs: Vec<PathBuf> = self
            .tabs
            .borrow()
            .iter()
            .filter_map(|t| t.path.borrow().clone())
            .filter(|p| Some(p) != current.as_ref())
            .collect();
        let cur = tab.map(|t| {
            let (s, e) = t.buffer.bounds();
            let lang = t.buffer.language().map(|l| l.id().to_string()).unwrap_or_default();
            let path = t.path.borrow().as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            (t.buffer.text(&s, &e, false).to_string(), lang, path)
        });
        self.quick_open.show(mode, base, tabs, cur, initial);
    }

    /// Avaa (tai päivittää) tiedoston commitoimattomat muutokset omaan välilehteen.
    pub fn show_diff(self: &Rc<Self>, path: PathBuf) {
        let Some(repo) = crate::git::repo_root(&path) else {
            self.show_status(&crate::tr!("Tiedosto ei ole git-repossa", "The file is not in a git repository"));
            return;
        };
        let existing = self.tabs.borrow().iter().find(|t| t.diff_of.borrow().as_deref() == Some(&path)).cloned();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let p = path.clone();
            let Ok(res) = gio::spawn_blocking(move || crate::git::diff_text(&repo, &p)).await else { return };
            let Some(w) = weak.upgrade() else { return };
            let diff = match res {
                Ok(d) => d,
                Err(e) => return w.show_status(&e),
            };
            match existing {
                Some(t) => {
                    t.set_diff_text(&diff);
                    w.focus_tab(&t);
                }
                None => {
                    let tab = Tab::new(None, "", &w.tab_options(), 0);
                    tab.make_diff_view(path, &diff);
                    w.add_tab(tab);
                }
            }
        });
    }

    fn update_statusbar_for(&self, tab: Option<&Tab>) {
        let Some(t) = tab else {
            self.status_pos.set_text("");
            self.status_lang.set_text("");
            self.status_branch.set_text("");
            return;
        };
        if let Some(info) = t.image_info() {
            self.status_pos.set_text(&info);
            self.status_lang.set_text(crate::trs!("Kuva", "Image"));
            self.status_branch.set_text(&branch_label(t.branch()));
            return;
        }
        let iter = t.buffer.iter_at_mark(&t.buffer.get_insert());
        let col = t.view.visual_column(&iter) + 1;
        let pos = match t.buffer.selection_bounds() {
            Some((s, e)) => crate::tr!("{} merkkiä valittu", "{} characters selected", e.offset() - s.offset()),
            None => crate::tr!("Rivi {}, sarake {}", "Line {}, column {}", iter.line() + 1, col),
        };
        self.status_pos.set_text(&pos);
        let lang = t.buffer.language().map(|l| l.name().to_string()).unwrap_or_else(|| crate::tr!("Teksti", "Text"));
        let indent = if t.view.is_insert_spaces_instead_of_tabs() {
            crate::tr!("Välilyönnit {}", "Spaces {}", t.view.tab_width())
        } else {
            crate::tr!("Sarkaimet", "Tabs")
        };
        self.status_lang.set_text(&format!("{lang} · {indent}"));
        self.status_branch.set_text(&branch_label(t.branch()));
    }

    pub fn set_blame_mode(&self, mode: super::gitview::BlameMode) {
        for t in self.tabs.borrow().iter() {
            t.set_blame_mode(mode);
        }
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

    /// Puun valinta: esikatselu, fokus pysyy puussa (nuolilla voi selata).
    fn tree_preview(self: &Rc<Self>, path: PathBuf) {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        if let Err(e) = self.open_preview(path) {
            self.show_status(&e);
        }
        if let Some(f) = focus {
            f.grab_focus();
        }
    }

    /// Enter / tuplaklikkaus puussa: pysyvä välilehti ja fokus editoriin.
    fn tree_open(self: &Rc<Self>, path: PathBuf) {
        match self.open_preview(path) {
            Ok(t) => {
                t.set_preview(false);
                t.view.grab_focus();
            }
            Err(e) => self.show_status(&e),
        }
    }

    /// Avaa tiedoston esikatseluvälilehteen (tai siirtyy jo avoimeen).
    pub fn open_preview(self: &Rc<Self>, path: PathBuf) -> Result<Rc<Tab>, String> {
        if let Some(t) = self.find_tab(&path) {
            self.focus_tab(&t);
            return Ok(t);
        }
        if let Some((w, t)) = self.app.upgrade().and_then(|a| a.find_tab_pub(&path)) {
            w.focus_tab(&t);
            w.window.present();
            return Ok(t);
        }
        let tab = self.load_tab(path, None)?;
        self.add_tab_as(tab.clone(), true);
        Ok(tab)
    }

    fn load_tab(self: &Rc<Self>, path: PathBuf, guard: Option<Vec<PathBuf>>) -> Result<Rc<Tab>, String> {
        if super::tab::is_image_path(&path) && path.is_file() {
            let tab = Tab::new(Some(path.clone()), "", &self.tab_options(), 0);
            tab.make_image_view(&path);
            *tab.guard.borrow_mut() = guard;
            return Ok(tab);
        }
        let text = match std::fs::metadata(&path) {
            Ok(m) if m.len() > MAX_FILE_SIZE => {
                return Err(crate::tr!("{}: liian suuri ({} Mt)", "{}: too large ({} MB)", path.display(), m.len() / 1_048_576));
            }
            Ok(_) => {
                let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                String::from_utf8(bytes)
                    .map_err(|_| crate::tr!("{}: ei UTF-8-tekstiä (binääritiedosto?)", "{}: not UTF-8 text (binary file?)", path.display()))?
            }
            // Uusi tiedosto: avataan tyhjänä, luodaan tallennettaessa.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let tab = Tab::new(Some(path), &text, &self.tab_options(), 0);
        *tab.guard.borrow_mut() = guard;
        Ok(tab)
    }

    /// Nykyiset välilehdet istunnoksi (näkyvässä järjestyksessä, diff/commit-näkymät pois).
    fn session_snapshot(&self) -> super::session::WinSession {
        let current = self.current_tab();
        let mut s = super::session::WinSession::default();
        for i in 0..self.notebook.n_pages() {
            let Some(page) = self.notebook.nth_page(Some(i)) else { continue };
            let Some(t) = self.tabs.borrow().iter().find(|t| t.root.upcast_ref::<gtk::Widget>() == &page).cloned() else { continue };
            if !t.is_document() {
                continue;
            }
            let path = t.path.borrow().clone();
            if path.is_none() && !t.buffer.is_modified() {
                continue; // tyhjä nimetön välilehti
            }
            if current.as_ref().is_some_and(|c| Rc::ptr_eq(c, &t)) {
                s.active = s.tabs.len();
            }
            let backup = t.buffer.is_modified().then(|| {
                t.write_backup_now();
                t.backup_id()
            });
            s.tabs.push(super::session::TabSession { path, line: t.cursor_line(), backup });
        }
        s
    }

    /// Tallentaa kansion istunnon (vain kansioikkunoille).
    pub fn save_session(&self) {
        if !super::session::enabled() {
            return;
        }
        if let Some(root) = &self.root {
            super::session::save(root, &self.session_snapshot());
        }
    }

    /// Palauttaa kansion välilehdet ja tallentamattomat muutokset.
    pub fn restore_session(self: &Rc<Self>) {
        if !super::session::enabled() {
            return;
        }
        let Some(root) = self.root.clone() else { return };
        let Some(s) = super::session::load(&root) else { return };
        let mut restored = Vec::new();
        for ts in &s.tabs {
            let backup = ts.backup.as_deref().and_then(super::session::read_backup);
            let tab = match &ts.path {
                Some(p) if self.find_tab(p).is_some() => continue,
                Some(p) if p.exists() || backup.is_some() => match self.load_tab(p.clone(), None) {
                    Ok(t) => t,
                    Err(_) => continue,
                },
                Some(_) => continue, // poistettu tiedosto ilman muutoksia
                None => {
                    let Some(b) = &backup else { continue };
                    let n = self.untitled_counter.get() + 1;
                    self.untitled_counter.set(n);
                    let t = Tab::new(None, "", &self.tab_options(), n);
                    if let Some(id) = &ts.backup {
                        t.set_backup_id(id.clone());
                    }
                    t.apply_backup(b);
                    self.add_tab(t.clone());
                    restored.push(t);
                    continue;
                }
            };
            self.add_tab(tab.clone());
            if let Some(b) = &backup {
                tab.apply_backup(b);
            }
            if ts.line > 1 {
                tab.goto(ts.line, None);
            }
            restored.push(tab);
        }
        if let Some(t) = restored.get(s.active).or(restored.last()) {
            self.focus_tab(t);
        }
        let unsaved = restored.iter().filter(|t| t.buffer.is_modified()).count();
        if unsaved > 0 {
            self.show_status(&crate::tr!(
                "Palautettiin {} välilehteä, joissa on tallentamattomia muutoksia",
                "Restored {} tabs with unsaved changes",
                unsaved
            ));
        }
    }

    pub fn open_file(self: &Rc<Self>, path: PathBuf, guard: Option<Vec<PathBuf>>) -> Result<Rc<Tab>, String> {
        let tab = self.load_tab(path, guard)?;
        self.add_tab(tab.clone());
        Ok(tab)
    }

    pub fn add_tab(self: &Rc<Self>, tab: Rc<Tab>) {
        self.add_tab_as(tab, false);
    }

    /// Lisää välilehden. Esikatseluvälilehti korvaa edellisen esikatselun (jos sitä ei ole muokattu).
    pub fn add_tab_as(self: &Rc<Self>, tab: Rc<Tab>, preview: bool) {
        let tab_label = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        tab_label.append(&tab.label);
        tab_label.append(&tab.close_button);
        tab.set_preview(preview);
        let old_preview = if preview {
            self.tabs.borrow().iter().find(|t| t.transient.get() && !t.buffer.is_modified()).cloned()
        } else {
            None
        };
        // Lisätään listaan ennen notebookia, jotta switch-page löytää välilehden.
        self.tabs.borrow_mut().push(tab.clone());
        let n = match old_preview.as_ref().and_then(|o| self.notebook.page_num(&o.root)) {
            Some(pos) => self.notebook.insert_page(&tab.root, Some(&tab_label), Some(pos + 1)),
            None => self.notebook.append_page(&tab.root, Some(&tab_label)),
        };
        self.notebook.set_tab_reorderable(&tab.root, true);
        self.notebook.set_current_page(Some(n));
        if let Some(old) = old_preview {
            self.remove_tab(&old);
        }
        let n = self.notebook.page_num(&tab.root).unwrap_or(n);
        self.setup_tab_label(&tab, &tab_label);

        let (w, t) = (Rc::downgrade(self), Rc::downgrade(&tab));
        tab.close_button.connect_clicked(move |_| {
            if let (Some(w), Some(t)) = (w.upgrade(), t.upgrade()) {
                w.close_tab(&t);
            }
        });
        let (w, t) = (Rc::downgrade(self), Rc::downgrade(&tab));
        tab.buffer.connect_mark_set(move |buf, _, mark| {
            if mark != &buf.get_insert() && mark.name().as_deref() != Some("selection_bound") {
                return;
            }
            if let (Some(w), Some(t)) = (w.upgrade(), t.upgrade()) {
                if w.current_tab().is_some_and(|c| Rc::ptr_eq(&c, &t)) {
                    w.update_statusbar_for(Some(&t));
                }
            }
        });
        let w = Rc::downgrade(self);
        *tab.on_blame_click.borrow_mut() = Some(Box::new(move |repo, hash, summary| {
            if let Some(w) = w.upgrade() {
                w.show_commit(repo, hash, summary, false);
            }
        }));
        let t = Rc::downgrade(&tab);
        tab.buffer.connect_end_user_action(move |_| {
            if let Some(t) = t.upgrade() {
                t.set_preview(false);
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
            .message(crate::tr!("Tallennetaanko muutokset tiedostoon {}?", "Save changes to {}?", tab.display_name()))
            .buttons(["Peruuta", crate::trs!("Hylkää", "Discard"), crate::trs!("Tallenna", "Save")])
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

    /// Välilehden otsikon hiiritoiminnot: tuplaklikkaus = pidä auki, keskiklikkaus = sulje,
    /// oikea klikkaus = valikko.
    fn setup_tab_label(self: &Rc<Self>, tab: &Rc<Tab>, label: &gtk::Box) {
        let group = gio::SimpleActionGroup::new();
        let add = |name: &str, f: fn(&Rc<Win>, &Rc<Tab>)| {
            let a = gio::SimpleAction::new(name, None);
            let (w, t) = (Rc::downgrade(self), Rc::downgrade(tab));
            a.connect_activate(move |_, _| {
                if let (Some(w), Some(t)) = (w.upgrade(), t.upgrade()) {
                    f(&w, &t);
                }
            });
            group.add_action(&a);
        };
        add("close", |w, t| w.close_tab(t));
        add("close-others", |w, t| w.close_tabs_where(|o, _| !Rc::ptr_eq(o, t)));
        add("close-right", |w, t| {
            let pos = w.notebook.page_num(&t.root).unwrap_or(0);
            w.close_tabs_where(|_, i| i > pos)
        });
        add("close-saved", |w, _| w.close_tabs_where(|o, _| !o.buffer.is_modified()));
        add("close-all", |w, _| w.close_tabs_where(|_, _| true));
        add("keep-open", |_, t| t.set_preview(false));
        add("copy-path", |w, t| {
            if let Some(p) = &*t.path.borrow() {
                w.window.clipboard().set_text(&p.to_string_lossy());
                w.show_status(&crate::tr!("Polku kopioitu", "Path copied"));
            }
        });
        label.insert_action_group("tab", Some(&group));

        let menu = gio::Menu::new();
        let s1 = gio::Menu::new();
        s1.append(Some(crate::tr!("Sulje", "Close").as_str()), Some("tab.close"));
        s1.append(Some(crate::tr!("Sulje muut", "Close others").as_str()), Some("tab.close-others"));
        s1.append(Some(crate::tr!("Sulje oikealla olevat", "Close to the right").as_str()), Some("tab.close-right"));
        s1.append(Some(crate::tr!("Sulje tallennetut", "Close saved").as_str()), Some("tab.close-saved"));
        s1.append(Some(crate::tr!("Sulje kaikki", "Close all").as_str()), Some("tab.close-all"));
        let s2 = gio::Menu::new();
        s2.append(Some(crate::tr!("Pidä auki", "Keep open").as_str()), Some("tab.keep-open"));
        s2.append(Some(crate::tr!("Kopioi polku", "Copy path").as_str()), Some("tab.copy-path"));
        menu.append_section(None, &s1);
        menu.append_section(None, &s2);
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.set_parent(label);
        popover.set_has_arrow(false);

        let click = gtk::GestureClick::new();
        click.set_button(0);
        let (w, t) = (Rc::downgrade(self), Rc::downgrade(tab));
        click.connect_pressed(move |g, n, x, y| {
            let (Some(w), Some(t)) = (w.upgrade(), t.upgrade()) else { return };
            match g.current_button() {
                gtk::gdk::BUTTON_SECONDARY => {
                    if let Some(a) = group_action(&t, "keep-open") {
                        a.set_enabled(t.transient.get());
                    }
                    popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                    popover.popup();
                    g.set_state(gtk::EventSequenceState::Claimed);
                }
                gtk::gdk::BUTTON_MIDDLE => {
                    g.set_state(gtk::EventSequenceState::Claimed);
                    w.close_tab(&t);
                }
                gtk::gdk::BUTTON_PRIMARY if n == 2 => t.set_preview(false),
                _ => {}
            }
        });
        label.add_controller(click);
        *tab.action_group.borrow_mut() = Some(group);
    }

    /// Sulkee ehdon täyttävät välilehdet. Tallentamattomat jätetään auki (ei kymmentä dialogia).
    fn close_tabs_where(self: &Rc<Self>, pred: impl Fn(&Rc<Tab>, u32) -> bool) {
        let tabs: Vec<(Rc<Tab>, u32)> = self
            .tabs
            .borrow()
            .iter()
            .filter_map(|t| self.notebook.page_num(&t.root).map(|i| (t.clone(), i)))
            .collect();
        let mut kept = 0;
        for (t, i) in tabs {
            if !pred(&t, i) {
                continue;
            }
            if t.buffer.is_modified() {
                kept += 1;
            } else {
                self.remove_tab(&t);
            }
        }
        if kept > 0 {
            self.show_status(&crate::tr!("{kept} tallentamatonta välilehteä jätettiin auki", "{kept} unsaved tabs were left open"));
        }
    }

    fn remove_tab(&self, tab: &Rc<Tab>) {
        // Suljettu välilehti: muutokset joko tallennettiin tai hylättiin
        tab.drop_backup();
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
        if tab.diff_of.borrow().is_some() {
            self.show_status(&crate::tr!("Muutosnäkymä on vain luku", "The changes view is read-only"));
            return;
        }
        if !save_as && tab.path.borrow().is_some() {
            match tab.save() {
                Ok(()) => {
                    tab.git_refresh();
                    if let Some(sb) = &self.sidebar {
                        sb.refresh();
                    }
                    self.show_status(&crate::tr!("Tallennettu {}", "Saved {}", tab.display_name()));
                }
                Err(e) => self.show_status(&e),
            }
            return;
        }
        let dialog = gtk::FileDialog::builder().title(crate::tr!("Tallenna nimellä", "Save as")).modal(true).build();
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
                    t.after_path_change();
                    w.update_title();
                    w.show_status(&crate::tr!("Tallennettu {}", "Saved {}", t.display_name()));
                }
                Err(e) => w.show_status(&e),
            }
        });
    }

    fn update_match_count(&self) {
        let Some(tab) = self.current_tab() else { return self.match_label.set_text("") };
        if self.search_settings.search_text().is_none() || !self.search_bar.is_search_mode() {
            return self.match_label.set_text("");
        }
        let ctx = tab.search_context(&self.search_settings);
        let total = ctx.occurrences_count();
        let pos = tab.buffer.selection_bounds().map(|(s, e)| ctx.occurrence_position(&s, &e)).unwrap_or(0);
        self.match_label.set_text(&match total {
            -1 => String::new(), // lasketaan vielä
            0 => crate::tr!("ei osumia", "no results"),
            n if pos > 0 => format!("{pos}/{n}"),
            n => crate::tr!("{} osumaa", "{} matches", n),
        });
    }

    /// Korvaa valitun osuman (jos valinta on osuma) ja siirtyy seuraavaan.
    fn replace_current(&self) {
        let Some(tab) = self.current_tab() else { return };
        let ctx = tab.search_context(&self.search_settings);
        let repl = self.replace_entry.text();
        if let Some((mut s, mut e)) = tab.buffer.selection_bounds() {
            if ctx.occurrence_position(&s, &e) > 0 {
                tab.buffer.begin_user_action();
                if let Err(err) = ctx.replace(&mut s, &mut e, &repl) {
                    self.show_status(&err.to_string());
                }
                tab.buffer.end_user_action();
            }
        }
        self.find(true, false);
    }

    fn replace_all(&self) {
        let Some(tab) = self.current_tab() else { return };
        let ctx = tab.search_context(&self.search_settings);
        let repl = self.replace_entry.text();
        tab.buffer.begin_user_action();
        match ctx.replace_all(&repl) {
            Ok(n) => self.show_status(&crate::tr!("Korvattiin {} osumaa", "Replaced {} matches", n)),
            Err(err) => self.show_status(&err.to_string()),
        }
        tab.buffer.end_user_action();
        self.update_match_count();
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
        self.update_match_count();
    }

    fn open_html_preview(&self, tab: &Tab) {
        let Some(path) = tab.path.borrow().clone() else {
            self.show_status(&crate::tr!("Tallenna tiedosto ensin", "Save the file first"));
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
            Ok(_) => self.show_status(&crate::tr!("HTML-esikatselu avautuu omaan ikkunaan (päivittyy tallennettaessa)", "HTML preview opens in its own window (updates on save)")),
            Err(e) => self.show_status(&crate::tr!("liitu-html ei käynnistynyt: {e}", "liitu-html did not start: {e}")),
        }
    }

    pub fn show_status(&self, msg: &str) {
        self.status.set_text(msg);
        let generation = self.status_gen.get() + 1;
        self.status_gen.set(generation);
        let (label, current) = (self.status.clone(), self.status_gen.clone());
        glib::timeout_add_local_once(Duration::from_secs(6), move || {
            if current.get() == generation {
                label.set_text("");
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
        if parts.last().map(String::as_str) != Some("liitu") {
            parts.push("liitu".into());
        }
        self.window.set_title(Some(&parts.join(" — ")));
    }

}

/// Tilarivin haara, ja vertailuhaara, jos sellainen on valittu: "⎇ feature ↔ main".
fn branch_label(branch: Option<String>) -> String {
    match (branch, crate::git::base()) {
        (Some(b), Some(base)) => format!("⎇ {b} ↔ {base}"),
        (Some(b), None) => format!("⎇ {b}"),
        (None, Some(base)) => format!("↔ {base}"),
        (None, None) => String::new(),
    }
}
