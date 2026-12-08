//! Natiivi markdown-esikatselu: pulldown-cmark → GtkTextBuffer-tagit.
//! Ei selainmoottoria, joten esikatselu aukeaa heti.

use gtk::pango;
use gtk::prelude::*;
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const INDENT_LEVELS: usize = 8;
/// Kuvat skaalataan enintään tämän levyisiksi (pikseleinä).
const MAX_IMAGE_WIDTH: i32 = 640;

thread_local! {
    /// Kuvat välimuistissa: esikatselu piirretään uudelleen jokaisen muokkauksen jälkeen.
    static IMAGES: RefCell<HashMap<(PathBuf, std::time::SystemTime), gtk::gdk::Texture>> = RefCell::new(HashMap::new());
}

/// Paikallinen kuva tekstuuriksi (skaalattuna). Verkko-osoitteita ei haeta.
fn load_image(base: Option<&Path>, url: &str) -> Option<gtk::gdk::Texture> {
    if url.contains("://") || url.starts_with("data:") {
        return None;
    }
    let url = url.split(['#', '?']).next().unwrap_or(url);
    let p = Path::new(url);
    let path = if p.is_absolute() { p.to_path_buf() } else { base?.join(p) };
    let mtime = std::fs::metadata(&path).ok()?.modified().ok()?;
    let key = (path.clone(), mtime);
    if let Some(t) = IMAGES.with(|c| c.borrow().get(&key).cloned()) {
        return Some(t);
    }
    let (_, w, _) = gtk::gdk_pixbuf::Pixbuf::file_info(&path)?;
    let pixbuf = if w > MAX_IMAGE_WIDTH {
        gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&path, MAX_IMAGE_WIDTH, -1, true).ok()?
    } else {
        gtk::gdk_pixbuf::Pixbuf::from_file(&path).ok()?
    };
    #[allow(deprecated)]
    let tex = gtk::gdk::Texture::for_pixbuf(&pixbuf);
    IMAGES.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 64 {
            c.clear();
        }
        c.insert(key, tex.clone());
    });
    Some(tex)
}

pub fn setup_tags(buf: &gtk::TextBuffer) {
    let table = buf.tag_table();
    let add = |tag: gtk::TextTag| {
        table.add(&tag);
    };
    let heading = |name: &str, scale: f64| {
        gtk::TextTag::builder()
            .name(name)
            .scale(scale)
            .weight(750)
            .pixels_above_lines(10)
            .pixels_below_lines(4)
            .build()
    };
    add(heading("h1", 1.9));
    add(heading("h2", 1.5));
    add(heading("h3", 1.25));
    add(heading("h4", 1.1));
    add(heading("h5", 1.0));
    add(heading("h6", 1.0));
    add(gtk::TextTag::builder().name("em").style(pango::Style::Italic).build());
    add(gtk::TextTag::builder().name("strong").weight(700).build());
    add(gtk::TextTag::builder().name("strike").strikethrough(true).build());
    add(gtk::TextTag::builder()
        .name("code")
        .family("monospace")
        .background("rgba(127,127,127,0.18)")
        .build());
    add(gtk::TextTag::builder()
        .name("codeblock")
        .family("monospace")
        .paragraph_background("rgba(127,127,127,0.13)")
        .left_margin(36)
        .wrap_mode(gtk::WrapMode::None)
        .build());
    add(gtk::TextTag::builder()
        .name("quote")
        .left_margin(44)
        .style(pango::Style::Italic)
        .foreground("#8a8a8a")
        .build());
    add(gtk::TextTag::builder()
        .name("link")
        .foreground("#3584e4")
        .underline(pango::Underline::Single)
        .build());
    add(gtk::TextTag::builder().name("table").family("monospace").build());
    add(gtk::TextTag::builder()
        .name("rule")
        .foreground("#8a8a8a")
        .justification(gtk::Justification::Center)
        .build());
    for i in 1..=INDENT_LEVELS {
        add(gtk::TextTag::builder()
            .name(format!("indent{i}"))
            .left_margin(24 + 22 * i as i32)
            .build());
    }
}

struct Renderer<'a> {
    buf: &'a gtk::TextBuffer,
    tags: Vec<String>,
    lists: Vec<Option<u64>>,
    table: Option<Vec<Vec<String>>>,
    /// Kuva näytettiin: sen vaihtoehtoinen teksti ohitetaan
    in_image: bool,
}

impl Renderer<'_> {
    fn insert(&self, text: &str, extra: &[&str]) {
        let mut end = self.buf.end_iter();
        let names: Vec<&str> =
            self.tags.iter().map(String::as_str).chain(extra.iter().copied()).collect();
        self.buf.insert_with_tags_by_name(&mut end, text, &names);
    }

    /// Varmistaa, että puskuri päättyy vähintään `n` rivinvaihtoon (paitsi alussa).
    fn ensure_newlines(&self, n: i32) {
        let end = self.buf.end_iter();
        if end.offset() == 0 {
            return;
        }
        let mut start = end;
        start.backward_chars(n);
        let tail = self.buf.text(&start, &end, false);
        let have = tail.chars().rev().take_while(|&c| c == '\n').count() as i32;
        if have < n {
            let mut end = self.buf.end_iter();
            self.buf.insert(&mut end, &"\n".repeat((n - have) as usize));
        }
    }

    fn block_gap(&self) -> i32 {
        if self.lists.is_empty() { 2 } else { 1 }
    }

    fn cell_text(&mut self, text: &str) -> bool {
        if let Some(cell) = self.table.as_mut().and_then(|t| t.last_mut()).and_then(|r| r.last_mut()) {
            cell.push_str(text);
            true
        } else {
            false
        }
    }

    fn flush_table(&mut self) {
        let Some(rows) = self.table.take() else { return };
        let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut widths = vec![0usize; cols];
        for row in &rows {
            for (i, c) in row.iter().enumerate() {
                widths[i] = widths[i].max(c.chars().count());
            }
        }
        let mut out = String::new();
        for (ri, row) in rows.iter().enumerate() {
            let cells: Vec<String> = (0..cols)
                .map(|i| {
                    let c = row.get(i).map(String::as_str).unwrap_or("");
                    format!("{c}{}", " ".repeat(widths[i] - c.chars().count()))
                })
                .collect();
            out.push_str(cells.join(" │ ").trim_end());
            out.push('\n');
            if ri == 0 {
                let sep: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();
                out.push_str(&sep.join("─┼─"));
                out.push('\n');
            }
        }
        self.insert(&out, &["table"]);
        self.ensure_newlines(2);
    }
}

/// Lähderivi → esikatselun merkkipaikka (vierityksen synkronointiin), nousevassa järjestyksessä.
pub type LineMap = Vec<(u32, i32)>;

/// Piirtää markdownin puskuriin. `base`: hakemisto, josta suhteelliset kuvapolut haetaan.
pub fn render(src: &str, buf: &gtk::TextBuffer, base: Option<&Path>) -> LineMap {
    buf.set_text("");
    let mut r = Renderer { buf, tags: Vec::new(), lists: Vec::new(), table: None, in_image: false };
    let mut map: LineMap = Vec::new();
    // Rivien alkukohdat tavuina: tapahtuman tavusijainti → rivinumero
    let line_starts: Vec<usize> = std::iter::once(0).chain(src.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for (ev, range) in Parser::new_ext(src, opts).into_offset_iter() {
        if let Event::Start(Tag::Paragraph | Tag::Heading { .. } | Tag::CodeBlock(_) | Tag::Item | Tag::Table(_) | Tag::BlockQuote(_)) = &ev {
            let line = line_starts.partition_point(|&s| s <= range.start) as u32; // 1-pohjainen
            if map.last().is_none_or(|&(l, _)| l < line) {
                map.push((line, -1)); // merkkipaikka täytetään, kun lohkon teksti alkaa
            }
        }
        if let Some(last) = map.last_mut() {
            if last.1 < 0 && matches!(ev, Event::Text(_) | Event::Code(_) | Event::Start(Tag::Image { .. })) {
                last.1 = buf.end_iter().offset();
            }
        }
        if r.in_image && matches!(ev, Event::Text(_) | Event::Code(_)) {
            continue;
        }
        match ev {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    r.ensure_newlines(2);
                    let n = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    };
                    r.tags.push(format!("h{n}"));
                }
                Tag::BlockQuote(_) => {
                    r.ensure_newlines(r.block_gap());
                    r.tags.push("quote".into());
                }
                Tag::CodeBlock(_) => {
                    r.ensure_newlines(r.block_gap());
                    r.tags.push("codeblock".into());
                }
                Tag::List(start) => {
                    r.ensure_newlines(if r.lists.is_empty() { 2 } else { 1 });
                    r.lists.push(start);
                }
                Tag::Item => {
                    r.ensure_newlines(1);
                    let depth = r.lists.len().clamp(1, INDENT_LEVELS);
                    r.tags.push(format!("indent{depth}"));
                    let bullet = match r.lists.last_mut() {
                        Some(Some(n)) => {
                            let b = format!("{n}. ");
                            *n += 1;
                            b
                        }
                        _ => "• ".to_string(),
                    };
                    r.insert(&bullet, &[]);
                }
                Tag::Emphasis => r.tags.push("em".into()),
                Tag::Strong => r.tags.push("strong".into()),
                Tag::Strikethrough => r.tags.push("strike".into()),
                Tag::Link { .. } => r.tags.push("link".into()),
                Tag::Image { dest_url, .. } => match load_image(base, &dest_url) {
                    Some(tex) => {
                        r.ensure_newlines(1);
                        let mut end = buf.end_iter();
                        buf.insert_paintable(&mut end, &tex);
                        r.in_image = true;
                    }
                    None => r.insert(crate::trs!("[kuva: ", "[image: "), &["em"]),
                },
                Tag::Table(_) => {
                    r.ensure_newlines(2);
                    r.table = Some(Vec::new());
                }
                Tag::TableHead | Tag::TableRow => {
                    if let Some(t) = r.table.as_mut() {
                        t.push(Vec::new());
                    }
                }
                Tag::TableCell => {
                    if let Some(row) = r.table.as_mut().and_then(|t| t.last_mut()) {
                        row.push(String::new());
                    }
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => r.ensure_newlines(r.block_gap()),
                TagEnd::Heading(_) => {
                    r.tags.pop();
                    r.ensure_newlines(2);
                }
                TagEnd::BlockQuote(_) | TagEnd::CodeBlock => {
                    r.tags.pop();
                    r.ensure_newlines(r.block_gap());
                }
                TagEnd::List(_) => {
                    r.lists.pop();
                    r.ensure_newlines(r.block_gap());
                }
                TagEnd::Item => {
                    r.tags.pop();
                    r.ensure_newlines(1);
                }
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link => {
                    r.tags.pop();
                }
                TagEnd::Image if r.in_image => r.in_image = false,
                TagEnd::Image => r.insert("]", &["em"]),
                TagEnd::Table => r.flush_table(),
                _ => {}
            },
            Event::Text(t) => {
                if !r.cell_text(&t) {
                    r.insert(&t, &[]);
                }
            }
            Event::Code(t) => {
                if !r.cell_text(&t) {
                    r.insert(&t, &["code"]);
                }
            }
            Event::Html(t) | Event::InlineHtml(t) | Event::InlineMath(t) | Event::DisplayMath(t) => {
                r.insert(&t, &["code"])
            }
            Event::SoftBreak => {
                if !r.cell_text(" ") {
                    r.insert(" ", &[]);
                }
            }
            Event::HardBreak => r.insert("\n", &[]),
            Event::Rule => {
                r.ensure_newlines(2);
                r.insert("────────────────────────────────", &["rule"]);
                r.ensure_newlines(2);
            }
            Event::TaskListMarker(done) => r.insert(if done { "☑ " } else { "☐ " }, &[]),
            Event::FootnoteReference(n) => r.insert(&format!("[{n}]"), &[]),
        }
    }
    // Poista loppurivinvaihdot.
    let mut end = buf.end_iter();
    let mut start = end;
    while start.backward_char() && start.char() == '\n' {}
    if start.char() != '\n' {
        start.forward_char();
    }
    if start.offset() < end.offset() {
        buf.delete(&mut start, &mut end);
    }
    let last = buf.end_iter().offset();
    map.retain(|&(_, o)| o >= 0);
    for e in &mut map {
        e.1 = e.1.min(last);
    }
    map
}

/// Lähderiviä vastaava merkkipaikka esikatselussa (interpoloiden lohkojen välillä).
pub fn offset_for_line(map: &LineMap, line: f64) -> Option<f64> {
    let i = map.partition_point(|&(l, _)| (l as f64) <= line);
    if i == 0 {
        return map.first().map(|_| 0.0);
    }
    let (l0, o0) = map[i - 1];
    match map.get(i) {
        Some(&(l1, o1)) if l1 > l0 => Some(o0 as f64 + (o1 - o0) as f64 * (line - l0 as f64) / (l1 - l0) as f64),
        _ => Some(o0 as f64),
    }
}
