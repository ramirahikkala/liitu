//! Sivupalkki: commitoimattomien muutosten lista ja tiedostopuu.
//!
//! Puu: GtkTreeListModel + GtkDirectoryList. Kansioiden sisältö luetaan vasta,
//! kun ne avataan, joten iso kansio aukeaa heti. Git-tila haetaan taustalla
//! (`git status`) ja näkyvät rivit värjätään sen mukaan.

use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::git::{self, FileStatus};

const ATTRS: &str = "standard::name,standard::display-name,standard::type";
const HIDDEN: &[&str] = &[".git", ".hg", ".svn", "__pycache__", ".DS_Store"];

fn dir_model(dir: &gio::File) -> gio::ListModel {
    let list = gtk::DirectoryList::new(Some(ATTRS), Some(dir));
    list.set_monitored(true);
    let filter = gtk::CustomFilter::new(|obj| {
        let info = obj.downcast_ref::<gio::FileInfo>().expect("FileInfo");
        let name = info.name();
        !HIDDEN.iter().any(|h| name.as_os_str() == *h)
    });
    let filtered = gtk::FilterListModel::new(Some(list), Some(filter));
    let sorter = gtk::CustomSorter::new(|a, b| {
        let a = a.downcast_ref::<gio::FileInfo>().expect("FileInfo");
        let b = b.downcast_ref::<gio::FileInfo>().expect("FileInfo");
        let ad = a.file_type() == gio::FileType::Directory;
        let bd = b.file_type() == gio::FileType::Directory;
        let ord = bd.cmp(&ad).then_with(|| {
            a.display_name().to_lowercase().cmp(&b.display_name().to_lowercase())
        });
        ord.into()
    });
    gtk::SortListModel::new(Some(filtered), Some(sorter)).upcast()
}

fn info_file(info: &gio::FileInfo) -> Option<gio::File> {
    info.attribute_object("standard::file")?.downcast::<gio::File>().ok()
}

struct BoundRow {
    name: glib::WeakRef<gtk::Label>,
    badge: glib::WeakRef<gtk::Label>,
    path: PathBuf,
    is_dir: bool,
}

struct State {
    root: PathBuf,
    repo: Option<PathBuf>,
    files: RefCell<HashMap<PathBuf, FileStatus>>,
    /// Kansiot, joiden alla on muutoksia
    dirs: RefCell<HashMap<PathBuf, FileStatus>>,
    bound: RefCell<Vec<BoundRow>>,
    changes_section: gtk::Box,
    changes_title: gtk::Label,
    changes_list: gtk::ListBox,
    on_open_change: Rc<dyn Fn(PathBuf)>,
    on_preview_change: Rc<dyn Fn(PathBuf)>,
    on_diff: Rc<dyn Fn(PathBuf)>,
    refreshing: std::cell::Cell<bool>,
    /// Viimeksi näytetty muutoslista: rakennetaan uudelleen vain, jos se muuttui
    shown_changes: RefCell<Vec<(PathBuf, FileStatus)>>,
    on_open: Rc<dyn Fn(PathBuf)>,
    /// Tiedosto nimettiin uudelleen (avoin välilehti seuraa)
    on_renamed: RefCell<Option<Rc<dyn Fn(PathBuf, PathBuf)>>>,
    /// Valinnan palautus uudelleenrakennuksessa ei avaa tiedostoa
    restoring: std::cell::Cell<bool>,
}

impl State {
    fn style_row(&self, row: &BoundRow) {
        let (Some(name), Some(badge)) = (row.name.upgrade(), row.badge.upgrade()) else { return };
        let base = if row.is_dir { "liitu-dir" } else { "liitu-file" };
        let status = if row.is_dir {
            self.dirs.borrow().get(&row.path).copied()
        } else {
            self.files.borrow().get(&row.path).copied()
        };
        match status {
            Some(st) => {
                name.set_css_classes(&[base, st.css_class()]);
                badge.set_css_classes(&["liitu-badge", st.css_class()]);
                badge.set_text(if row.is_dir { "•" } else { st.letter() });
                badge.set_tooltip_text(Some(st.label()));
            }
            None => {
                name.set_css_classes(&[base]);
                badge.set_text("");
                badge.set_tooltip_text(None);
            }
        }
    }

    fn set_status(&self, entries: Vec<(PathBuf, FileStatus)>) {
        let mut files = HashMap::new();
        let mut dirs: HashMap<PathBuf, FileStatus> = HashMap::new();
        for (p, st) in &entries {
            files.insert(p.clone(), *st);
            for a in p.ancestors().skip(1) {
                if !a.starts_with(&self.root) {
                    break;
                }
                dirs.entry(a.to_path_buf()).or_insert(FileStatus::Modified);
            }
        }
        *self.files.borrow_mut() = files;
        *self.dirs.borrow_mut() = dirs;
        self.bound.borrow_mut().retain(|r| r.name.upgrade().is_some());
        for r in self.bound.borrow().iter() {
            self.style_row(r);
        }
        self.rebuild_changes(&entries);
    }

    fn rebuild_changes(&self, entries: &[(PathBuf, FileStatus)]) {
        let shown: Vec<_> = entries.iter().filter(|(p, _)| p.starts_with(&self.root)).collect();
        let new: Vec<(PathBuf, FileStatus)> = shown.iter().map(|(p, s)| (p.clone(), *s)).collect();
        self.changes_section.set_visible(!shown.is_empty());
        self.changes_title.set_text(&match crate::git::base() {
            Some(b) => crate::tr!("MUUTOKSET vs {}  {}", "CHANGES vs {}  {}", b, shown.len()),
            None => crate::tr!("MUUTOKSET  {}", "CHANGES  {}", shown.len()),
        });
        if *self.shown_changes.borrow() == new {
            return; // ei muutoksia: valinta ja fokus säilyvät
        }
        *self.shown_changes.borrow_mut() = new;
        let selected = self.changes_list.selected_row().map(|r| r.widget_name().to_string());
        let had_focus = self.changes_list.focus_child().is_some();
        while let Some(child) = self.changes_list.first_child() {
            self.changes_list.remove(&child);
        }
        let base = self.repo.as_deref().unwrap_or(&self.root);
        for (path, st) in shown {
            let rel = path.strip_prefix(base).unwrap_or(path);
            let name = rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let dir = rel.parent().map(|d| d.display().to_string()).unwrap_or_default();
            let badge = gtk::Label::builder().label(st.letter()).css_classes(["liitu-badge", st.css_class()]).build();
            let name_l = gtk::Label::builder()
                .label(&name)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .css_classes(["liitu-file", st.css_class()])
                .build();
            let dir_l = gtk::Label::builder()
                .label(&dir)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::Start)
                .css_classes(["liitu-change-dir"])
                .build();
            // ±-nappi avaa diffin; näkyy, kun hiiri on rivin päällä
            let diff_btn = gtk::Button::builder()
                .label("±")
                .tooltip_text(crate::tr!("Näytä diff", "Show diff"))
                .css_classes(["flat", "liitu-diff-button"])
                .focusable(false)
                .build();
            let on_diff = self.on_diff.clone();
            let p = path.clone();
            diff_btn.connect_clicked(move |_| on_diff(p.clone()));
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            b.append(&name_l);
            b.append(&dir_l);
            b.append(&diff_btn);
            b.append(&badge);
            let row = gtk::ListBoxRow::builder()
                .child(&b)
                .tooltip_text(crate::tr!("{} ({}) – avaa ensimmäisen muutoksen kohdalta", "{} ({}) – opens at the first change", rel.display(), st.label()))
                .build();
            // Polku talteen rivin nimeen, jotta aktivointi löytää sen
            row.set_widget_name(&path.to_string_lossy());
            self.changes_list.append(&row);
        }
        // Palautetaan valinta (ja fokus) samaan tiedostoon
        if let Some(sel) = selected {
            let mut c = self.changes_list.first_child();
            while let Some(w) = c {
                c = w.next_sibling();
                if let Some(row) = w.downcast_ref::<gtk::ListBoxRow>() {
                    if row.widget_name() == sel.as_str() {
                        self.restoring.set(true);
                        self.changes_list.select_row(Some(row));
                        self.restoring.set(false);
                        if had_focus {
                            row.grab_focus();
                        }
                    }
                }
            }
        }
    }
}

/// Sivupalkki, jonka git-tilan ikkuna päivittää.
pub struct Sidebar {
    pub widget: gtk::Widget,
    state: Rc<State>,
    list: gtk::ListView,
    /// Ohjelmallinen valinta (puu seuraa välilehteä) ei avaa esikatselua
    quiet: Rc<std::cell::Cell<bool>>,
    reveal_gen: Rc<std::cell::Cell<u64>>,
}

fn row_path(row: &gtk::TreeListRow) -> Option<PathBuf> {
    let info = row.item().and_downcast::<gio::FileInfo>()?;
    info_file(&info).and_then(|f| f.path())
}

/// Tiedostonimen tarkistus: ei polkuja eikä tyhjää.
fn valid_name(name: &str) -> Result<&str, String> {
    let n = name.trim();
    if n.is_empty() || n == "." || n == ".." || n.contains('/') || n.contains('\0') {
        return Err(crate::tr!("Virheellinen nimi", "Invalid name"));
    }
    Ok(n)
}

/// Luo tiedoston tai kansion `dir`-kansioon. Olemassa olevaa ei korvata.
pub fn create_entry(dir: &Path, name: &str, is_dir: bool) -> Result<PathBuf, String> {
    let p = dir.join(valid_name(name)?);
    if p.exists() {
        return Err(crate::tr!("{} on jo olemassa", "{} already exists", p.display()));
    }
    if is_dir {
        std::fs::create_dir(&p).map_err(|e| e.to_string())?;
    } else {
        std::fs::OpenOptions::new().write(true).create_new(true).open(&p).map_err(|e| e.to_string())?;
    }
    Ok(p)
}

/// Nimeää tiedoston tai kansion uudelleen samassa kansiossa.
pub fn rename_entry(path: &Path, name: &str) -> Result<PathBuf, String> {
    let dir = path.parent().ok_or(crate::tr!("Virheellinen polku", "Invalid path"))?;
    let new = dir.join(valid_name(name)?);
    if new == path {
        return Ok(new);
    }
    if new.exists() {
        return Err(crate::tr!("{} on jo olemassa", "{} already exists", new.display()));
    }
    std::fs::rename(path, &new).map_err(|e| e.to_string())?;
    Ok(new)
}

/// Tiedostopuun valikko: uusi tiedosto/kansio, nimeä uudelleen, roskakoriin, kopioi polku.
fn show_file_menu(st: &Rc<State>, anchor: &gtk::Widget, path: &Path, x: f64, y: f64) {
    let is_dir = path.is_dir();
    let is_root = path == st.root;
    let dir = if is_dir { path.to_path_buf() } else { path.parent().map(Path::to_path_buf).unwrap_or_else(|| st.root.clone()) };
    let pop = gtk::Popover::builder().has_arrow(false).position(gtk::PositionType::Bottom).build();
    pop.set_parent(anchor);
    pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
    menu.add_css_class("liitu-file-menu");
    let item = |label: &str| {
        let b = gtk::Button::builder().label(label).css_classes(["flat"]).build();
        if let Some(l) = b.child().and_downcast::<gtk::Label>() {
            l.set_xalign(0.0);
        }
        menu.append(&b);
        b
    };
    // Nimikenttä samaan ponnahdusikkunaan (uusi / nimeä uudelleen)
    let ask = {
        let (pop, st) = (pop.downgrade(), Rc::downgrade(st));
        move |title: String, initial: String, select_stem: bool, done: Rc<dyn Fn(&Rc<State>, &str) -> Result<(), String>>| {
            let (Some(pop), Some(_)) = (pop.upgrade(), st.upgrade()) else { return };
            let entry = gtk::Entry::builder().text(&initial).width_chars(32).build();
            let err = gtk::Label::builder().xalign(0.0).css_classes(["liitu-error"]).visible(false).build();
            let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
            b.add_css_class("liitu-file-menu");
            b.append(&gtk::Label::builder().label(&title).xalign(0.0).css_classes(["liitu-tree-title"]).build());
            b.append(&entry);
            b.append(&err);
            pop.set_child(Some(&b));
            entry.grab_focus();
            // Nimetessä valitaan nimi ilman päätettä
            let stem = if select_stem { initial.rfind('.').filter(|&i| i > 0).unwrap_or(initial.len()) } else { initial.len() };
            entry.select_region(0, initial[..stem].chars().count() as i32);
            let (p2, st2) = (pop.downgrade(), st.clone());
            entry.connect_activate(move |e| {
                let Some(st) = st2.upgrade() else { return };
                match done(&st, &e.text()) {
                    Ok(()) => {
                        if let Some(p) = p2.upgrade() {
                            p.popdown();
                        }
                    }
                    Err(m) => {
                        err.set_text(&m);
                        err.set_visible(true);
                    }
                }
            });
        }
    };
    let ask = Rc::new(ask);
    let new_file = item(crate::trs!("Uusi tiedosto…", "New file…"));
    let (a, d) = (ask.clone(), dir.clone());
    new_file.connect_clicked(move |_| {
        let d = d.clone();
        a(crate::tr!("Uusi tiedosto kansioon {}", "New file in {}", d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), String::new(), false, Rc::new(move |st, name| {
            let p = create_entry(&d, name, false)?;
            (st.on_open)(p);
            Ok(())
        }));
    });
    let new_dir = item(crate::trs!("Uusi kansio…", "New folder…"));
    let (a, d) = (ask.clone(), dir.clone());
    new_dir.connect_clicked(move |_| {
        let d = d.clone();
        a(crate::tr!("Uusi kansio kansioon {}", "New folder in {}", d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), String::new(), false, Rc::new(move |_, name| {
            create_entry(&d, name, true).map(|_| ())
        }));
    });
    if !is_root {
        let rename = item(crate::trs!("Nimeä uudelleen…", "Rename…"));
        let (a, p) = (ask.clone(), path.to_path_buf());
        rename.connect_clicked(move |_| {
            let p = p.clone();
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            a(crate::tr!("Nimeä uudelleen", "Rename"), name, true, Rc::new(move |st, name| {
                let new = rename_entry(&p, name)?;
                let cb = st.on_renamed.borrow().clone();
                if let Some(cb) = cb {
                    cb(p.clone(), new);
                }
                Ok(())
            }));
        });
        let trash = item(crate::trs!("Siirrä roskakoriin", "Move to trash"));
        let (p, pw) = (path.to_path_buf(), pop.downgrade());
        trash.connect_clicked(move |b| {
            if let Some(pop) = pw.upgrade() {
                pop.popdown();
            }
            if let Err(e) = gio::File::for_path(&p).trash(gio::Cancellable::NONE) {
                // Roskakoria ei ole (esim. kontti tai eri levy): ei poisteta pysyvästi kysymättä
                let d = gtk::AlertDialog::builder()
                    .message(crate::tr!("Roskakoriin siirto epäonnistui", "Could not move to trash"))
                    .detail(e.to_string())
                    .build();
                d.show(b.root().and_downcast_ref::<gtk::Window>());
            }
        });
    }
    let copy = item(crate::trs!("Kopioi polku", "Copy path"));
    let (p, pw) = (path.to_path_buf(), pop.downgrade());
    copy.connect_clicked(move |b| {
        b.clipboard().set_text(&p.to_string_lossy());
        if let Some(pop) = pw.upgrade() {
            pop.popdown();
        }
    });
    pop.set_child(Some(&menu));
    pop.popup();
}

impl Sidebar {
    /// Demoskriptille: tiedostovalikko puun riville.
    pub fn file_menu(&self, pos: u32) {
        let Some(sel) = self.list.model().and_downcast::<gtk::SingleSelection>() else { return };
        let Some(path) = sel.item(pos).and_downcast::<gtk::TreeListRow>().as_ref().and_then(row_path) else { return };
        show_file_menu(&self.state, self.list.upcast_ref(), &path, 60.0, 14.0 + pos as f64 * 30.0);
    }

    /// Avoin välilehti seuraa uudelleennimeämistä.
    pub fn set_on_renamed(&self, f: impl Fn(PathBuf, PathBuf) + 'static) {
        *self.state.on_renamed.borrow_mut() = Some(Rc::new(f));
    }

    /// Demoskriptille: valitse puun rivi (kuten nuolinäppäimellä).
    pub fn select(&self, pos: u32) {
        if let Some(sel) = self.list.model().and_downcast::<gtk::SingleSelection>() {
            sel.set_selected(pos);
            self.list.scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
        }
    }

    /// Demoskriptille: valitse muutoslistan rivi ja fokusoi se.
    pub fn select_change(&self, n: i32) {
        if let Some(row) = self.state.changes_list.row_at_index(n) {
            row.grab_focus();
            self.state.changes_list.select_row(Some(&row));
        }
    }

    /// Näyttää tiedoston puussa: avaa yläkansiot ja valitsee rivin (ei avaa mitään).
    /// Kansioiden sisältö latautuu taustalla, joten edetään taso kerrallaan.
    pub fn reveal(&self, path: &Path) {
        let Ok(rel) = path.strip_prefix(&self.state.root) else { return };
        let Some(sel) = self.list.model().and_downcast::<gtk::SingleSelection>() else { return };
        if sel.selected_item().and_downcast::<gtk::TreeListRow>().and_then(|r| row_path(&r)).as_deref() == Some(path) {
            return;
        }
        let mut targets = Vec::new();
        let mut acc = self.state.root.clone();
        for c in rel.components() {
            acc.push(c);
            targets.push(acc.clone());
        }
        let generation = self.reveal_gen.get() + 1;
        self.reveal_gen.set(generation);
        let (gen_cell, quiet, list) = (self.reveal_gen.clone(), self.quiet.clone(), self.list.downgrade());
        glib::spawn_future_local(async move {
            let mut from = 0u32;
            for (i, target) in targets.iter().enumerate() {
                let mut found = None;
                // Odotetaan enintään ~2 s, että kansion sisältö latautuu
                for _ in 0..40 {
                    if gen_cell.get() != generation {
                        return; // uudempi pyyntö
                    }
                    found = (from..sel.n_items())
                        .find(|&p| sel.item(p).and_downcast::<gtk::TreeListRow>().and_then(|r| row_path(&r)).as_ref() == Some(target));
                    if found.is_some() {
                        break;
                    }
                    glib::timeout_future(std::time::Duration::from_millis(50)).await;
                }
                let Some(pos) = found else { return };
                let Some(row) = sel.item(pos).and_downcast::<gtk::TreeListRow>() else { return };
                if i + 1 < targets.len() {
                    row.set_expanded(true);
                    from = pos + 1;
                } else {
                    quiet.set(true);
                    sel.set_selected(pos);
                    quiet.set(false);
                    if let Some(l) = list.upgrade() {
                        l.scroll_to(pos, gtk::ListScrollFlags::NONE, None);
                    }
                }
            }
        });
    }

    /// Fokus tiedostopuuhun (Ctrl+Shift+E).
    pub fn focus_tree(&self) {
        self.list.grab_focus();
    }

    /// Hakee `git status`in taustalla ja päivittää puun ja muutoslistan.
    pub fn refresh(&self) {
        let Some(repo) = self.state.repo.clone() else { return };
        if self.state.refreshing.replace(true) {
            return;
        }
        let state = self.state.clone();
        glib::spawn_future_local(async move {
            let res = gio::spawn_blocking(move || git::status(&repo)).await;
            state.refreshing.set(false);
            if let Ok(Ok(entries)) = res {
                state.set_status(entries);
            }
        });
    }
}

/// `on_preview`: valinta vaihtui (klikkaus tai nuolinäppäin) → esikatselu, fokus jää puuhun.
/// `on_open`: Enter tai tuplaklikkaus → pysyvä välilehti, fokus editoriin.
pub fn build(
    root: &Path,
    on_preview: Rc<dyn Fn(PathBuf)>,
    on_open: Rc<dyn Fn(PathBuf)>,
    on_open_change: Rc<dyn Fn(PathBuf)>,
    on_preview_change: Rc<dyn Fn(PathBuf)>,
    on_diff: Rc<dyn Fn(PathBuf)>,
) -> Sidebar {
    let changes_title = gtk::Label::builder().xalign(0.0).css_classes(["liitu-tree-title"]).build();
    let changes_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .activate_on_single_click(false)
        .css_classes(["liitu-changes"])
        .build();
    let changes_scroller = gtk::ScrolledWindow::builder()
        .child(&changes_list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(170)
        .build();
    let changes_section = gtk::Box::new(gtk::Orientation::Vertical, 0);
    changes_section.add_css_class("liitu-changes-section");
    changes_section.append(&changes_title);
    changes_section.append(&changes_scroller);
    changes_section.set_visible(false);

    let state = Rc::new(State {
        root: root.to_path_buf(),
        repo: git::repo_root_of_dir(root),
        files: RefCell::new(HashMap::new()),
        dirs: RefCell::new(HashMap::new()),
        bound: RefCell::new(Vec::new()),
        changes_section: changes_section.clone(),
        changes_title,
        changes_list: changes_list.clone(),
        on_open_change,
        on_preview_change,
        on_diff,
        refreshing: std::cell::Cell::new(false),
        shown_changes: RefCell::new(Vec::new()),
        on_open: on_open.clone(),
        on_renamed: RefCell::new(None),
        restoring: std::cell::Cell::new(false),
    });
    // Valinta (klikkaus tai nuolet) → esikatselu, fokus jää listaan; Enter/tuplaklikkaus → pysyvä
    let st = Rc::downgrade(&state);
    changes_list.connect_row_selected(move |_, row| {
        let (Some(st), Some(row)) = (st.upgrade(), row) else { return };
        if st.restoring.get() {
            return;
        }
        let path = PathBuf::from(row.widget_name().as_str());
        if path.is_file() {
            (st.on_preview_change)(path);
        } else {
            (st.on_diff)(path);
        }
    });
    let st = Rc::downgrade(&state);
    changes_list.connect_row_activated(move |_, row| {
        if let Some(st) = st.upgrade() {
            let path = PathBuf::from(row.widget_name().as_str());
            // Poistettua tiedostoa tai alimoduulia (hakemisto) ei voi avata: näytetään diff
            if path.is_file() {
                (st.on_open_change)(path);
            } else {
                (st.on_diff)(path);
            }
        }
    });

    let tree = gtk::TreeListModel::new(dir_model(&gio::File::for_path(root)), false, false, |obj| {
        let info = obj.downcast_ref::<gio::FileInfo>()?;
        if info.file_type() == gio::FileType::Directory {
            Some(dir_model(&info_file(info)?))
        } else {
            None
        }
    });
    let selection = gtk::SingleSelection::new(Some(tree));
    selection.set_autoselect(false);

    let factory = gtk::SignalListItemFactory::new();
    let st_menu = Rc::downgrade(&state);
    factory.connect_setup(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let name = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        let badge = gtk::Label::builder().css_classes(["liitu-badge"]).build();
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.append(&name);
        row.append(&badge);
        let expander = gtk::TreeExpander::new();
        expander.set_child(Some(&row));
        expander.set_indent_for_icon(true);
        // Kansion klikkaus avaa/sulkee sen (tiedostot hoitaa valinnan muutos)
        let click = gtk::GestureClick::new();
        let e = expander.downgrade();
        click.connect_released(move |_, n, _, _| {
            if n != 1 {
                return;
            }
            if let Some(r) = e.upgrade().and_then(|e| e.list_row()) {
                if r.is_expandable() {
                    r.set_expanded(!r.is_expanded());
                }
            }
        });
        row.add_controller(click);
        // Oikea klikkaus: tiedostotoiminnot
        let menu = gtk::GestureClick::builder().button(3).build();
        let (e, st) = (expander.downgrade(), st_menu.clone());
        menu.connect_pressed(move |g, _, x, y| {
            let (Some(e), Some(st)) = (e.upgrade(), st.upgrade()) else { return };
            let Some(path) = e.list_row().as_ref().and_then(row_path) else { return };
            let Some(w) = g.widget() else { return };
            show_file_menu(&st, &w, &path, x, y);
        });
        row.add_controller(menu);
        item.set_child(Some(&expander));
    });
    // Tyhjän alueen oikea klikkaus: uusi tiedosto/kansio juureen
    let st_root = Rc::downgrade(&state);
    let st = Rc::downgrade(&state);
    factory.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let Some(row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
        let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
        let Some(info) = row.item().and_downcast::<gio::FileInfo>() else { return };
        expander.set_list_row(Some(&row));
        let Some(rbox) = expander.child().and_downcast::<gtk::Box>() else { return };
        let Some(name) = rbox.first_child().and_downcast::<gtk::Label>() else { return };
        let Some(badge) = rbox.last_child().and_downcast::<gtk::Label>() else { return };
        name.set_text(&info.display_name());
        let Some(path) = info_file(&info).and_then(|f| f.path()) else { return };
        let Some(st) = st.upgrade() else { return };
        let is_dir = info.file_type() == gio::FileType::Directory;
        let mut bound = st.bound.borrow_mut();
        bound.retain(|r| r.name.upgrade().is_some_and(|n| n != name));
        bound.push(BoundRow { name: name.downgrade(), badge: badge.downgrade(), path, is_dir });
        let r = bound.last().expect("juuri lisätty");
        st.style_row(r);
    });

    let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
    // Valinta (klikkaus tai nuolet) avaa tiedoston esikatseluun; Enter/tuplaklikkaus pysyväksi
    let file_of = |row: &gtk::TreeListRow| -> Option<PathBuf> {
        let info = row.item().and_downcast::<gio::FileInfo>()?;
        if info.file_type() == gio::FileType::Directory {
            return None;
        }
        info_file(&info).and_then(|f| f.path())
    };
    let quiet = Rc::new(std::cell::Cell::new(false));
    let q = quiet.clone();
    selection.connect_selected_item_notify(move |sel| {
        if q.get() {
            return;
        }
        if let Some(path) = sel.selected_item().and_downcast::<gtk::TreeListRow>().as_ref().and_then(file_of) {
            on_preview(path);
        }
    });
    let sel = selection.clone();
    list.connect_activate(move |_, pos| {
        let Some(row) = sel.item(pos).and_downcast::<gtk::TreeListRow>() else { return };
        match file_of(&row) {
            Some(path) => on_open(path),
            None => row.set_expanded(!row.is_expanded()),
        }
    });
    // Oikea nuoli avaa kansion, vasen sulkee tai siirtyy ylätasolle
    let keys = gtk::EventControllerKey::new();
    let sel = selection.clone();
    let lv = list.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        use gtk::gdk::Key;
        let Some(row) = sel.selected_item().and_downcast::<gtk::TreeListRow>() else { return glib::Propagation::Proceed };
        match key {
            Key::Right if row.is_expandable() && !row.is_expanded() => row.set_expanded(true),
            Key::Left if row.is_expanded() => row.set_expanded(false),
            Key::Left => {
                if let Some(parent) = row.parent() {
                    let pos = parent.position();
                    sel.set_selected(pos);
                    if let Some(lv) = lv.upgrade() {
                        lv.scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
                    }
                }
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    list.add_controller(keys);
    let menu = gtk::GestureClick::builder().button(3).build();
    menu.connect_pressed(move |g, _, x, y| {
        // Rivin oma valikko hoitaa rivien klikkaukset; tämä vain tyhjälle alueelle
        let Some(w) = g.widget() else { return };
        if w.pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|p| p.ancestor(gtk::TreeExpander::static_type()).is_some()) {
            return;
        }
        if let Some(st) = st_root.upgrade() {
            let root = st.root.clone();
            show_file_menu(&st, &w, &root, x, y);
        }
    });
    list.add_controller(menu);

    let title = gtk::Label::builder()
        .label(
            root.file_name()
                .map(|n| n.to_string_lossy().to_uppercase())
                .unwrap_or_else(|| root.display().to_string()),
        )
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .tooltip_text(root.display().to_string())
        .css_classes(["liitu-tree-title"])
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .child(&list)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    vbox.add_css_class("liitu-sidebar");
    vbox.append(&changes_section);
    vbox.append(&title);
    vbox.append(&scroller);
    let sidebar = Sidebar { widget: vbox.upcast(), state, list, quiet, reveal_gen: Rc::new(std::cell::Cell::new(0)) };
    sidebar.refresh();
    sidebar
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_ops() {
        let d = tempfile::tempdir().unwrap();
        let f = create_entry(d.path(), " uusi.txt ", false).unwrap();
        assert_eq!(f, d.path().join("uusi.txt"));
        assert!(create_entry(d.path(), "uusi.txt", false).is_err());
        assert!(create_entry(d.path(), "../ulos.txt", false).is_err());
        assert!(create_entry(d.path(), "", false).is_err());
        let k = create_entry(d.path(), "kansio", true).unwrap();
        assert!(k.is_dir());
        let r = rename_entry(&f, "nimetty.txt").unwrap();
        assert!(r.is_file() && !f.exists());
        assert!(rename_entry(&r, "kansio").is_err());
        assert!(rename_entry(&r, "a/b").is_err());
    }
}
