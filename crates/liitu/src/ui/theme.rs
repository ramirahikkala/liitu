//! Visuaalinen ilme: "Liitutaulu" (tumma) ja "Paperi" (vaalea).
//!
//! Yksi paletti määrää sekä GtkSourceView-värimaailman että GTK-CSS:n, joten
//! editori, välilehdet, puu ja tilarivi ovat aina samaa sävyä.

use gtk::gdk;
use std::path::PathBuf;

pub struct Palette {
    pub id: &'static str,
    pub name: &'static str,
    pub dark: bool,
    pub bg: &'static str,
    pub panel: &'static str,
    pub raised: &'static str,
    pub border: &'static str,
    pub current_line: &'static str,
    pub selection: &'static str,
    pub fg: &'static str,
    pub dim: &'static str,
    pub faint: &'static str,
    pub accent: &'static str,
    pub keyword: &'static str,
    pub string: &'static str,
    pub function: &'static str,
    pub type_: &'static str,
    pub constant: &'static str,
    pub number: &'static str,
    pub special: &'static str,
    pub comment: &'static str,
    pub error: &'static str,
    pub git_added: &'static str,
    pub git_modified: &'static str,
    pub git_deleted: &'static str,
}

/// Tumma: liuskekiven vihertävä taulu, liidunvalkoinen teksti, pastelliliidut.
pub const LIITUTAULU: Palette = Palette {
    id: "liitu-taulu",
    name: "Liitutaulu",
    dark: true,
    bg: "#1d2321",
    panel: "#171c1a",
    raised: "#252d2a",
    border: "#2b3431",
    current_line: "#222a27",
    selection: "#34433e",
    fg: "#e3e1d8",
    dim: "#8b9590",
    faint: "#55615c",
    accent: "#f0d27a",
    keyword: "#eba3b6",
    string: "#a9d4a0",
    function: "#95c3e6",
    type_: "#c5b1e6",
    constant: "#eab58c",
    number: "#f0d27a",
    special: "#8fd3cd",
    comment: "#748079",
    error: "#e58585",
    git_added: "#86c28a",
    git_modified: "#d9b95e",
    git_deleted: "#e07a7a",
};

/// Vaalea: kermanvalkoinen paperi, grafiitti ja musteen sävyt.
pub const PAPERI: Palette = Palette {
    id: "liitu-paperi",
    name: "Paperi",
    dark: false,
    bg: "#f8f6f0",
    panel: "#efece4",
    raised: "#ffffff",
    border: "#ddd8cc",
    current_line: "#f1ede3",
    selection: "#d9e4dc",
    fg: "#2a2e2c",
    dim: "#7d827e",
    faint: "#b2b5ae",
    accent: "#2f7d6d",
    keyword: "#a8386a",
    string: "#3f7d3a",
    function: "#2e66a3",
    type_: "#7350a8",
    constant: "#b05f1e",
    number: "#9a6b00",
    special: "#227b78",
    comment: "#8c918c",
    error: "#c03b3b",
    git_added: "#4c9a52",
    git_modified: "#c69a1c",
    git_deleted: "#cc4b4b",
};

/// Sekoittaa kaksi #rrggbb-väriä: t = 0 → a, t = 1 → b.
fn mix(a: &str, b: &str, t: f32) -> String {
    let p = |h: &str, i: usize| u8::from_str_radix(&h[1 + 2 * i..3 + 2 * i], 16).unwrap_or(0) as f32;
    let c: Vec<u8> = (0..3).map(|i| (p(a, i) * (1.0 - t) + p(b, i) * t).round() as u8).collect();
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

pub fn rgba(hex: &str) -> gdk::RGBA {
    gdk::RGBA::parse(hex).unwrap_or(gdk::RGBA::BLACK)
}

impl Palette {
    pub fn scheme_xml(&self) -> String {
        let p = self;
        format!(
            r##"<?xml version="1.0" encoding="UTF-8"?>
<style-scheme id="{id}" name="{name}" version="1.0">
  <author>liitu</author>
  <description>liitu: {name}</description>
  <style name="text" foreground="{fg}" background="{bg}"/>
  <style name="selection" background="{selection}"/>
  <style name="selection-unfocused" background="{selection}"/>
  <style name="cursor" foreground="{accent}"/>
  <style name="current-line" background="{current_line}"/>
  <style name="current-line-number" foreground="{fg}" background="{current_line}"/>
  <style name="line-numbers" foreground="{faint}" background="{bg}"/>
  <style name="right-margin" foreground="{border}" background="{panel}"/>
  <style name="draw-spaces" foreground="{faint}"/>
  <style name="background-pattern" background="{panel}"/>
  <style name="bracket-match" foreground="{accent}" bold="true"/>
  <style name="bracket-mismatch" foreground="{error}" underline="error"/>
  <style name="search-match" background="{accent}" foreground="{bg}"/>
  <style name="map-overlay" background="{selection}"/>
  <style name="snippet-focus" background="{selection}"/>

  <style name="def:comment" foreground="{comment}" italic="true"/>
  <style name="def:shebang" foreground="{comment}" bold="true"/>
  <style name="def:doc-comment-element" foreground="{dim}" italic="true"/>
  <style name="def:constant" foreground="{constant}"/>
  <style name="def:special-constant" foreground="{constant}"/>
  <style name="def:boolean" foreground="{constant}"/>
  <style name="def:string" foreground="{string}"/>
  <style name="def:character" foreground="{string}"/>
  <style name="def:special-char" foreground="{special}"/>
  <style name="def:number" foreground="{number}"/>
  <style name="def:floating-point" foreground="{number}"/>
  <style name="def:decimal" foreground="{number}"/>
  <style name="def:base-n-integer" foreground="{number}"/>
  <style name="def:identifier" foreground="{fg}"/>
  <style name="def:function" foreground="{function}"/>
  <style name="def:builtin" foreground="{special}"/>
  <style name="def:statement" foreground="{keyword}"/>
  <style name="def:keyword" foreground="{keyword}"/>
  <style name="def:type" foreground="{type_}"/>
  <style name="def:preprocessor" foreground="{special}"/>
  <style name="def:operator" foreground="{dim}"/>
  <style name="def:error" foreground="{error}" underline="error"/>
  <style name="def:warning" foreground="{accent}"/>
  <style name="def:note" foreground="{accent}" bold="true"/>
  <style name="def:net-address" foreground="{function}" underline="single"/>
  <style name="def:underlined" underline="single"/>

  <style name="def:heading" foreground="{accent}" bold="true"/>
  <style name="def:emphasis" italic="true"/>
  <style name="def:strong-emphasis" bold="true"/>
  <style name="def:inline-code" foreground="{string}"/>
  <style name="def:preformatted-section" foreground="{string}"/>
  <style name="def:link-text" foreground="{function}"/>
  <style name="def:link-destination" foreground="{dim}" italic="true"/>
  <style name="def:list-marker" foreground="{keyword}" bold="true"/>
  <style name="def:blockquote-marker" foreground="{dim}"/>
  <style name="def:thematic-break" foreground="{faint}"/>
  <style name="def:insertion" foreground="{git_added}"/>
  <style name="def:deletion" foreground="{git_deleted}"/>
  <style name="diff:location" foreground="{function}" line-background="{location_bg}"/>
  <style name="diff:added-line" foreground="{git_added}" line-background="{added_bg}"/>
  <style name="diff:removed-line" foreground="{git_deleted}" line-background="{removed_bg}"/>
  <style name="diff:changed-line" foreground="{git_modified}"/>
  <style name="diff:diff-file" foreground="{fg}" bold="true"/>
  <style name="diff:special-case" foreground="{dim}" italic="true"/>
  <style name="diff:ignored" foreground="{faint}"/>
</style-scheme>
"##,
            id = p.id,
            name = p.name,
            fg = p.fg,
            bg = p.bg,
            panel = p.panel,
            border = p.border,
            selection = p.selection,
            accent = p.accent,
            current_line = p.current_line,
            faint = p.faint,
            dim = p.dim,
            error = p.error,
            comment = p.comment,
            constant = p.constant,
            string = p.string,
            special = p.special,
            number = p.number,
            function = p.function,
            keyword = p.keyword,
            type_ = p.type_,
            git_added = p.git_added,
            git_deleted = p.git_deleted,
            git_modified = p.git_modified,
            added_bg = mix(p.bg, p.git_added, 0.12),
            removed_bg = mix(p.bg, p.git_deleted, 0.12),
            location_bg = mix(p.bg, p.function, 0.08),
        )
    }

    pub fn css(&self, font_size: f64, font_family: &str) -> String {
        let p = self;
        format!(
            r#"
@define-color bg {bg};
@define-color panel {panel};
@define-color raised {raised};
@define-color border {border};
@define-color fg {fg};
@define-color dim {dim};
@define-color faint {faint};
@define-color accent {accent};
@define-color selection {selection};
@define-color constant {constant};

window.liitu, window.liitu.background {{ background-color: @bg; color: @fg; }}

/* Otsikkopalkki: matala ja hiljainen */
window.liitu headerbar {{
  background: @panel; color: @fg; box-shadow: none;
  border-bottom: 1px solid @border; min-height: 36px; padding: 0 6px;
}}
window.liitu headerbar .title {{ font-weight: 600; color: @dim; font-size: 0.95em; }}
window.liitu headerbar button {{ color: @dim; background: none; box-shadow: none; border: none; min-height: 26px; }}
window.liitu headerbar button:hover {{ color: @fg; background: alpha(@fg, 0.07); }}

/* Välilehdet: aktiivisessa liidunkeltainen viiva yläreunassa */
window.liitu notebook > header {{
  background: @panel; border-bottom: 1px solid @border; box-shadow: none; padding: 0;
}}
window.liitu notebook > header tabs {{ margin: 0; }}
window.liitu notebook > header tab {{
  background: transparent; color: @dim; border: none; border-right: 1px solid @border;
  padding: 0 4px 0 14px; min-height: 32px; margin: 0; box-shadow: none; outline: none;
}}
window.liitu notebook > header tab:hover {{ color: @fg; background: alpha(@fg, 0.03); }}
window.liitu notebook > header tab:checked {{
  background: @bg; color: @fg; box-shadow: inset 0 2px @accent;
}}
window.liitu notebook > stack, window.liitu stack {{ background: @bg; }}
window.liitu button.liitu-tab-close {{
  color: @faint; background: none; border: none; box-shadow: none;
  min-width: 20px; min-height: 20px; padding: 0; margin-left: 6px; border-radius: 4px;
}}
window.liitu .liitu-tab-preview {{ font-style: italic; opacity: 0.85; }}
window.liitu button.liitu-tab-close:hover {{ color: @fg; background: alpha(@fg, 0.1); }}

/* Editori */
window.liitu textview.liitu-editor {{ font-family: {font_family}; font-size: {font_size}pt; }}
window.liitu textview.liitu-editor text {{ background: @bg; color: @fg; }}
window.liitu textview.liitu-map {{ font-family: {font_family}; }}
window.liitu .liitu-map-box {{ border-left: 1px solid @border; background: @bg; }}

/* Tiedostopuu */
window.liitu .liitu-sidebar {{ background: @panel; border-right: 1px solid @border; }}
window.liitu .liitu-sidebar listview {{ background: transparent; color: @fg; }}
window.liitu .liitu-sidebar listview > row {{ padding: 3px 8px 3px 4px; margin: 0 6px; border-radius: 5px; min-height: 24px; }}
window.liitu .liitu-sidebar listview > row:hover {{ background: alpha(@fg, 0.05); }}
window.liitu .liitu-sidebar listview > row:selected {{ background: @selection; color: @fg; }}
window.liitu .liitu-sidebar .liitu-dir {{ color: @fg; font-weight: 500; }}
window.liitu .liitu-sidebar .liitu-file {{ color: alpha(@fg, 0.85); }}
window.liitu .liitu-tree-title {{
  color: @dim; font-size: 0.78em; font-weight: 700; letter-spacing: 1.5px;
  padding: 12px 14px 6px 14px;
}}
window.liitu paned > separator {{ background: @border; min-width: 1px; min-height: 1px; }}

/* Git-tila: puu, muutoslista, välilehdet */
window.liitu .liitu-git-modified {{ color: {git_modified}; }}
window.liitu .liitu-git-added {{ color: {git_added}; }}
window.liitu .liitu-git-deleted {{ color: {git_deleted}; }}
window.liitu label.liitu-badge {{ font-size: 0.8em; font-weight: 700; min-width: 12px; }}
window.liitu notebook > header tab label.liitu-tab-changed {{ color: {git_modified}; }}
window.liitu .liitu-changes-section {{ border-bottom: 1px solid @border; padding-bottom: 6px; }}
window.liitu list.liitu-changes {{ background: transparent; color: @fg; }}
window.liitu list.liitu-changes > row:selected {{ background: @selection; color: @fg; }}
window.liitu list.liitu-changes > row:selected .liitu-change-dir {{ color: @dim; }}
window.liitu list.liitu-changes > row {{ padding: 3px 10px; margin: 0 6px; border-radius: 5px; min-height: 22px; }}
window.liitu list.liitu-changes > row:hover {{ background: alpha(@fg, 0.05); }}
window.liitu .liitu-change-dir {{ color: @faint; font-size: 0.85em; }}
window.liitu button.liitu-diff-button {{
  color: @dim; min-height: 18px; min-width: 18px; padding: 0 4px; opacity: 0;
  background: none; border: none; box-shadow: none;
}}
window.liitu list.liitu-changes > row:hover button.liitu-diff-button {{ opacity: 1; }}
window.liitu button.liitu-diff-button:hover {{ color: @fg; background: alpha(@fg, 0.1); }}
popover .liitu-hunk-buttons {{ border-top: 1px solid alpha(currentColor, 0.15); padding-top: 4px; }}
popover label.liitu-hunk {{ font-family: {font_family}; font-size: {font_size}pt; padding: 4px 6px; }}

/* Historia ja pull requestit */
window.liitu .liitu-history-panel {{ border-top: 1px solid @border; }}
window.liitu paned.liitu-side-paned > separator {{ min-height: 1px; background: @border; }}
window.liitu .liitu-section-header {{ padding-right: 6px; }}
window.liitu .liitu-section-button {{ min-height: 20px; min-width: 20px; padding: 2px; color: @faint; }}
window.liitu .liitu-section-button:hover {{ color: @fg; }}
window.liitu .liitu-section-status {{ color: @faint; font-size: 0.88em; padding: 0 14px 6px 14px; }}
window.liitu list.liitu-history {{ background: transparent; color: @fg; }}
window.liitu list.liitu-history > row {{ padding: 0 8px 0 6px; margin: 0 6px; border-radius: 5px; min-height: 24px; }}
window.liitu list.liitu-history > row:hover {{ background: alpha(@fg, 0.05); }}
window.liitu list.liitu-history > row:selected {{ background: @selection; }}
window.liitu .liitu-commit-summary {{ color: alpha(@fg, 0.88); font-size: 0.93em; }}
window.liitu .liitu-commit-time {{ color: @faint; font-size: 0.82em; }}
window.liitu .liitu-ref {{ font-size: 0.75em; padding: 0 5px; border-radius: 4px; border: 1px solid; }}
window.liitu .liitu-ref-head {{ color: @accent; border-color: alpha(@accent, 0.6); background: alpha(@accent, 0.12); font-weight: bold; }}
window.liitu .liitu-ref-branch {{ color: @accent; border-color: alpha(@accent, 0.45); }}
window.liitu .liitu-ref-remote {{ color: @dim; border-color: alpha(@dim, 0.4); }}
window.liitu .liitu-ref-tag {{ color: @constant; border-color: alpha(@constant, 0.5); }}
window.liitu list.liitu-prs > row {{ padding: 4px 10px; }}
window.liitu .liitu-pr-number {{ color: @accent; font-size: 0.9em; font-weight: bold; }}

/* Tiedostopuun valikko */
.liitu-file-menu {{ padding: 4px; min-width: 200px; }}
.liitu-file-menu button {{ padding: 4px 10px; }}
label.liitu-error {{ color: {git_deleted}; }}

/* Kuvanäkymä */
window.liitu .liitu-image-box {{ background: @bg; }}
window.liitu picture.liitu-image {{ margin: 16px; }}

/* Levyllä muuttunut -ilmoitus */
window.liitu .liitu-disk-bar {{ background: alpha(@accent, 0.14); border-bottom: 1px solid alpha(@accent, 0.4); padding: 6px 12px; color: @fg; }}

/* Pikahaku */
popover .liitu-quickopen {{ padding: 4px; }}
popover .liitu-quickopen entry {{ min-height: 34px; font-size: 1.05em; }}
popover list.liitu-quickopen-list {{ background: transparent; }}
popover list.liitu-quickopen-list > row {{ padding: 5px 10px; border-radius: 5px; }}
popover list.liitu-quickopen-list > row:selected {{ background: @selection; }}
popover .liitu-quickopen-dir {{ color: @faint; font-size: 0.9em; }}
popover .liitu-quickopen-hint {{ color: @faint; font-size: 0.85em; padding: 2px 6px; }}

/* Tilarivi */
window.liitu .liitu-statusbar {{
  background: @panel; color: @dim; border-top: 1px solid @border;
  padding: 3px 12px; font-size: 0.85em; min-height: 22px;
}}
window.liitu .liitu-statusbar .liitu-status-msg {{ color: @fg; }}
window.liitu .liitu-statusbar .liitu-branch {{ color: @accent; }}

/* Korostuksen huomautus */
window.liitu .liitu-note {{
  background: alpha(@accent, 0.13); border-top: 1px solid alpha(@accent, 0.45);
  color: @fg; padding: 6px 12px;
}}
window.liitu .liitu-note button {{ color: @dim; }}

/* Esikatselu */
window.liitu textview.liitu-preview {{ font-size: {font_size}pt; }}
window.liitu textview.liitu-preview text {{ background: @bg; color: @fg; }}
window.liitu .liitu-preview-box {{ border-left: 1px solid @border; }}

/* Haku */
window.liitu searchbar > revealer > box {{
  background: @panel; border-bottom: 1px solid @border; box-shadow: none; padding: 4px;
}}
window.liitu entry, window.liitu searchbar entry {{
  background: @raised; color: @fg; border: 1px solid @border; box-shadow: none;
  border-radius: 6px; min-height: 28px;
}}
window.liitu entry:focus-within {{ border-color: @accent; outline: none; }}

/* Valikot ja dialogit */
popover > contents, popover > arrow {{ background: @raised; color: @fg; border: 1px solid @border; }}
popover modelbutton:hover {{ background: alpha(@fg, 0.07); }}
window.liitu .dim-label {{ color: @faint; }}

/* Vierityspalkit ohuiksi */
window.liitu scrollbar {{ background: transparent; border: none; }}
window.liitu scrollbar slider {{ background: alpha(@fg, 0.18); min-width: 6px; min-height: 6px; border-radius: 3px; border: none; }}
window.liitu scrollbar slider:hover {{ background: alpha(@fg, 0.32); }}
"#,
            bg = p.bg,
            panel = p.panel,
            raised = p.raised,
            border = p.border,
            fg = p.fg,
            dim = p.dim,
            faint = p.faint,
            accent = p.accent,
            selection = p.selection,
            constant = p.constant,
            git_modified = p.git_modified,
            git_added = p.git_added,
            git_deleted = p.git_deleted,
        )
    }
}

/// Kirjoittaa värimaailmat välimuistihakemistoon (vain jos sisältö muuttui)
/// ja palauttaa hakemiston GtkSourceView'n hakupolkuun.
pub fn install_schemes() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    let dir = base.join("liitu/styles");
    std::fs::create_dir_all(&dir).ok()?;
    for p in [&LIITUTAULU, &PAPERI] {
        let file = dir.join(format!("{}.xml", p.id));
        let xml = p.scheme_xml();
        if std::fs::read_to_string(&file).ok().as_deref() != Some(xml.as_str()) {
            std::fs::write(&file, xml).ok()?;
        }
    }
    Some(dir)
}
