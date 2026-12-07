//! Symbolit (funktiot, tyypit, otsikot…) tiedoston tekstistä pikahaun `@`-tilaa varten.
//!
//! Tarkoituksella yksinkertainen rivipohjainen tunnistus: nopea, ei riippuvuuksia,
//! ja riittää siirtymiseen. Kieli tunnistetaan GtkSourceView-kielitunnisteesta
//! tai tiedostopäätteestä.

#[derive(Debug, Clone, PartialEq)]
pub struct Symbol {
    pub name: String,
    /// Lyhyt laji: "fn", "struct", "class", "#"…
    pub kind: String,
    /// 1-pohjainen rivinumero
    pub line: u32,
    /// Sisennystaso (markdown-otsikoissa otsikkotaso)
    pub depth: usize,
}

fn ident(s: &str) -> Option<&str> {
    let end = s
        .char_indices()
        .find(|(_, c)| !(c.is_alphanumeric() || *c == '_' || *c == '$'))
        .map(|(i, _)| i)
        .unwrap_or(s.len());
    (end > 0).then(|| &s[..end])
}

/// Poistaa alusta annetut etuliitteet (missä tahansa järjestyksessä, toistuvasti).
fn strip_modifiers<'a>(mut s: &'a str, mods: &[&str]) -> &'a str {
    loop {
        let before = s;
        for m in mods {
            if let Some(rest) = s.strip_prefix(m) {
                if rest.starts_with(' ') {
                    s = rest.trim_start();
                }
            }
        }
        // pub(crate), pub(super)
        if let Some(rest) = s.strip_prefix("pub(") {
            if let Some(i) = rest.find(')') {
                s = rest[i + 1..].trim_start();
            }
        }
        if s == before {
            return s;
        }
    }
}

fn lang_of(lang: &str, path: &str) -> String {
    if !lang.is_empty() {
        return lang.to_string();
    }
    let ext = path.rsplit('.').next().unwrap_or("");
    match ext {
        "rs" => "rust",
        "py" => "python3",
        "js" | "mjs" | "cjs" | "jsx" => "js",
        "ts" | "tsx" => "typescript",
        "go" => "go",
        "md" | "markdown" => "markdown",
        "sh" | "bash" | "zsh" => "sh",
        "toml" => "toml",
        "ini" | "cfg" | "conf" => "ini",
        "yml" | "yaml" => "yaml",
        "c" | "h" => "c",
        "cpp" | "cc" | "hpp" | "cxx" => "cpp",
        "java" | "kt" => "java",
        "cs" => "c-sharp",
        _ => "",
    }
    .to_string()
}

pub fn extract(text: &str, lang: &str, path: &str) -> Vec<Symbol> {
    let lang = lang_of(lang, path);
    let mut out = Vec::new();
    let mut in_fence = false;
    for (i, raw) in text.lines().enumerate() {
        let line = (i + 1) as u32;
        let indent = raw.len() - raw.trim_start().len();
        let t = raw.trim();
        let mut push = |kind: &str, name: &str, depth: usize| {
            out.push(Symbol { name: name.to_string(), kind: kind.to_string(), line, depth });
        };
        match lang.as_str() {
            "rust" => {
                let s = strip_modifiers(t, &["pub", "async", "const", "unsafe", "extern", "default"]);
                let s = s.strip_prefix("extern \"C\" ").unwrap_or(s);
                for kw in ["fn", "struct", "enum", "trait", "mod", "type", "union", "static", "const", "macro_rules!"] {
                    if let Some(rest) = s.strip_prefix(kw) {
                        if kw.ends_with('!') || rest.starts_with(' ') {
                            if let Some(n) = ident(rest.trim_start()) {
                                if !(kw == "mod" && t.ends_with(';')) || indent == 0 {
                                    push(kw.trim_end_matches('!'), n, indent / 4);
                                }
                            }
                            break;
                        }
                    }
                }
                if let Some(rest) = s.strip_prefix("impl") {
                    if rest.starts_with(' ') || rest.starts_with('<') {
                        // impl<T> Foo<T> for Bar → "Foo for Bar"
                        let mut r = rest.trim_start();
                        if r.starts_with('<') {
                            let mut depth = 0;
                            for (j, c) in r.char_indices() {
                                match c {
                                    '<' => depth += 1,
                                    '>' => {
                                        depth -= 1;
                                        if depth == 0 {
                                            r = r[j + 1..].trim_start();
                                            break;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        let name = r.split(['{', ';']).next().unwrap_or("").split(" where").next().unwrap_or("").trim();
                        if !name.is_empty() {
                            push("impl", name, indent / 4);
                        }
                    }
                }
            }
            "python" | "python3" => {
                let s = t.strip_prefix("async ").unwrap_or(t);
                for kw in ["def ", "class "] {
                    if let Some(rest) = s.strip_prefix(kw) {
                        if let Some(n) = ident(rest) {
                            push(kw.trim(), n, indent / 4);
                        }
                    }
                }
            }
            "js" | "javascript" | "typescript" | "jsx" | "typescript-jsx" => {
                let s = strip_modifiers(t, &["export", "default", "async", "declare", "abstract"]);
                let mut done = false;
                for kw in ["function* ", "function ", "class ", "interface ", "type ", "enum "] {
                    if let Some(rest) = s.strip_prefix(kw) {
                        if let Some(n) = ident(rest.trim_start()) {
                            push(kw.trim().trim_end_matches('*'), n, indent / 2);
                        }
                        done = true;
                        break;
                    }
                }
                if !done {
                    // const foo = (…) => / const foo = function
                    for kw in ["const ", "let ", "var "] {
                        if let Some(rest) = s.strip_prefix(kw) {
                            if let Some(n) = ident(rest) {
                                let after = rest[n.len()..].trim_start();
                                if after.starts_with('=') && (after.contains("=>") || after.contains("function")) {
                                    push("fn", n, indent / 2);
                                }
                            }
                        }
                    }
                }
            }
            "go" => {
                if let Some(rest) = t.strip_prefix("func ") {
                    // func (r *T) Name(
                    let rest = if rest.starts_with('(') {
                        rest.find(')').map(|j| rest[j + 1..].trim_start()).unwrap_or(rest)
                    } else {
                        rest
                    };
                    if let Some(n) = ident(rest) {
                        push("func", n, 0);
                    }
                } else if let Some(rest) = t.strip_prefix("type ") {
                    if let Some(n) = ident(rest) {
                        push("type", n, 0);
                    }
                }
            }
            "markdown" => {
                if t.starts_with("```") || t.starts_with("~~~") {
                    in_fence = !in_fence;
                }
                if !in_fence && indent == 0 && t.starts_with('#') {
                    let level = t.chars().take_while(|c| *c == '#').count();
                    let title = t[level..].trim().trim_end_matches('#').trim();
                    if level <= 6 && t[level..].starts_with(' ') && !title.is_empty() {
                        push(&"#".repeat(level), title, level - 1);
                    }
                }
            }
            "sh" => {
                let s = t.strip_prefix("function ").unwrap_or(t);
                if let Some(n) = ident(s) {
                    let after = s[n.len()..].trim_start();
                    if after.starts_with("()") || (t.starts_with("function ") && (after.is_empty() || after.starts_with('{'))) {
                        push("fn", n, 0);
                    }
                }
            }
            "toml" | "ini" | "desktop" => {
                if t.starts_with('[') && t.ends_with(']') {
                    push("[]", t.trim_matches(['[', ']']).trim(), 0);
                }
            }
            "yaml" => {
                if indent <= 2 && !t.starts_with('#') && !t.starts_with('-') {
                    if let Some((k, _)) = t.split_once(':') {
                        let k = k.trim().trim_matches(['"', '\'']);
                        if !k.is_empty() && !k.contains(' ') {
                            push("key", k, indent / 2);
                        }
                    }
                }
            }
            "c-sharp" | "csharp" => {
                if t.starts_with('[') || t.starts_with("//") || t.ends_with(';') || t.starts_with('#') {
                    continue;
                }
                let s = strip_modifiers(
                    t,
                    &["public", "private", "protected", "internal", "static", "sealed", "abstract", "partial",
                      "async", "override", "virtual", "readonly", "unsafe", "extern", "new", "file", "required"],
                );
                let mut found = false;
                for kw in ["namespace ", "class ", "struct ", "interface ", "enum ", "record struct ", "record class ", "record "] {
                    if let Some(rest) = s.strip_prefix(kw) {
                        let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.').collect();
                        if !name.is_empty() {
                            push(kw.trim().split(' ').next().unwrap_or(kw), &name, indent / 4);
                        }
                        found = true;
                        break;
                    }
                }
                if !found {
                    // Metodi/konstruktori: "Tyyppi Nimi(" tai "Nimi(" (konstruktori), ei sijoitusta
                    if let Some(p) = s.find('(') {
                        let head = s[..p].trim_end();
                        // Poista metodin omat tyyppiparametrit lopusta: Helper<T> → Helper
                        let head = if head.ends_with('>') {
                            let mut depth = 0;
                            let mut cut = head.len();
                            for (j, c) in head.char_indices().rev() {
                                match c {
                                    '>' => depth += 1,
                                    '<' => {
                                        depth -= 1;
                                        if depth == 0 {
                                            cut = j;
                                            break;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            head[..cut].trim_end()
                        } else {
                            head
                        };
                        let name = head.rsplit([' ', '.']).next().unwrap_or("");
                        let kw = ["if", "for", "foreach", "while", "switch", "return", "catch", "using", "lock", "nameof", "typeof", "else", "await", "throw", "new", "base", "this"];
                        let first = head.split(' ').next().unwrap_or("");
                        let ctor = !head.contains(' ') && t != s;
                        if !head.contains('=') && !kw.contains(&name) && !kw.contains(&first) && ident(name) == Some(name) && (head.contains(' ') || ctor) {
                            push("method", name, indent / 4);
                        }
                    }
                }
            }
            "c" | "cpp" | "chdr" | "cpphdr" | "java" | "kotlin" => {
                // Määrittely rivin alussa: "tyyppi nimi(" ilman puolipistettä, tai class/struct
                for kw in ["class ", "struct ", "interface ", "enum ", "namespace "] {
                    let s = strip_modifiers(t, &["public", "private", "protected", "static", "final", "abstract", "typedef"]);
                    if let Some(rest) = s.strip_prefix(kw) {
                        if let Some(n) = ident(rest) {
                            if !t.ends_with(';') {
                                push(kw.trim(), n, indent / 4);
                            }
                        }
                    }
                }
                if indent <= 4 && !t.ends_with(';') && !t.starts_with("//") && !t.starts_with('#') && !t.starts_with('*') {
                    if let Some(p) = t.find('(') {
                        let head = t[..p].trim_end();
                        let name = head.rsplit([' ', '*', '&', ':']).next().unwrap_or("");
                        let is_kw = ["if", "for", "while", "switch", "return", "catch", "sizeof", "else"].contains(&name);
                        if head.contains(' ') && !is_kw && ident(name) == Some(name) {
                            push("fn", name, indent / 4);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[Symbol]) -> Vec<(&str, &str, u32)> {
        v.iter().map(|s| (s.kind.as_str(), s.name.as_str(), s.line)).collect()
    }

    #[test]
    fn rust_items() {
        let src = "use x;\npub struct Tab {\n}\nimpl<T: Foo> Display for Tab<T> {\n    pub(crate) async fn show(&self) {}\n    fn hide() {}\n}\nmacro_rules! tr {\nmod tests {\n";
        let v = extract(src, "rust", "");
        assert_eq!(
            names(&v),
            vec![("struct", "Tab", 2), ("impl", "Display for Tab<T>", 4), ("fn", "show", 5), ("fn", "hide", 6), ("macro_rules", "tr", 8), ("mod", "tests", 9)]
        );
        assert_eq!(v[2].depth, 1);
    }

    #[test]
    fn markdown_headings_skip_code() {
        let src = "# Otsikko\ntext\n```sh\n# kommentti\n```\n## Ala #\n#ei\n";
        let v = extract(src, "", "README.md");
        assert_eq!(names(&v), vec![("#", "Otsikko", 1), ("##", "Ala", 6)]);
    }

    #[test]
    fn python_js_go_sh() {
        assert_eq!(names(&extract("class A:\n    async def b(self):\n", "python3", "")), vec![("class", "A", 1), ("def", "b", 2)]);
        assert_eq!(
            names(&extract("export default function main() {}\nconst f = async (x) => x;\nexport class K {}\n", "", "a.ts")),
            vec![("function", "main", 1), ("fn", "f", 2), ("class", "K", 3)]
        );
        assert_eq!(names(&extract("func (s *S) Run() {\ntype T struct{}\n", "go", "")), vec![("func", "Run", 1), ("type", "T", 2)]);
        assert_eq!(names(&extract("build() {\nfunction clean {\n", "sh", "")), vec![("fn", "build", 1), ("fn", "clean", 2)]);
    }

    #[test]
    fn config_files() {
        assert_eq!(names(&extract("a = 1\n[[remote]]\n", "toml", "")), vec![("[]", "remote", 2)]);
        assert_eq!(names(&extract("services:\n  web:\n    image: x\n", "yaml", "")), vec![("key", "services", 1), ("key", "web", 2)]);
    }

    #[test]
    fn csharp() {
        let src = "namespace Liitu.Demo;\n\n[ApiController]\npublic sealed partial class Ctrl : Base\n{\n    public Ctrl(int x) : base(x) {}\n    [HttpGet]\n    public async Task<IActionResult> GetAll(int page)\n    {\n        if (page > 0) { }\n        var x = Foo(1);\n        return Ok();\n    }\n    private static List<int> Helper<T>()\n    public int Count => 1;\n}\npublic record Point(int X, int Y);\ninternal record struct Size(int W)\n{\n";
        let v = extract(src, "", "Ctrl.cs");
        assert_eq!(
            names(&v),
            vec![("class", "Ctrl", 4), ("method", "Ctrl", 6), ("method", "GetAll", 8), ("method", "Helper", 14), ("record", "Size", 18)]
        );
    }

    #[test]
    fn c_functions() {
        let v = extract("static int main(int argc) {\nint x = foo(1);\nif (x) {\n", "c", "");
        assert_eq!(names(&v), vec![("fn", "main", 1)]);
    }
}
