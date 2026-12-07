//! Natiivi markdown-esikatselu: pulldown-cmark → GtkTextBuffer-tagit.
//! Ei selainmoottoria, joten esikatselu aukeaa heti.

use gtk::pango;
use gtk::prelude::*;
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

const INDENT_LEVELS: usize = 8;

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

pub fn render(src: &str, buf: &gtk::TextBuffer) {
    buf.set_text("");
    let mut r = Renderer { buf, tags: Vec::new(), lists: Vec::new(), table: None };
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for ev in Parser::new_ext(src, opts) {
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
                Tag::Image { .. } => r.insert(crate::trs!("[kuva: ", "[image: "), &["em"]),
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
}
