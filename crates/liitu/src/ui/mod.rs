//! Editoriprosessi (`liitu --server`): GTK-sovellus + socket-kuuntelijat.

mod demo;
mod gitview;
mod history;
mod quickopen;
mod session;
mod tab;
mod theme;
mod tree;
mod window;

use gtk::prelude::*;
use gtk::{gio, glib};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::paths::Origin;
use crate::protocol::{Request, Response};
use crate::server::{self, BindError, Incoming};
use gitview::BlameMode;
use tab::Tab;
use theme::Palette;
use window::Win;

/// Valinnan teksti rajataan get_staten vastauksessa.
const MAX_SELECTION_CHARS: usize = 20_000;

pub struct App {
    pub gtk_app: gtk::Application,
    windows: RefCell<Vec<Rc<Win>>>,
    pub scheme: RefCell<Option<sourceview5::StyleScheme>>,
    palette: std::cell::Cell<&'static Palette>,
    css: gtk::CssProvider,
    font_size: std::cell::Cell<f64>,
    pub blame_mode: std::cell::Cell<BlameMode>,
    config: Config,
    hold: RefCell<Option<gio::ApplicationHoldGuard>>,
    started: Instant,
}

impl App {
    fn find_win(&self, w: &gtk::Window) -> Option<Rc<Win>> {
        self.windows.borrow().iter().find(|x| x.window.upcast_ref::<gtk::Window>() == w).cloned()
    }

    fn active_win(&self) -> Option<Rc<Win>> {
        self.gtk_app
            .active_window()
            .and_then(|w| self.find_win(&w))
            .or_else(|| self.windows.borrow().last().cloned())
    }

    pub fn new_window(self: &Rc<Self>, root: Option<PathBuf>) -> Rc<Win> {
        let win = Win::new(self, root);
        self.windows.borrow_mut().push(win.clone());
        if self.windows.borrow().len() == 1 {
            self.on_first_window(&win);
        }
        // Kansion edelliset välilehdet (ja tallentamattomat muutokset) takaisin
        win.restore_session();
        win.window.present();
        // Ensimmäinen ikkuna pitää sovelluksen elossa; hold-varausta ei enää tarvita.
        self.hold.borrow_mut().take();
        win
    }

    pub fn palette(&self) -> &'static Palette {
        self.palette.get()
    }

    fn base_font_size(&self) -> f64 {
        self.config.font_size.unwrap_or(11.0).clamp(6.0, 48.0)
    }

    /// Ctrl+plus/miinus/0: tekstikoko kaikkiin ikkunoihin. `delta` 0 = takaisin asetuksen kokoon.
    pub fn zoom(&self, delta: f64) -> f64 {
        let size = if delta == 0.0 { self.base_font_size() } else { (self.font_size.get() + delta).clamp(6.0, 48.0) };
        self.font_size.set(size);
        self.apply_css();
        size
    }

    fn apply_css(&self) {
        let family = self.config.font_family.clone().unwrap_or_else(|| "monospace".into());
        let family = format!("\"{}\", monospace", family.replace(['"', '\\', ';', '}'], ""));
        self.css.load_from_string(&self.palette().css(self.font_size.get(), &family));
    }

    /// Vaihtaa teeman lennossa: CSS, GtkSourceView-värit ja välilehtien omat värit.
    fn set_palette(&self, p: &'static Palette) {
        if std::ptr::eq(self.palette(), p) {
            return;
        }
        self.palette.set(p);
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_application_prefer_dark_theme(p.dark);
        }
        self.apply_css();
        let scheme = sourceview5::StyleSchemeManager::default().scheme(p.id);
        *self.scheme.borrow_mut() = scheme.clone();
        for w in self.windows.borrow().iter() {
            for t in w.tabs() {
                t.set_palette(p, scheme.as_ref());
            }
        }
    }

    /// Vertailukohta vaihtui: kaikki muutosmerkit ja muutoslistat uudelleen.
    pub fn refresh_all_git(&self) {
        for w in self.windows.borrow().iter() {
            w.refresh_all_tabs_git();
        }
    }

    pub fn minimap_default(&self) -> bool {
        self.config.minimap.unwrap_or(true)
    }

    pub fn set_blame_mode(&self, mode: BlameMode) {
        self.blame_mode.set(mode);
        for w in self.windows.borrow().iter() {
            w.set_blame_mode(mode);
        }
    }

    pub fn remove_window(&self, win: &Win) {
        self.windows.borrow_mut().retain(|w| !std::ptr::eq(w.as_ref(), win));
    }

    pub fn find_tab_pub(&self, path: &Path) -> Option<(Rc<Win>, Rc<Tab>)> {
        self.find_tab(path)
    }

    fn find_tab(&self, path: &Path) -> Option<(Rc<Win>, Rc<Tab>)> {
        self.windows
            .borrow()
            .iter()
            .find_map(|w| w.find_tab(path).map(|t| (w.clone(), t)))
    }

    /// Avaa kansion (ikkuna) tai tiedoston (välilehti sopivimpaan ikkunaan).
    pub fn open_path(
        self: &Rc<Self>,
        path: PathBuf,
        line: Option<u32>,
        end_line: Option<u32>,
        guard: Option<Vec<PathBuf>>,
    ) -> Result<(Rc<Win>, Option<Rc<Tab>>), String> {
        if path.is_dir() {
            let existing = self.windows.borrow().iter().find(|w| w.root.as_deref() == Some(&path)).cloned();
            let win = existing.unwrap_or_else(|| self.new_window(Some(path)));
            win.window.present();
            return Ok((win, None));
        }
        let (win, tab) = match self.find_tab(&path) {
            Some((w, t)) => {
                // Nimenomainen avaus (komentorivi, MCP, tiedostoikkuna) tekee välilehdestä pysyvän
                t.set_preview(false);
                w.focus_tab(&t);
                (w, t)
            }
            None => {
                // Ikkuna, jonka juurikansion alla tiedosto on; muuten aktiivinen; muuten uusi.
                let by_root = self
                    .windows
                    .borrow()
                    .iter()
                    .filter(|w| w.root.as_ref().is_some_and(|r| path.starts_with(r)))
                    .max_by_key(|w| w.root.as_ref().map(|r| r.components().count()))
                    .cloned();
                let win = by_root
                    .or_else(|| self.active_win())
                    .unwrap_or_else(|| self.new_window(None));
                let tab = win.open_file(path, guard)?;
                (win, tab)
            }
        };
        if let Some(l) = line {
            tab.goto(l, end_line);
        }
        win.window.present();
        Ok((win, Some(tab)))
    }

    /// Näkyykö polku käyttäjälle: auki välilehdellä tai jonkin ikkunan
    /// tiedostopuussa (projektikansion alla).
    fn shows(&self, real: &Path) -> bool {
        self.find_tab(real).is_some()
            || self.windows.borrow().iter().any(|w| w.root.as_deref().is_some_and(|r| real.starts_with(r)))
    }

    /// Kontille: tiedosto esiin, jos käyttäjä on jo avannut sen tai sen projektin.
    /// Ei koskaan avaa uutta ikkunaa eikä mitään tiedostopuiden ulkopuolelta.
    fn remote_tab(&self, real: PathBuf, requested: &str, origin: &Origin) -> Result<(Rc<Win>, Rc<Tab>), String> {
        if real.is_dir() {
            return Err(crate::tr!("{requested} on hakemisto", "{requested} is a directory"));
        }
        if let Some((w, t)) = self.find_tab(&real) {
            w.focus_tab(&t);
            return Ok((w, t));
        }
        let win = self
            .windows
            .borrow()
            .iter()
            .filter(|w| w.root.as_ref().is_some_and(|r| real.starts_with(r)))
            .max_by_key(|w| w.root.as_ref().map(|r| r.components().count()))
            .cloned()
            .ok_or_else(|| {
                crate::tr!(
                    "{requested}: ei auki hostin editorissa (kontti ei voi avata hostille muita kuin jo avattujen projektien tiedostoja)",
                    "{requested}: not open in the host editor (a container can only open files of projects already open on the host)"
                )
            })?;
        let tab = win.open_file(real, origin.guard())?;
        Ok((win, tab))
    }

    fn handle(self: &Rc<Self>, origin: &Origin, req: Request) -> Result<Value, String> {
        let remote_denied = || {
            crate::tr!(
                "kontti ei voi avata hostin editoriin ikkunoita",
                "a container cannot open windows in the host editor"
            )
        };
        match req {
            Request::Ping {} => Ok(json!("pong")),
            Request::NewWindow {} if origin.is_remote() => Err(remote_denied()),
            Request::NewWindow {} => {
                let win = self.new_window(None);
                WidgetExt::activate_action(&win.window, "win.new-tab", None).ok();
                Ok(json!({}))
            }
            Request::IsOpen { path } => {
                // Ratkaisuvirhe (esim. mountin ulkopuolella) = ei auki: kysyjä ei opi siitä mitään.
                let open = origin.resolve(&path).ok().is_some_and(|real| self.shows(&real));
                Ok(json!({ "open": open }))
            }
            Request::Open { path, line, end_line } if origin.is_remote() => {
                let real = origin.resolve(&path)?;
                let (win, tab) = self.remote_tab(real.clone(), &path, origin)?;
                if let Some(l) = line {
                    tab.goto(l, end_line);
                }
                win.window.present();
                Ok(json!({ "path": origin.to_origin(&real) }))
            }
            Request::Open { path, line, end_line } => {
                let real = origin.resolve(&path)?;
                self.open_path(real.clone(), line, end_line, origin.guard())?;
                Ok(json!({ "path": origin.to_origin(&real) }))
            }
            Request::Highlight { path, start_line, end_line, note } => {
                let real = origin.resolve(&path)?;
                if real.is_dir() {
                    return Err(crate::tr!("{path} on hakemisto", "{path} is a directory"));
                }
                let tab = if origin.is_remote() {
                    let (win, tab) = self.remote_tab(real, &path, origin)?;
                    win.window.present();
                    tab
                } else {
                    let (_, tab) = self.open_path(real, None, None, origin.guard())?;
                    tab.expect("tiedostolle palautetaan välilehti")
                };
                tab.add_highlight(start_line, end_line, note.as_deref())?;
                Ok(json!({ "line_count": tab.line_count() }))
            }
            Request::ClearHighlights { path } => {
                let target = path.map(|p| origin.resolve(&p)).transpose()?;
                for w in self.windows.borrow().iter() {
                    for t in w.tabs() {
                        let path = t.path.borrow().clone();
                        let visible = path.as_deref().is_some_and(|p| origin.allows(p));
                        let matches = match &target {
                            Some(tp) => path.as_deref() == Some(tp.as_path()),
                            None => visible,
                        };
                        if matches {
                            t.clear_highlights();
                        }
                    }
                }
                Ok(json!({}))
            }
            Request::GetState {} => Ok(self.state(origin)),
        }
    }

    /// Editorin tila lähteen näkökulmasta: kontille näytetään vain sen omat tiedostot.
    fn state(&self, origin: &Origin) -> Value {
        let active_win = self.active_win();
        let mut windows = Vec::new();
        let mut active_file = Value::Null;
        for w in self.windows.borrow().iter() {
            let is_active_win = active_win.as_ref().is_some_and(|a| Rc::ptr_eq(a, w));
            let current = w.current_tab();
            let mut files = Vec::new();
            for t in w.tabs() {
                let Some(p) = t.path.borrow().clone() else { continue };
                let Some(shown) = origin.to_origin(&p) else { continue };
                let is_current = current.as_ref().is_some_and(|c| Rc::ptr_eq(c, &t));
                files.push(json!({
                    "path": shown,
                    "dirty": t.buffer.is_modified(),
                    "active": is_current,
                    "highlights": t.highlights(),
                }));
                if is_active_win && is_current {
                    let selection = t.selection().map(|(s, e, text)| {
                        let truncated = text.chars().count() > MAX_SELECTION_CHARS;
                        let text: String = text.chars().take(MAX_SELECTION_CHARS).collect();
                        json!({"start_line": s, "end_line": e, "text": text, "truncated": truncated})
                    });
                    active_file = json!({
                        "path": shown,
                        "cursor_line": t.cursor_line(),
                        "line_count": t.line_count(),
                        "dirty": t.buffer.is_modified(),
                        "selection": selection,
                    });
                }
            }
            let root = w.root.as_deref().and_then(|r| origin.to_origin(r));
            if files.is_empty() && root.is_none() {
                continue;
            }
            windows.push(json!({ "root": root, "active": is_active_win, "files": files }));
        }
        json!({ "windows": windows, "active_file": active_file })
    }

    fn on_first_window(self: &Rc<Self>, win: &Rc<Win>) {
        if std::env::var_os("LIITU_TIMING").is_some() {
            let started = self.started;
            win.window.connect_map(move |w| {
                if let Some(clock) = w.frame_clock() {
                    let id: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));
                    let id2 = id.clone();
                    let handler = clock.connect_after_paint(move |c| {
                        eprintln!("liitu: ensimmäinen ruutu {} ms käynnistyksestä", started.elapsed().as_millis());
                        if let Some(h) = id2.borrow_mut().take() {
                            c.disconnect(h);
                        }
                    });
                    *id.borrow_mut() = Some(handler);
                }
            });
        }
        // Kehityskäyttöön: demoskripti (README-kuvat ja animaatio)
        if let (Ok(script), Some(out)) = (
            std::env::var("LIITU_DEMO").map(|p| std::fs::read_to_string(p).unwrap_or_default()),
            std::env::var_os("LIITU_DEMO_OUT"),
        ) {
            demo::run(self.clone(), win.clone(), script, out.into());
        }
        // Kehityskäyttöön: kuvakaappaus ikkunasta (LIITU_SCREENSHOT=/polku.png)
        if let Some(out) = std::env::var_os("LIITU_SCREENSHOT") {
            let w = win.window.clone();
            let delay = std::env::var("LIITU_SCREENSHOT_DELAY_MS").ok().and_then(|s| s.parse().ok()).unwrap_or(1200);
            // LIITU_SCREENSHOT_ACTION=win.preview[,win.x...]: aja toiminnot ennen kuvaa
            if let Ok(actions) = std::env::var("LIITU_SCREENSHOT_ACTION") {
                for (i, action) in actions.split(',').map(str::to_owned).enumerate() {
                    let w2 = w.clone();
                    let at = delay / 2 + 200 * i as u64;
                    glib::timeout_add_local_once(Duration::from_millis(at), move || {
                        WidgetExt::activate_action(&w2, &action, None).ok();
                    });
                }
            }
            // LIITU_SCREENSHOT_TYPE=teksti: kirjoita fokusoituun kenttään (toimintojen jälkeen)
            if let Ok(text) = std::env::var("LIITU_SCREENSHOT_TYPE") {
                let w2 = w.clone();
                glib::timeout_add_local_once(Duration::from_millis(delay * 4 / 5), move || {
                    if let Some(e) = gtk::prelude::GtkWindowExt::focus(&w2).and_then(|f| {
                        f.ancestor(gtk::Editable::static_type()).or(Some(f))
                    }).and_downcast::<gtk::Editable>() {
                        e.set_text(&text);
                    }
                });
            }
            glib::timeout_add_local_once(Duration::from_millis(delay), move || {
                if let Err(e) = screenshot(&w, Path::new(&out)) {
                    eprintln!("liitu: kuvakaappaus epäonnistui: {e}");
                }
            });
        }
    }
}

pub(crate) fn screenshot(window: &gtk::ApplicationWindow, out: &Path) -> Result<(), String> {
    // Otsikkopalkki ja sisältö erikseen (koko ikkunan paintable on tyhjä), päällekkäin.
    // Näkyvät popoverit ovat omia pintojaan: piirretään ne päälle laskettuun kohtaan.
    let child = window.child().ok_or("ikkunalla ei ole sisältöä")?;
    let title_h = window.titlebar().map(|t| t.height()).unwrap_or(0) as f32;
    let snapshot = gtk::Snapshot::new();
    if let Some(t) = window.titlebar() {
        gtk::WidgetPaintable::new(Some(&t)).snapshot(&snapshot, t.width() as f64, t.height() as f64);
    }
    snapshot.save();
    snapshot.translate(&gtk::graphene::Point::new(0.0, title_h));
    gtk::WidgetPaintable::new(Some(&child)).snapshot(&snapshot, child.width() as f64, child.height() as f64);
    let (cw, ch) = (child.width() as f32, child.height() as f32);
    let mut stack = vec![child.clone()];
    while let Some(w) = stack.pop() {
        let mut c = w.first_child();
        while let Some(x) = c {
            c = x.next_sibling();
            stack.push(x);
        }
        let Some(p) = w.downcast_ref::<gtk::Popover>() else { continue };
        if !p.is_visible() || p.width() == 0 {
            continue;
        }
        let Some(parent) = p.parent() else { continue };
        let r = match p.pointing_to() {
            (true, r) => r,
            _ => gtk::gdk::Rectangle::new(0, 0, parent.width(), parent.height()),
        };
        let Some(o) = parent.compute_point(&child, &gtk::graphene::Point::new(r.x() as f32, r.y() as f32)) else { continue };
        let (rx, ry, rw, rh) = (o.x(), o.y(), r.width() as f32, r.height() as f32);
        let (pw, ph) = (p.width() as f32, p.height() as f32);
        let (x, y) = match p.position() {
            gtk::PositionType::Top => (rx + rw / 2.0 - pw / 2.0, ry - ph),
            gtk::PositionType::Left => (rx - pw, ry + rh / 2.0 - ph / 2.0),
            gtk::PositionType::Right => (rx + rw, ry + rh / 2.0 - ph / 2.0),
            _ => (rx + rw / 2.0 - pw / 2.0, ry + rh),
        };
        let x = x.clamp(0.0, (cw - pw).max(0.0));
        let y = y.clamp(0.0, (ch - ph).max(0.0));
        snapshot.save();
        snapshot.translate(&gtk::graphene::Point::new(x, y));
        gtk::WidgetPaintable::new(Some(p)).snapshot(&snapshot, pw as f64, ph as f64);
        snapshot.restore();
    }
    snapshot.restore();
    let node = snapshot.to_node().ok_or_else(|| format!("tyhjä ikkuna ({cw}x{ch}, näkyvä {})", window.is_visible()))?;
    let renderer = window.renderer().ok_or("ei rendereriä")?;
    // Rajataan kapeimman osan levyiseksi (otsikkopalkki voi olla sisältöä kapeampi)
    let width = window.titlebar().map(|t| t.width()).unwrap_or(child.width()).min(child.width()) as f32;
    let viewport = gtk::graphene::Rect::new(0.0, 0.0, width, title_h + ch);
    renderer.render_texture(&node, Some(&viewport)).save_to_png(out).map_err(|e| e.to_string())
}

fn pick_palette(config: &Config) -> &'static Palette {
    let light = match config.theme.as_deref() {
        Some("light") => true,
        Some("auto") => gtk::Settings::default().is_some_and(|s| {
            !s.is_gtk_application_prefer_dark_theme()
                && !s.gtk_theme_name().is_some_and(|n| n.to_lowercase().contains("dark"))
        }),
        _ => false, // oletus: Liitutaulu
    };
    if light { &theme::PAPERI } else { &theme::LIITUTAULU }
}

/// Teema: GTK:n tumma/vaalea pohja, oma CSS ja GtkSourceView-värimaailma samasta paletista.
/// theme = "auto": seurataan työpöydän tummaa/vaaleaa tilaa (XDG-portaali, myös muutokset lennossa).
fn follow_desktop_theme(app: &Rc<App>) {
    let weak = Rc::downgrade(app);
    gio::DBusProxy::for_bus(
        gio::BusType::Session,
        gio::DBusProxyFlags::DO_NOT_AUTO_START_AT_CONSTRUCTION,
        None,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
        gio::Cancellable::NONE,
        move |res| {
            let Ok(proxy) = res else { return };
            let apply = {
                let weak = weak.clone();
                move |v: &glib::Variant| {
                    // 1 = tumma, 2 = vaalea, 0 = ei valintaa (pidetään nykyinen)
                    let v = v.as_variant().unwrap_or_else(|| v.clone());
                    let v = v.as_variant().unwrap_or(v);
                    let Some(app) = weak.upgrade() else { return };
                    match v.get::<u32>() {
                        Some(1) => app.set_palette(&theme::LIITUTAULU),
                        Some(2) => app.set_palette(&theme::PAPERI),
                        _ => {}
                    }
                }
            };
            let a = apply.clone();
            proxy.call(
                "ReadOne",
                Some(&("org.freedesktop.appearance", "color-scheme").to_variant()),
                gio::DBusCallFlags::NONE,
                2000,
                gio::Cancellable::NONE,
                move |r| {
                    if let Ok(v) = r {
                        if let Some(inner) = v.try_child_value(0) {
                            a(&inner);
                        }
                    }
                },
            );
            proxy.connect_local("g-signal", false, move |args| {
                let name = args.get(2).and_then(|v| v.get::<String>().ok());
                let params = args.get(3).and_then(|v| v.get::<glib::Variant>().ok());
                if let (Some(name), Some(p)) = (name, params) {
                    let ns = p.try_child_value(0).and_then(|v| v.get::<String>());
                    let key = p.try_child_value(1).and_then(|v| v.get::<String>());
                    if name == "SettingChanged" && ns.as_deref() == Some("org.freedesktop.appearance") && key.as_deref() == Some("color-scheme") {
                        if let Some(v) = p.try_child_value(2) {
                            apply(&v);
                        }
                    }
                }
                None
            });
            // Proxy elää signaalin ajan
            std::mem::forget(proxy);
        },
    );
}

fn apply_theme(config: &Config, palette: &Palette, provider: &gtk::CssProvider) -> Option<sourceview5::StyleScheme> {
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(palette.dark);
        // Ilman D-Busia (esim. kontissa) GTK ei saa työpöydän nappiasetusta ja näyttää
        // pelkän sulkemisnapin. Hostilla työpöydän asetus pysyy voimassa.
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            settings.set_gtk_decoration_layout(Some("menu:minimize,maximize,close"));
        }
    }
    let _ = config;
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    let sm = sourceview5::StyleSchemeManager::default();
    if let Some(dir) = theme::install_schemes() {
        sm.prepend_search_path(&dir.to_string_lossy());
    }
    sm.scheme(palette.id)
        .or_else(|| sm.scheme(if palette.dark { "Adwaita-dark" } else { "Adwaita" }))
}

pub fn run_server(started: Instant) -> ExitCode {
    let config = Config::load().unwrap_or_else(|e| {
        eprintln!("liitu: asetukset: {e}");
        Config::default()
    });

    // SIGTERM/SIGINT/SIGHUP estetään kaikista säikeistä (asetetaan ennen säikeiden
    // luontia, jotta ne perivät maskin) ja käsitellään yhdessä säikeessä.
    let signals = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, sig);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };

    // Socketit sidotaan ennen GTK:n alustusta: odottava asiakas pääsee jonoon heti.
    let (tx, rx) = async_channel::unbounded::<Incoming>();
    let local = crate::client::local_socket_path();
    match server::bind(&local, true) {
        Ok(l) => server::serve(l, Arc::new(Origin::Local), tx.clone()),
        Err(BindError::AlreadyRunning) => return ExitCode::SUCCESS,
        Err(BindError::Io(e)) => {
            eprintln!("liitu: {}: {e}", local.display());
            return ExitCode::FAILURE;
        }
    }
    let mut socket_paths = vec![local];
    for remote in &config.remote {
        let origin = match remote.origin() {
            Ok(o) => o,
            Err(e) => {
                eprintln!("liitu: {e}");
                continue;
            }
        };
        let path = remote.socket_dir().join("liitu.sock");
        match server::bind(&path, false) {
            Ok(l) => {
                server::serve(l, Arc::new(origin), tx.clone());
                socket_paths.push(path);
            }
            Err(BindError::AlreadyRunning) => eprintln!("liitu: {} on jo käytössä", path.display()),
            Err(BindError::Io(e)) => eprintln!("liitu: {}: {e}", path.display()),
        }
    }
    drop(tx);

    // Signaalin tullessa: poista socketit ja lopeta.
    let paths = socket_paths.clone();
    std::thread::spawn(move || {
        let mut sig = 0;
        unsafe { libc::sigwait(&signals, &mut sig) };
        server::cleanup(&paths);
        std::process::exit(128 + sig);
    });

    let gtk_app = gtk::Application::builder()
        .application_id("io.github.liitu")
        // Ei D-Bus-uniikkiutta: oma socket hoitaa sen, ja se toimii myös konttien yli.
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();

    let app_cell: Rc<RefCell<Option<Rc<App>>>> = Rc::new(RefCell::new(None));
    let cell = app_cell.clone();
    let rx_cell = RefCell::new(Some(rx));
    gtk_app.connect_startup(move |gapp| {
        let config = Config::load().unwrap_or_default();
        crate::i18n::init(config.language.as_deref());
        gtk::Window::set_default_icon_name("io.github.liitu");
        let palette = pick_palette(&config);
        let blame_mode = BlameMode::parse(config.blame.as_deref().unwrap_or("line"));
        let font_size = config.font_size.unwrap_or(11.0).clamp(6.0, 48.0);
        let app = Rc::new(App {
            gtk_app: gapp.clone(),
            windows: RefCell::new(Vec::new()),
            scheme: RefCell::new(None),
            palette: std::cell::Cell::new(palette),
            css: gtk::CssProvider::new(),
            font_size: std::cell::Cell::new(font_size),
            blame_mode: std::cell::Cell::new(blame_mode),
            config,
            hold: RefCell::new(Some(gapp.hold())),
            started,
        });
        *app.scheme.borrow_mut() = apply_theme(&app.config, app.palette(), &app.css);
        app.apply_css();
        if app.config.theme.as_deref() == Some("auto") {
            follow_desktop_theme(&app);
        }

        let accels: &[(&str, &[&str])] = &[
            ("win.new-tab", &["<Control>n"]),
            ("win.quick-open", &["<Control>p"]),
            ("win.open", &["<Control>o"]),
            ("win.find-in-project", &["<Control><Shift>f"]),
            ("win.goto-symbol", &["<Control>r"]),
            ("win.settings", &["<Control>comma"]),
            ("win.focus-sidebar", &["<Control><Shift>e"]),
            ("win.open-folder", &["<Control><Shift>o"]),
            ("win.save", &["<Control>s"]),
            ("win.save-as", &["<Control><Shift>s"]),
            ("win.close-tab", &["<Control>w"]),
            ("win.find", &["<Control>f"]),
            ("win.zoom-in", &["<Control>plus", "<Control>equal", "<Control>KP_Add"]),
            ("win.zoom-out", &["<Control>minus", "<Control>KP_Subtract"]),
            ("win.zoom-reset", &["<Control>0", "<Control>KP_0"]),
            ("win.toggle-wrap", &["<Alt>z"]),
            ("win.replace", &["<Control>h"]),
            ("win.replace-in-project", &["<Control><Shift>h"]),
            ("win.preview", &["<Control><Shift>v"]),
            ("win.toggle-sidebar", &["<Control>b"]),
            ("win.clear-highlights", &["<Control><Shift>Escape"]),
            ("win.cycle-blame", &["<Control><Alt>b"]),
            ("win.toggle-minimap", &["<Control><Shift>m"]),
            ("win.show-diff", &["<Control><Alt>d"]),
            ("win.peek-change", &["<Control><Alt>c"]),
            ("win.next-change", &["F8"]),
            ("win.prev-change", &["<Shift>F8"]),
            ("app.quit", &["<Control>q"]),
        ];
        for (action, keys) in accels {
            gapp.set_accels_for_action(action, keys);
        }
        let quit = gio::SimpleAction::new("quit", None);
        let weak = Rc::downgrade(&app);
        quit.connect_activate(move |_, _| {
            if let Some(app) = weak.upgrade() {
                let windows = app.windows.borrow().clone();
                for w in windows {
                    w.window.close();
                }
            }
        });
        gapp.add_action(&quit);

        // Pyynnöt socketeista pääsäikeelle
        if let Some(rx) = rx_cell.borrow_mut().take() {
            let weak = Rc::downgrade(&app);
            glib::spawn_future_local(async move {
                while let Ok(inc) = rx.recv().await {
                    let Some(app) = weak.upgrade() else { break };
                    let resp = match app.handle(&inc.origin, inc.req) {
                        Ok(v) => Response::ok(v),
                        Err(e) => Response::err(e),
                    };
                    let _ = inc.reply.send(resp);
                }
            });
        }

        // Jos pyyntöä ei tule (esim. asiakas kuoli), älä jää taustalle.
        let weak = Rc::downgrade(&app);
        glib::timeout_add_local_once(Duration::from_secs(10), move || {
            if let Some(app) = weak.upgrade() {
                app.hold.borrow_mut().take();
            }
        });
        *cell.borrow_mut() = Some(app);
    });
    gtk_app.connect_activate(|_| {});
    let paths = socket_paths.clone();
    gtk_app.connect_shutdown(move |_| server::cleanup(&paths));

    let code = gtk_app.run_with_args::<&str>(&[]);
    server::cleanup(&socket_paths);
    drop(app_cell);
    if code == glib::ExitCode::SUCCESS { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
