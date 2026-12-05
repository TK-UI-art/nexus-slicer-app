//! Modell-Bibliothek: MakerWorld, Printables und Thingiverse in einer eingebetteten Webseite.
//!
//! Es wird nichts ausgelesen oder nachgebaut: Die Seiten laufen wie im Browser, der Nutzer meldet sich
//! dort selbst an. Nexus fängt nur ab, was die Seite ohnehin an ein Programm übergibt:
//! - Downloads (.3mf/.stl/.zip) landen im eigenen Download-Ordner und dann auf der Platte;
//! - Links „In Bambu Studio / OrcaSlicer / PrusaSlicer öffnen“ (`bambustudio://open?file=…` usw.)
//!   werden wie in diesen Programmen geladen.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::webview::{DownloadEvent, PageLoadEvent, WebviewBuilder};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, WebviewUrl};

const LABEL: &str = "bibliothek";
/// Wie Safari, damit die Seiten die volle Fassung liefern.
const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Safari/605.1.15";

#[derive(Default)]
pub struct BibliothekState {
    /// Download-URL → Zielpfad (macOS meldet den Pfad am Ende nicht zurück).
    ziele: Mutex<HashMap<String, (PathBuf, Arc<AtomicBool>)>>,
    /// Hält gleichzeitige Aufrufe (z. B. Größenänderung beim Öffnen) vom doppelten Anlegen ab.
    sperre: tokio::sync::Mutex<()>,
}

#[derive(Serialize, Clone)]
struct Datei {
    pfad: String,
}

/// Fortschritt eines Downloads für die Leiste über der Bibliothek.
#[derive(Serialize, Clone)]
struct Fortschritt {
    name: String,
    geladen: u64,
    /// Gesamtgröße, falls der Server sie nennt.
    gesamt: Option<u64>,
    sekunden: f32,
    fertig: bool,
}

#[derive(Serialize, Clone)]
struct Seite {
    url: String,
}

#[derive(Serialize, Clone)]
struct Meldung {
    text: String,
    fehler: bool,
}

fn download_dir() -> PathBuf {
    let d = crate::app_dir().join("downloads");
    let _ = fs::create_dir_all(&d);
    d
}

/// Zielpfad für einen Download: eigener Ordner je Download, damit der Dateiname (und damit der
/// Modellname) sauber bleibt.
fn ziel_fuer(url: &url::Url) -> PathBuf {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let ordner = download_dir().join(t.to_string());
    let _ = fs::create_dir_all(&ordner);
    ordner.join(dateiname(url))
}

/// Dateiname aus der URL, ohne Pfadanteile und Sonderzeichen.
fn dateiname(url: &url::Url) -> String {
    let roh = url.path_segments().and_then(|mut s| s.next_back()).unwrap_or("download");
    let roh = percent_decode(roh);
    let sauber: String = roh.chars().map(|c| if c.is_alphanumeric() || "._- ()".contains(c) { c } else { '_' }).collect();
    let sauber = sauber.trim_matches(['.', ' ']).to_string();
    if sauber.is_empty() {
        "download".into()
    } else {
        sauber
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Gibt einer Datei die passende Endung nach ihrem Inhalt (3MF, STL, Zip). `None`: kein Modell.
pub fn mit_endung(p: &Path) -> Option<PathBuf> {
    let name = p.file_name()?.to_string_lossy().to_ascii_lowercase();
    if name.ends_with(".stl") || name.ends_with(".3mf") || name.ends_with(".zip") {
        return Some(p.to_path_buf());
    }
    let mut kopf = [0u8; 512];
    let n = fs::File::open(p).ok()?.read(&mut kopf).ok()?;
    let kopf = &kopf[..n];
    let endung = if kopf.starts_with(b"PK") {
        let f = fs::File::open(p).ok()?;
        let zip = zip::ZipArchive::new(f).ok()?;
        if zip.file_names().any(|n| n.eq_ignore_ascii_case("3D/3dmodel.model")) {
            "3mf"
        } else {
            "zip"
        }
    } else if kopf.len() >= 84 || kopf.starts_with(b"solid") {
        // ASCII-STL beginnt mit „solid“; Binär-STL hat 80 Byte Kopf + Anzahl – grob über die Länge prüfen.
        let laenge = fs::metadata(p).ok()?.len();
        let ascii = kopf.starts_with(b"solid") && kopf.windows(5).any(|w| w == b"facet");
        let binaer = laenge >= 84 && {
            let n = u32::from_le_bytes(fs::read(p).ok()?.get(80..84)?.try_into().ok()?) as u64;
            84 + n * 50 == laenge
        };
        if ascii || binaer {
            "stl"
        } else {
            return None;
        }
    } else {
        return None;
    };
    let neu = p.with_file_name(format!("{}.{endung}", p.file_name()?.to_string_lossy()));
    fs::rename(p, &neu).ok()?;
    Some(neu)
}

/// Gesamtgröße einer Datei erfragen: erst HEAD, sonst ein Byte per Range (signierte Links erlauben oft nur GET).
fn gesamtgroesse(url: &str) -> Option<u64> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(6)).build();
    if let Ok(r) = agent.head(url).set("User-Agent", UA).call() {
        if let Some(n) = r.header("Content-Length").and_then(|v| v.parse().ok()).filter(|&n: &u64| n > 0) {
            return Some(n);
        }
    }
    let r = agent.get(url).set("User-Agent", UA).set("Range", "bytes=0-0").call().ok()?;
    r.header("Content-Range").and_then(|v| v.rsplit('/').next()).and_then(|v| v.parse().ok())
}

fn ordner_groesse(ordner: &Path) -> u64 {
    fs::read_dir(ordner).map(|it| it.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()).unwrap_or(0)
}

/// Beobachtet einen Download der Webseite: Größe der Datei im eigenen Ordner, alle 0,3 s gemeldet.
fn beobachte(app: AppHandle, url: String, ziel: PathBuf, fertig: Arc<AtomicBool>) {
    let name = ziel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let gesamt: Arc<Mutex<Option<u64>>> = Arc::default();
    {
        let g = gesamt.clone();
        std::thread::spawn(move || *g.lock().unwrap() = gesamtgroesse(&url));
    }
    std::thread::spawn(move || {
        let start = Instant::now();
        let ordner = ziel.parent().map(Path::to_path_buf).unwrap_or_default();
        while !fertig.load(Ordering::Relaxed) && start.elapsed() < Duration::from_secs(3600) {
            let _ = app.emit_to(
                "main",
                "bibliothek-fortschritt",
                Fortschritt { name: name.clone(), geladen: ordner_groesse(&ordner), gesamt: *gesamt.lock().unwrap(), sekunden: start.elapsed().as_secs_f32(), fertig: false },
            );
            std::thread::sleep(Duration::from_millis(300));
        }
        let n = ordner_groesse(&ordner);
        let _ = app.emit_to("main", "bibliothek-fortschritt", Fortschritt { name, geladen: n, gesamt: Some(n), sekunden: start.elapsed().as_secs_f32(), fertig: true });
    });
}

fn melde(app: &AppHandle, text: impl Into<String>, fehler: bool) {
    let _ = app.emit_to("main", "bibliothek-meldung", Meldung { text: text.into(), fehler });
}

fn fertig(app: &AppHandle, pfad: &Path) {
    match mit_endung(pfad) {
        Some(p) => {
            let _ = app.emit_to("main", "bibliothek-datei", Datei { pfad: p.to_string_lossy().into_owned() });
        }
        None => melde(app, "Heruntergeladen, aber keine STL-, 3MF- oder Zip-Datei – nicht auf die Platte gelegt.", true),
    }
}

/// Lädt die Datei eines „In Slicer öffnen“-Links selbst herunter.
fn lade_link(app: AppHandle, datei: String) {
    std::thread::spawn(move || {
        let Ok(url) = url::Url::parse(&datei) else {
            return melde(&app, "Der Link enthält keine gültige Datei-Adresse.", true);
        };
        if url.scheme() != "https" && url.scheme() != "http" {
            return melde(&app, "Der Link verweist nicht auf eine Web-Adresse.", true);
        }
        let ziel = ziel_fuer(&url);
        let name = ziel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let start = Instant::now();
        let antwort = ureq::get(url.as_str()).set("User-Agent", UA).call();
        let ergebnis = antwort.map_err(|e| e.to_string()).and_then(|r| {
            let gesamt: Option<u64> = r.header("Content-Length").and_then(|v| v.parse().ok());
            let mut f = fs::File::create(&ziel).map_err(|e| e.to_string())?;
            let mut leser = r.into_reader().take(1 << 30);
            let mut puffer = vec![0u8; 256 * 1024];
            let (mut geladen, mut gemeldet) = (0u64, Instant::now() - Duration::from_secs(1));
            loop {
                let n = leser.read(&mut puffer).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                std::io::Write::write_all(&mut f, &puffer[..n]).map_err(|e| e.to_string())?;
                geladen += n as u64;
                if gemeldet.elapsed() > Duration::from_millis(250) {
                    gemeldet = Instant::now();
                    let _ = app.emit_to("main", "bibliothek-fortschritt", Fortschritt { name: name.clone(), geladen, gesamt, sekunden: start.elapsed().as_secs_f32(), fertig: false });
                }
            }
            let _ = app.emit_to("main", "bibliothek-fortschritt", Fortschritt { name: name.clone(), geladen, gesamt: Some(geladen), sekunden: start.elapsed().as_secs_f32(), fertig: true });
            Ok(geladen)
        });
        match ergebnis {
            Ok(_) => fertig(&app, &ziel),
            Err(e) => melde(&app, format!("Download fehlgeschlagen: {e}"), true),
        }
    });
}

/// macOS: Tauri rechnet die Lage eingebetteter Webviews vom Fensterrahmen samt Titelleiste,
/// dadurch rutscht die Bibliothek nach oben über die eigene Leiste. Darum hier die Lage aus
/// den Koordinaten der Hauptoberfläche (CSS-Pixel = Punkte) in die des Elternfensters umrechnen.
#[cfg(target_os = "macos")]
fn mac_lage(app: &AppHandle, x: f64, y: f64, w: f64, h: f64) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    let Some(kind) = app.get_webview(LABEL) else { return };
    let app2 = app.clone();
    let _ = kind.with_webview(move |p| unsafe {
        let kind = p.inner() as *mut AnyObject;
        let fenster: *mut AnyObject = msg_send![&*kind, window];
        let eltern: *mut AnyObject = msg_send![&*kind, superview];
        if fenster.is_null() || eltern.is_null() {
            return;
        }
        // Die Hauptoberfläche füllt den Inhaltsbereich des Fensters (unter der Titelleiste) aus.
        let inhalt: *mut AnyObject = msg_send![&*fenster, contentView];
        let ib: NSRect = msg_send![&*inhalt, bounds];
        let gedreht: bool = msg_send![&*inhalt, isFlipped];
        let (w, h) = (w.max(50.0), h.max(50.0));
        let yy = if gedreht { y } else { ib.size.height - y - h };
        let r = NSRect::new(NSPoint::new(x, yy), NSSize::new(w, h));
        let vorher: NSRect = msg_send![&*kind, frame];
        let f: NSRect = msg_send![&*eltern, convertRect: r, fromView: inhalt];
        let _: () = msg_send![&*kind, setFrame: f];
        let eb: NSRect = msg_send![&*eltern, bounds];
        if std::env::var_os("NEXUS_BIB_DEBUG").is_some() || true {
            melde(
                &app2,
                format!(
                    "Lage: css y={y:.0} h={h:.0} | Inhalt h={:.0} | Eltern h={:.0} gleich={} | vorher y={:.0} → neu y={:.0}",
                    ib.size.height, eb.size.height, std::ptr::eq(inhalt, eltern), vorher.origin.y, f.origin.y
                ),
                false,
            );
        }
    });
}
#[cfg(not(target_os = "macos"))]
fn mac_lage(_: &AppHandle, _: f64, _: f64, _: f64, _: f64) {}

/// Zeigt, verbirgt oder steuert die eingebettete Bibliothek.
/// `aktion`: zeigen (mit Lage und optional neuer Adresse), verbergen, zurueck, vor, neu.
#[tauri::command]
pub async fn bibliothek(app: AppHandle, aktion: String, url: Option<String>, x: f64, y: f64, w: f64, h: f64) -> Result<(), String> {
    let st = app.state::<BibliothekState>();
    let _g = st.sperre.lock().await;
    let wv = app.get_webview(LABEL);
    match (aktion.as_str(), wv) {
        ("zeigen", Some(wv)) => {
            wv.set_position(LogicalPosition::new(x, y)).map_err(|e| e.to_string())?;
            wv.set_size(LogicalSize::new(w.max(50.0), h.max(50.0))).map_err(|e| e.to_string())?;
            if let Some(u) = url {
                wv.navigate(u.parse().map_err(|_| "Ungültige Adresse")?).map_err(|e| e.to_string())?;
            }
            mac_lage(&app, x, y, w, h);
            wv.show().map_err(|e| e.to_string())?;
            let _ = wv.set_focus();
        }
        ("zeigen", None) => {
            let start = url.unwrap_or_else(|| "https://makerworld.com/".into());
            let fenster = app.get_window("main").ok_or("Hauptfenster fehlt")?;
            let app_dl = app.clone();
            let app_nav = app.clone();
            let app_seite = app.clone();
            let builder = WebviewBuilder::new(LABEL, WebviewUrl::External(start.parse().map_err(|_| "Ungültige Adresse")?))
                .user_agent(UA);
            // Unter Linux teilen sich alle Webviews sonst einen WebKit-Kontext; dann gewinnt der
            // Download-Handler des Hauptfensters und unser Zielordner/Fortschritt greift nicht.
            #[cfg(target_os = "linux")]
            let builder = builder.data_directory(crate::app_dir().join("bibliothek-web"));
            let builder = builder
                .on_download(move |_wv, ev| {
                    let st = app_dl.state::<BibliothekState>();
                    match ev {
                        DownloadEvent::Requested { url, destination } => {
                            let ziel = ziel_fuer(&url);
                            *destination = ziel.clone();
                            let fertig = Arc::new(AtomicBool::new(false));
                            st.ziele.lock().unwrap().insert(url.to_string(), (ziel.clone(), fertig.clone()));
                            beobachte(app_dl.clone(), url.to_string(), ziel, fertig);
                        }
                        DownloadEvent::Finished { url, path, success } => {
                            let eintrag = st.ziele.lock().unwrap().remove(url.as_str());
                            if let Some((_, f)) = &eintrag {
                                f.store(true, Ordering::Relaxed);
                            }
                            let pfad = path.filter(|p| p.as_os_str().len() > 0).or(eintrag.map(|e| e.0));
                            match (success, pfad) {
                                (true, Some(p)) => fertig(&app_dl, &p),
                                _ => melde(&app_dl, "Download fehlgeschlagen.", true),
                            }
                        }
                        _ => {}
                    }
                    true
                })
                .on_navigation(move |u| {
                    match u.scheme() {
                        "http" | "https" | "about" | "blob" | "data" => true,
                        _ => {
                            // bambustudio://open?file=…, orcaslicer://open?file=…, prusaslicer://open?file=…
                            let datei = u.query_pairs().find(|(k, _)| k == "file").map(|(_, v)| v.into_owned());
                            match datei {
                                Some(d) => lade_link(app_nav.clone(), d),
                                None => melde(&app_nav, format!("Link „{}://…“ wird nicht unterstützt.", u.scheme()), true),
                            }
                            false
                        }
                    }
                })
                .on_page_load(move |_wv, p| {
                    if matches!(p.event(), PageLoadEvent::Finished) {
                        let _ = app_seite.emit_to("main", "bibliothek-seite", Seite { url: p.url().to_string() });
                    }
                });
            fenster.add_child(builder, LogicalPosition::new(x, y), LogicalSize::new(w.max(50.0), h.max(50.0))).map_err(|e| e.to_string())?;
            mac_lage(&app, x, y, w, h);
        }
        ("verbergen", Some(wv)) => wv.hide().map_err(|e| e.to_string())?,
        ("zurueck", Some(wv)) => wv.eval("history.back()").map_err(|e| e.to_string())?,
        ("vor", Some(wv)) => wv.eval("history.forward()").map_err(|e| e.to_string())?,
        ("neu", Some(wv)) => wv.eval("location.reload()").map_err(|e| e.to_string())?,
        (_, None) => {}
        (a, _) => return Err(format!("Unbekannte Aktion {a}")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namen_und_endungen() {
        let u: url::Url = "https://files.printables.com/media/prints/1/stl/Halter%20klein.stl?x=1".parse().unwrap();
        let n = dateiname(&u);
        assert_eq!(n, "Halter klein.stl");
        let u: url::Url = "https://makerworld.com/api/v1/download/".parse().unwrap();
        assert_eq!(dateiname(&u), "download");
        let d = std::env::temp_dir().join(format!("nexus-bib-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let stl = d.join("ohne_endung");
        fs::write(&stl, b"solid x\n facet normal 0 0 1\n outer loop\n vertex 0 0 0\n vertex 1 0 0\n vertex 0 1 0\n endloop\n endfacet\nendsolid x\n").unwrap();
        assert_eq!(mit_endung(&stl).unwrap().extension().unwrap(), "stl");
        let html = d.join("seite");
        fs::write(&html, b"<!doctype html><html>").unwrap();
        assert!(mit_endung(&html).is_none());
        fs::remove_dir_all(&d).unwrap();
    }
}
