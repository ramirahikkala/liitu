//! liitu-html: HTML-esikatselu omana prosessinaan.
//!
//! Erillinen binääri, jotta itse editori ei linkitä WebKitiä (hidastaisi
//! käynnistystä). Lataa tiedoston uudelleen aina, kun se tallennetaan.

use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use webkit6::prelude::*;

fn main() -> glib::ExitCode {
    let Some(arg) = std::env::args_os().nth(1) else {
        eprintln!("käyttö: liitu-html TIEDOSTO.html");
        return glib::ExitCode::FAILURE;
    };
    let file = gio::File::for_path(std::path::absolute(&arg).unwrap_or_else(|_| arg.into()));

    let app = gtk::Application::builder()
        .application_id("io.github.liitu.Html")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| {
        let view = webkit6::WebView::new();
        if let Some(settings) = WebViewExt::settings(&view) {
            settings.set_allow_file_access_from_file_urls(false);
            settings.set_allow_universal_access_from_file_urls(false);
        }
        view.load_uri(&file.uri());

        let name = file.basename().map(|b| b.display().to_string()).unwrap_or_default();
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title(format!("{name} — liitu-esikatselu"))
            .default_width(1000)
            .default_height(800)
            .child(&view)
            .build();

        // Uudelleenlataus tallennettaessa (debounce: editori voi kirjoittaa useassa osassa).
        match file.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) {
            Ok(monitor) => {
                let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
                let v = view.clone();
                monitor.connect_changed(move |_, _, _, event| {
                    if !matches!(
                        event,
                        gio::FileMonitorEvent::ChangesDoneHint | gio::FileMonitorEvent::Created
                    ) {
                        return;
                    }
                    if let Some(id) = pending.borrow_mut().take() {
                        id.remove();
                    }
                    let (v, p) = (v.clone(), pending.clone());
                    let id = glib::timeout_add_local_once(Duration::from_millis(100), move || {
                        p.borrow_mut().take();
                        v.reload();
                    });
                    *pending.borrow_mut() = Some(id);
                });
                // Monitori pidetään elossa ikkunan ajan.
                window.connect_destroy(move |_| {
                    monitor.cancel();
                });
            }
            Err(e) => eprintln!("liitu-html: tiedoston seuranta ei toimi: {e}"),
        }
        window.present();
    });
    app.run_with_args::<&str>(&[])
}
