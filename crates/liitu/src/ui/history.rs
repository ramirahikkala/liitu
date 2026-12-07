//! Sivupalkin alaosa: avoimet pull requestit ja commit-historia graafina.

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use super::theme::Palette;
use crate::git::{self, LogCommit};
use crate::graph::{self, GraphRow};
use crate::prs::{self, Pr};

const LOG_LIMIT: usize = 400;
const LANE_W: f64 = 11.0;
const ROW_H: i32 = 24;
const PR_REFRESH: Duration = Duration::from_secs(180);

struct State {
    root: PathBuf,
    lane_colors: Vec<gdk::RGBA>,
    panel: gdk::RGBA,
    history_list: gtk::ListBox,
    history_title: gtk::Label,
    pr_list: gtk::ListBox,
    pr_title: gtk::Label,
    pr_status: gtk::Label,
    pr_section: gtk::Box,
    /// Viimeksi näytetyn historian tunniste (commitit + refit), turhan uudelleenpiirron välttämiseksi
    log_key: RefCell<String>,
    log_loading: Cell<bool>,
    pr_loading: Cell<bool>,
    on_commit: Box<dyn Fn(PathBuf, String, String, bool)>,
}

pub struct History {
    pub widget: gtk::Widget,
    state: Rc<State>,
}

fn section_header(title: &gtk::Label, extra: Option<&gtk::Widget>) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    b.add_css_class("liitu-section-header");
    title.set_hexpand(true);
    b.append(title);
    if let Some(e) = extra {
        b.append(e);
    }
    b
}

/// `on_commit(repo, hash, otsikko, pysyvä)`: valinta → esikatselu (fokus jää listaan),
/// Enter/tuplaklikkaus → pysyvä välilehti.
pub fn build(root: &Path, palette: &'static Palette, on_commit: impl Fn(PathBuf, String, String, bool) + 'static) -> History {
    let parse = |s: &str| gdk::RGBA::parse(s).unwrap_or(gdk::RGBA::WHITE);
    let lane_colors = [palette.accent, palette.function, palette.keyword, palette.string, palette.type_, palette.constant, palette.special]
        .iter()
        .map(|c| parse(c))
        .collect();

    // Pull requestit
    let pr_title = gtk::Label::builder().label(crate::tr!("PULL REQUESTIT", "PULL REQUESTS")).xalign(0.0).css_classes(["liitu-tree-title"]).build();
    let refresh = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(crate::tr!("Päivitä pull requestit", "Refresh pull requests"))
        .css_classes(["flat", "liitu-section-button"])
        .build();
    let pr_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .activate_on_single_click(true)
        .css_classes(["liitu-changes", "liitu-prs"])
        .build();
    let pr_status = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .selectable(true)
        .css_classes(["liitu-section-status"])
        .label(crate::tr!("Haetaan…", "Loading…"))
        .build();
    let pr_scroller = gtk::ScrolledWindow::builder()
        .child(&pr_list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(200)
        .build();
    let pr_section = gtk::Box::new(gtk::Orientation::Vertical, 0);
    pr_section.add_css_class("liitu-changes-section");
    pr_section.append(&section_header(&pr_title, Some(refresh.upcast_ref())));
    pr_section.append(&pr_status);
    pr_section.append(&pr_scroller);

    // Historia
    let history_title = gtk::Label::builder().label(crate::tr!("HISTORIA", "HISTORY")).xalign(0.0).css_classes(["liitu-tree-title"]).build();
    let history_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .activate_on_single_click(false)
        .css_classes(["liitu-history"])
        .build();
    let history_scroller = gtk::ScrolledWindow::builder()
        .child(&history_list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    vbox.add_css_class("liitu-sidebar");
    vbox.add_css_class("liitu-history-panel");
    vbox.append(&pr_section);
    vbox.append(&section_header(&history_title, None));
    vbox.append(&history_scroller);

    let state = Rc::new(State {
        root: git::repo_root_of_dir(root).unwrap_or_else(|| root.to_path_buf()),
        lane_colors,
        panel: parse(palette.panel),
        history_list: history_list.clone(),
        history_title,
        pr_list: pr_list.clone(),
        pr_title,
        pr_status,
        pr_section,
        log_key: RefCell::new(String::new()),
        log_loading: Cell::new(false),
        pr_loading: Cell::new(false),
        on_commit: Box::new(on_commit),
    });

    let s = state.clone();
    let commit_of = |row: &gtk::ListBoxRow| {
        let hash = row.widget_name().to_string();
        let summary = row.tooltip_text().map(|t| t.lines().next().unwrap_or("").to_string()).unwrap_or_default();
        (hash, summary)
    };
    history_list.connect_row_activated(move |_, row| {
        let (hash, summary) = commit_of(row);
        (s.on_commit)(s.root.clone(), hash, summary, true);
    });
    let s = state.clone();
    history_list.connect_row_selected(move |_, row| {
        if let Some(row) = row {
            let (hash, summary) = commit_of(row);
            (s.on_commit)(s.root.clone(), hash, summary, false);
        }
    });
    pr_list.connect_row_activated(|list, row| {
        let url = row.widget_name().to_string();
        if url.starts_with("https://") {
            let win = list.root().and_downcast::<gtk::Window>();
            gtk::UriLauncher::new(&url).launch(win.as_ref(), gio::Cancellable::NONE, |_| {});
        }
    });
    let weak = Rc::downgrade(&state);
    refresh.connect_clicked(move |_| {
        if let Some(s) = weak.upgrade() {
            refresh_prs(&s);
        }
    });
    let weak = Rc::downgrade(&state);
    glib::timeout_add_local(PR_REFRESH, move || match weak.upgrade() {
        Some(s) => {
            if s.pr_section.is_mapped() {
                refresh_prs(&s);
            }
            glib::ControlFlow::Continue
        }
        None => glib::ControlFlow::Break,
    });

    let h = History { widget: vbox.upcast(), state };
    h.refresh();
    refresh_prs(&h.state);
    h
}

impl History {
    /// Lukee historian uudelleen (halpa; piirretään vain, jos jokin muuttui).
    pub fn refresh(&self) {
        let s = self.state.clone();
        if s.log_loading.replace(true) {
            return;
        }
        let root = s.root.clone();
        glib::spawn_future_local(async move {
            let res = gio::spawn_blocking(move || git::log(&root, LOG_LIMIT)).await;
            s.log_loading.set(false);
            match res {
                Ok(Ok(commits)) => set_log(&s, commits),
                Ok(Err(e)) => s.history_title.set_tooltip_text(Some(&e)),
                Err(_) => {}
            }
        });
    }
}

fn set_log(s: &State, commits: Vec<LogCommit>) {
    let key: String = commits.iter().map(|c| format!("{}{}", &c.hash[..10], c.refs.join(","))).collect();
    if *s.log_key.borrow() == key {
        return;
    }
    *s.log_key.borrow_mut() = key;
    let (rows, width) = graph::layout(&commits);
    while let Some(c) = s.history_list.first_child() {
        s.history_list.remove(&c);
    }
    let colors = Rc::new((s.lane_colors.clone(), s.panel));
    for (c, g) in commits.iter().zip(rows) {
        s.history_list.append(&history_row(c, g, width, colors.clone()));
    }
}

fn history_row(c: &LogCommit, g: GraphRow, width: usize, colors: Rc<(Vec<gdk::RGBA>, gdk::RGBA)>) -> gtk::ListBoxRow {
    let area = gtk::DrawingArea::builder()
        .content_width((width as f64 * LANE_W + 6.0) as i32)
        .content_height(ROW_H)
        .build();
    let is_head = c.refs.iter().any(|r| r == "HEAD" || r.starts_with("HEAD ->"));
    area.set_draw_func(move |_, cr, _w, h| draw_graph(cr, &g, h as f64, &colors.0, &colors.1, is_head));

    let b = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    b.append(&area);
    for r in &c.refs {
        let (text, class) = if let Some(t) = r.strip_prefix("tag: ") {
            (t.to_string(), "liitu-ref-tag")
        } else if let Some(t) = r.strip_prefix("HEAD -> ") {
            (t.to_string(), "liitu-ref-head")
        } else if r == "HEAD" {
            ("HEAD".to_string(), "liitu-ref-head")
        } else if r.contains('/') {
            (r.to_string(), "liitu-ref-remote")
        } else {
            (r.to_string(), "liitu-ref-branch")
        };
        // Etähaara, joka osoittaa samaan kuin paikallinen: näytetään lyhyesti
        b.append(
            &gtk::Label::builder()
                .label(&text)
                .css_classes(["liitu-ref", class])
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(14)
                .valign(gtk::Align::Center)
                .build(),
        );
    }
    let summary = gtk::Label::builder()
        .label(&c.summary)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["liitu-commit-summary"])
        .build();
    let time = gtk::Label::builder()
        .label(short_time(c.time))
        .css_classes(["liitu-commit-time"])
        .build();
    b.append(&summary);
    b.append(&time);

    let row = gtk::ListBoxRow::builder().child(&b).build();
    row.set_widget_name(&c.hash);
    row.set_tooltip_text(Some(&format!(
        "{}\n{} · {} · {}{}",
        c.summary,
        &c.hash[..8],
        c.author,
        git::relative_time(c.time),
        if c.refs.is_empty() { String::new() } else { format!("\n{}", c.refs.join(", ")) }
    )));
    row
}

fn lane_x(lane: usize) -> f64 {
    4.0 + LANE_W * lane as f64 + LANE_W / 2.0
}

fn draw_graph(cr: &gtk::cairo::Context, g: &GraphRow, h: f64, colors: &[gdk::RGBA], panel: &gdk::RGBA, head: bool) {
    let mid = h / 2.0;
    cr.set_line_width(1.6);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    let color = |lane: usize| &colors[lane % colors.len()];
    let seg = |from: usize, to: usize, y0: f64, y1: f64, color_lane: usize| {
        let (x0, x1) = (lane_x(from), lane_x(to));
        let c = color(color_lane);
        cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, 0.9);
        cr.move_to(x0, y0);
        if x0 == x1 {
            cr.line_to(x1, y1);
        } else {
            let ym = (y0 + y1) / 2.0;
            cr.curve_to(x0, ym, x1, ym, x1, y1);
        }
        cr.stroke().ok();
    };
    // Värisääntö: viiva saa sen kaistan värin, joka on "sivuhaara" (ei solmun kaista)
    for &(a, b) in &g.top {
        seg(a, b, 0.0, mid, a);
    }
    for &(a, b) in &g.bottom {
        seg(a, b, mid, h, if a == g.node { b } else { a });
    }
    let c = color(g.node);
    let x = lane_x(g.node);
    let r = if head { 4.5 } else { 3.6 };
    cr.arc(x, mid, r, 0.0, std::f64::consts::TAU);
    if g.merge {
        cr.set_source_rgb(panel.red() as f64, panel.green() as f64, panel.blue() as f64);
        cr.fill_preserve().ok();
        cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, 1.0);
        cr.set_line_width(1.8);
        cr.stroke().ok();
    } else {
        cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, 1.0);
        cr.fill().ok();
    }
}

fn refresh_prs(s: &Rc<State>) {
    if s.pr_loading.replace(true) {
        return;
    }
    s.pr_title.set_tooltip_text(Some(crate::tr!("Haetaan…", "Loading…").as_str()));
    let root = s.root.clone();
    let weak = Rc::downgrade(s);
    glib::spawn_future_local(async move {
        let res = gio::spawn_blocking(move || prs::fetch(&root)).await;
        let Some(s) = weak.upgrade() else { return };
        s.pr_loading.set(false);
        let res = res.unwrap_or_else(|_| Err(crate::tr!("haku kaatui", "fetch crashed")));
        set_prs(&s, res);
    });
}

fn set_prs(s: &State, res: Result<(prs::Provider, Vec<Pr>), String>) {
    while let Some(c) = s.pr_list.first_child() {
        s.pr_list.remove(&c);
    }
    match res {
        Err(e) => {
            // Ei remotea / tuntematon palvelu: osio pois näkyvistä; pääsyongelma: ohje näkyviin
            let hide = e == crate::tr!("Repolla ei ole remotea", "The repository has no remote")
                || e.starts_with(crate::trs!("Tuntematon palvelu", "Unknown service"));
            s.pr_section.set_visible(!hide);
            s.pr_title.set_label(crate::trs!("PULL REQUESTIT", "PULL REQUESTS"));
            s.pr_status.set_label(&e);
            s.pr_status.set_visible(true);
            s.pr_title.set_tooltip_text(Some(&e));
        }
        Ok((provider, list)) => {
            s.pr_section.set_visible(true);
            s.pr_title.set_label(&crate::tr!("PULL REQUESTIT · {}", "PULL REQUESTS · {}", list.len()));
            s.pr_title.set_tooltip_text(Some(provider.name()));
            s.pr_status.set_label(crate::trs!("Ei avoimia pull requesteja", "No open pull requests"));
            s.pr_status.set_visible(list.is_empty());
            for pr in list {
                s.pr_list.append(&pr_row(&pr));
            }
        }
    }
}

fn pr_row(pr: &Pr) -> gtk::ListBoxRow {
    let num = gtk::Label::builder().label(format!("#{}", pr.number)).css_classes(["liitu-pr-number"]).build();
    let title = gtk::Label::builder()
        .label(&pr.title)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&num);
    top.append(&title);
    if pr.draft {
        top.append(&gtk::Label::builder().label(crate::tr!("luonnos", "draft")).css_classes(["liitu-ref", "liitu-ref-remote"]).build());
    }
    let meta = gtk::Label::builder()
        .label(format!("{} · {}", pr.branch, pr.author))
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["liitu-commit-time"])
        .build();
    let b = gtk::Box::new(gtk::Orientation::Vertical, 1);
    b.append(&top);
    b.append(&meta);
    let row = gtk::ListBoxRow::builder().child(&b).build();
    row.set_widget_name(&pr.url);
    row.set_tooltip_text(Some(&crate::tr!("{}\n{}\nKlikkaa avataksesi selaimessa", "{}\n{}\nClick to open in browser", pr.title, pr.url)));
    row
}

/// Lyhyt aika kapeaan sarakkeeseen: "5 min", "3 h", "4 pv", "2 kk", "3 v".
fn short_time(t: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(t);
    let d = (now - t).max(0);
    match d {
        0..60 => crate::tr!("nyt", "now"),
        60..3600 => format!("{} min", d / 60),
        3600..86400 => format!("{} h", d / 3600),
        86400..2_592_000 => crate::tr!("{} pv", "{} d", d / 86400),
        2_592_000..31_536_000 => crate::tr!("{} kk", "{} mo", d / 2_592_000),
        _ => crate::tr!("{} v", "{} y", d / 31_536_000),
    }
}
