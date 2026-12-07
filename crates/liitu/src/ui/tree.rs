//! Tiedostopuu: GtkTreeListModel + GtkDirectoryList. Kansioiden sisältö
//! luetaan vasta, kun ne avataan, joten iso kansio aukeaa heti.

use gtk::prelude::*;
use gtk::gio;
use std::path::{Path, PathBuf};
use std::rc::Rc;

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

pub fn build(root: &Path, on_open: Rc<dyn Fn(PathBuf)>) -> gtk::Widget {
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
        let label = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        let expander = gtk::TreeExpander::new();
        expander.set_child(Some(&label));
        expander.set_indent_for_icon(true);
        item.set_child(Some(&expander));
    });
    factory.connect_bind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let Some(row) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
        let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
        let Some(info) = row.item().and_downcast::<gio::FileInfo>() else { return };
        expander.set_list_row(Some(&row));
        if let Some(label) = expander.child().and_downcast::<gtk::Label>() {
            let is_dir = info.file_type() == gio::FileType::Directory;
            let name = info.display_name();
            label.set_text(&if is_dir { format!("{name}/") } else { name.to_string() });
        }
    });

    let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
    list.add_css_class("navigation-sidebar");
    list.connect_activate(move |_, pos| {
        let Some(row) = selection.item(pos).and_downcast::<gtk::TreeListRow>() else { return };
        let Some(info) = row.item().and_downcast::<gio::FileInfo>() else { return };
        if info.file_type() == gio::FileType::Directory {
            row.set_expanded(!row.is_expanded());
        } else if let Some(path) = info_file(&info).and_then(|f| f.path()) {
            on_open(path);
        }
    });

    let title = gtk::Label::builder()
        .label(
            root.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| root.display().to_string()),
        )
        .xalign(0.0)
        .tooltip_text(root.display().to_string())
        .css_classes(["liitu-tree-title"])
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .child(&list)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    vbox.append(&title);
    vbox.append(&scroller);
    vbox.upcast()
}
