//! GtkSourceView-alaluokat git-tiedoille:
//! - `LiituView` piirtää blame-tekstin himmeänä rivin perään
//! - `DiffRenderer` piirtää muutospalkit rivinumeroiden viereen

use gtk::glib;
use gtk::subclass::prelude::*;
use std::sync::Arc;

use crate::git::{self, LineStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlameMode {
    /// Vain kursorin rivi (oletus)
    #[default]
    Line,
    /// Jokaisen commit-lohkon ensimmäinen rivi
    All,
    Off,
}

impl BlameMode {
    pub fn parse(s: &str) -> BlameMode {
        match s {
            "all" => BlameMode::All,
            "off" => BlameMode::Off,
            _ => BlameMode::Line,
        }
    }
    pub fn next(self) -> BlameMode {
        match self {
            BlameMode::Line => BlameMode::All,
            BlameMode::All => BlameMode::Off,
            BlameMode::Off => BlameMode::Line,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            BlameMode::Line => crate::trs!("Blame: nykyinen rivi", "Blame: current line"),
            BlameMode::All => crate::trs!("Blame: kaikki rivit", "Blame: all lines"),
            BlameMode::Off => crate::trs!("Blame: pois", "Blame: off"),
        }
    }
}

const MAX_SUMMARY: usize = 72;

mod view_imp {
    use super::*;
    use gtk::{gdk, graphene, pango, prelude::*};
    use sourceview5::subclass::prelude::*;
    use std::cell::{Cell, RefCell};

    pub struct LiituView {
        pub blame: RefCell<Option<git::Blame>>,
        pub mode: Cell<BlameMode>,
        pub color: RefCell<gdk::RGBA>,
    }

    impl Default for LiituView {
        fn default() -> Self {
            LiituView {
                blame: RefCell::new(None),
                mode: Cell::new(BlameMode::Line),
                color: RefCell::new(gdk::RGBA::new(0.5, 0.5, 0.5, 1.0)),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LiituView {
        const NAME: &'static str = "LiituView";
        type Type = super::LiituView;
        type ParentType = sourceview5::View;
    }

    impl ObjectImpl for LiituView {}
    impl WidgetImpl for LiituView {}
    impl ViewImpl for LiituView {}

    impl TextViewImpl for LiituView {
        fn snapshot_layer(&self, layer: gtk::TextViewLayer, snapshot: gtk::Snapshot) {
            self.parent_snapshot_layer(layer, snapshot.clone());
            if layer == gtk::TextViewLayer::AboveText {
                self.draw_blame(&snapshot);
            }
        }
    }

    impl LiituView {
        pub(super) fn label_for(&self, blame: &git::Blame, idx: usize, mode: BlameMode) -> Option<String> {
            match blame.get(idx)? {
                Some(c) => {
                    if mode == BlameMode::All && idx > 0 {
                        if let Some(Some(prev)) = blame.get(idx - 1) {
                            if Arc::ptr_eq(prev, c) {
                                return None; // sama commit kuin edellisellä rivillä
                            }
                        }
                    }
                    let mut summary: String = c.summary.chars().take(MAX_SUMMARY).collect();
                    if c.summary.chars().count() > MAX_SUMMARY {
                        summary.push('…');
                    }
                    Some(format!("{}, {} · {}", c.author, git::relative_time(c.time), summary))
                }
                None if mode == BlameMode::Line => Some(crate::tr!("Ei commitoitu", "Not committed")),
                None => None,
            }
        }

        fn draw_blame(&self, snapshot: &gtk::Snapshot) {
            let mode = self.mode.get();
            if mode == BlameMode::Off {
                return;
            }
            let blame = self.blame.borrow();
            let Some(blame) = blame.as_ref() else { return };
            let view = self.obj();
            let buf = view.buffer();
            let lines: Vec<i32> = match mode {
                BlameMode::Line => {
                    // Ei valinnan aikana: teksti häiritsisi
                    if buf.has_selection() {
                        return;
                    }
                    vec![buf.iter_at_mark(&buf.get_insert()).line()]
                }
                _ => {
                    let r = view.visible_rect();
                    let (top, _) = view.line_at_y(r.y());
                    let (bottom, _) = view.line_at_y(r.y() + r.height());
                    (top.line()..=bottom.line()).collect()
                }
            };
            let color = self.color.borrow();
            let attrs = pango::AttrList::new();
            attrs.insert(pango::AttrFloat::new_scale(0.88));
            attrs.insert(pango::AttrInt::new_style(pango::Style::Italic));
            for line in lines {
                let Some(text) = self.label_for(blame, line as usize, mode) else { continue };
                let Some(mut end) = buf.iter_at_line(line) else { continue };
                if !end.ends_line() {
                    end.forward_to_line_end();
                }
                let loc = view.iter_location(&end);
                let layout = view.create_pango_layout(Some(&text));
                layout.set_attributes(Some(&attrs));
                let (_, h) = layout.pixel_size();
                let x = loc.x() + 36;
                let y = loc.y() + (loc.height() - h) / 2;
                snapshot.save();
                snapshot.translate(&graphene::Point::new(x as f32, y as f32));
                snapshot.append_layout(&layout, &color);
                snapshot.restore();
            }
        }
    }
}

glib::wrapper! {
    pub struct LiituView(ObjectSubclass<view_imp::LiituView>)
        @extends sourceview5::View, gtk::TextView, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Scrollable;
}

impl LiituView {
    pub fn new(buffer: &sourceview5::Buffer) -> Self {
        glib::Object::builder().property("buffer", buffer).build()
    }

    pub fn set_blame(&self, blame: Option<git::Blame>) {
        *self.imp().blame.borrow_mut() = blame;
        gtk::prelude::WidgetExt::queue_draw(self);
    }

    pub fn set_blame_mode(&self, mode: BlameMode) {
        self.imp().mode.set(mode);
        gtk::prelude::WidgetExt::queue_draw(self);
    }

    pub fn blame_mode(&self) -> BlameMode {
        self.imp().mode.get()
    }

    pub fn set_blame_color(&self, c: gtk::gdk::RGBA) {
        *self.imp().color.borrow_mut() = c;
    }

    /// Osuuko piste (näkymän koordinaateissa) blame-tekstiin? Palauttaa rivin commitin.
    pub fn blame_hit(&self, x: f64, y: f64) -> Option<std::sync::Arc<git::Commit>> {
        use gtk::prelude::*;
        let imp = self.imp();
        let mode = imp.mode.get();
        if mode == BlameMode::Off {
            return None;
        }
        let (bx, by) = self.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let (it, _) = self.line_at_y(by);
        let line = it.line();
        let buf = self.buffer();
        if mode == BlameMode::Line && (buf.has_selection() || buf.iter_at_mark(&buf.get_insert()).line() != line) {
            return None;
        }
        let blame = imp.blame.borrow();
        let blame = blame.as_ref()?;
        let text = imp.label_for(blame, line as usize, mode)?;
        let commit = blame.get(line as usize)?.clone()?;
        let mut end = buf.iter_at_line(line)?;
        if !end.ends_line() {
            end.forward_to_line_end();
        }
        let loc = self.iter_location(&end);
        let layout = self.create_pango_layout(Some(&text));
        let attrs = gtk::pango::AttrList::new();
        attrs.insert(gtk::pango::AttrFloat::new_scale(0.88));
        attrs.insert(gtk::pango::AttrInt::new_style(gtk::pango::Style::Italic));
        layout.set_attributes(Some(&attrs));
        let (w, _) = layout.pixel_size();
        let x0 = loc.x() + 36;
        (bx >= x0 && bx <= x0 + w).then_some(commit)
    }
}

mod diff_imp {
    use super::*;
    use gtk::{gdk, graphene, prelude::*};
    use sourceview5::subclass::prelude::*;
    use std::cell::RefCell;

    pub struct DiffRenderer {
        pub status: RefCell<Vec<LineStatus>>,
        /// lisätty, muutettu, poistettu
        pub colors: RefCell<[gdk::RGBA; 3]>,
        /// Klikkaus muutospalkkiin: (0-pohjainen rivi, alue renderöijän koordinaateissa)
        pub on_activate: RefCell<Option<Box<dyn Fn(u32, gdk::Rectangle)>>>,
    }

    impl Default for DiffRenderer {
        fn default() -> Self {
            let grey = gdk::RGBA::new(0.5, 0.5, 0.5, 1.0);
            DiffRenderer {
                status: RefCell::new(Vec::new()),
                colors: RefCell::new([grey, grey, grey]),
                on_activate: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DiffRenderer {
        const NAME: &'static str = "LiituDiffRenderer";
        type Type = super::DiffRenderer;
        type ParentType = sourceview5::GutterRenderer;
    }

    impl ObjectImpl for DiffRenderer {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_width_request(7);
        }
    }
    impl WidgetImpl for DiffRenderer {}

    impl GutterRendererImpl for DiffRenderer {
        fn query_activatable(&self, iter: &gtk::TextIter, _area: &gdk::Rectangle) -> bool {
            let status = self.status.borrow().get(iter.line() as usize).copied().unwrap_or_default();
            status != LineStatus::Unchanged
        }

        fn activate(
            &self,
            iter: &gtk::TextIter,
            area: &gdk::Rectangle,
            _button: u32,
            _state: gdk::ModifierType,
            _n_presses: i32,
        ) {
            if let Some(f) = self.on_activate.borrow().as_ref() {
                f(iter.line() as u32, *area);
            }
        }

        fn snapshot_line(&self, snapshot: &gtk::Snapshot, lines: &sourceview5::GutterLines, line: u32) {
            let status = self.status.borrow().get(line as usize).copied().unwrap_or_default();
            if status == LineStatus::Unchanged {
                return;
            }
            let (y, h) = lines.line_yrange(line, sourceview5::GutterRendererAlignmentMode::Cell);
            let colors = self.colors.borrow();
            let (color, rect) = match status {
                LineStatus::Added => (&colors[0], graphene::Rect::new(2.0, y as f32, 3.0, h as f32)),
                LineStatus::Modified => (&colors[1], graphene::Rect::new(2.0, y as f32, 3.0, h as f32)),
                LineStatus::DeletedAbove => {
                    (&colors[2], graphene::Rect::new(0.0, y as f32 - 1.5, 7.0, 3.0))
                }
                LineStatus::Unchanged => return,
            };
            snapshot.append_color(color, &rect);
        }
    }
}

glib::wrapper! {
    pub struct DiffRenderer(ObjectSubclass<diff_imp::DiffRenderer>)
        @extends sourceview5::GutterRenderer, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl DiffRenderer {
    pub fn new(colors: [gtk::gdk::RGBA; 3]) -> Self {
        let r: Self = glib::Object::new();
        *r.imp().colors.borrow_mut() = colors;
        r
    }

    pub fn connect_activate_line(&self, f: impl Fn(u32, gtk::gdk::Rectangle) + 'static) {
        *self.imp().on_activate.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_colors(&self, colors: [gtk::gdk::RGBA; 3]) {
        *self.imp().colors.borrow_mut() = colors;
        gtk::prelude::WidgetExt::queue_draw(self);
    }

    pub fn set_status(&self, status: Vec<LineStatus>) {
        *self.imp().status.borrow_mut() = status;
        gtk::prelude::WidgetExt::queue_draw(self);
    }
}
