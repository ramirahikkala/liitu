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
        if *self.shown_changes.borrow() == new {
            return; // ei muutoksia: valinta ja fokus säilyvät
        }
        *self.shown_changes.borrow_mut() = new;
        let selected = self.changes_list.selected_row().map(|r| r.widget_name().to_string());
        let had_focus = self.changes_list.focus_child().is_some();
        while let Some(child) = self.changes_list.first_child() {
            self.changes_list.remove(&child);
        }
        self.changes_section.set_visible(!shown.is_empty());
        self.changes_title.set_text(&crate::tr!("MUUTOKSET  {}", "CHANGES  {}", shown.len()));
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
}

impl Sidebar {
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
    factory.connect_setup(|_, item| {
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
        item.set_child(Some(&expander));
    });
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
    selection.connect_selected_item_notify(move |sel| {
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
    let sidebar = Sidebar { widget: vbox.upcast(), state, list };
    sidebar.refresh();
    sidebar
}
