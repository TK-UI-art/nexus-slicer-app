pub mod engine;
pub mod bibliothek;
pub mod gcode_compare;
pub mod gcode_preview;
pub mod import3mf;
pub mod mesh;
pub mod schichthoehe;
pub mod schnitt;
pub mod profile;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use engine::orca::{default_nexus_data_dir, OrcaCli};
use engine::{SliceJob, SlicingEngine};
use mesh::{Mesh, Placement};
use profile::{NexusProfile, ProfileSource};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, State};


/// Grundordner der App (macOS: ~/Library/Application Support/Nexus Slicer).
pub fn app_dir() -> PathBuf {
    default_nexus_data_dir().parent().map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir)
}

pub fn profile_dir() -> PathBuf {
    app_dir().join("profile")
}

struct Modell {
    name: String,
    mesh: Mesh,
}

#[derive(Default)]
struct AppState {
    modelle: Mutex<HashMap<u32, Modell>>,
    naechste_id: Mutex<u32>,
    /// Zuletzt erzeugte Vorschau (Pfad, Binärdaten), damit nicht doppelt gelesen wird.
    vorschau: Mutex<Option<(PathBuf, Vec<u8>)>>,
}

fn fehler(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Kurze Info für die Oberfläche; bestätigt, dass Webview und Rust-Backend reden.
#[tauri::command]
fn app_info() -> String {
    format!("Version {} · {} / {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH)
}

#[derive(Serialize)]
struct EngineStatus {
    gefunden: bool,
    pfad: Option<String>,
    meldung: String,
}

/// Prüft, ob OrcaSlicer installiert ist.
#[tauri::command]
fn engine_status() -> EngineStatus {
    match OrcaCli::locate() {
        Ok(cli) => EngineStatus { gefunden: true, pfad: Some(cli.binary.display().to_string()), meldung: "OrcaSlicer gefunden".into() },
        Err(e) => EngineStatus { gefunden: false, pfad: None, meldung: e.to_string() },
    }
}

// ---------------------------------------------------------------- Profile

/// Aus den OrcaSlicer-Quellen erzeugt (tools/orca_schema.py): alle Optionen und der Seitenaufbau.
const ORCA_EINSTELLUNGEN: &str = include_str!("../orca/orca-einstellungen.json");
/// Drucker-, Prozess- und Filamentprofile aller Hersteller mit Zuordnung.
const ORCA_KATALOG: &str = include_str!("../orca/orca-katalog.json");
/// Standardprofil beim ersten Start.
const STANDARD_PROFIL: &str = include_str!("../../profiles/bambu-a1-mini.toml");

#[tauri::command]
fn orca_einstellungen() -> &'static str {
    ORCA_EINSTELLUNGEN
}

#[tauri::command]
fn orca_katalog() -> &'static str {
    ORCA_KATALOG
}

#[derive(Serialize)]
struct ProfilEintrag {
    name: String,
    pfad: String,
    basis: Option<profile::Basis>,
    fehler: Option<String>,
}

fn profil_pfade() -> Result<Vec<PathBuf>, String> {
    let dir = profile_dir();
    fs::create_dir_all(&dir).map_err(fehler)?;
    let mut pfade: Vec<PathBuf> = fs::read_dir(&dir)
        .map_err(fehler)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    pfade.sort();
    Ok(pfade)
}

/// Alle Profile im Profilordner; legt beim ersten Mal das Standardprofil an.
#[tauri::command]
fn profile_liste() -> Result<Vec<ProfilEintrag>, String> {
    let mut pfade = profil_pfade()?;
    if pfade.is_empty() {
        let p = profile_dir().join("bambu-a1-mini.toml");
        fs::write(&p, STANDARD_PROFIL).map_err(fehler)?;
        pfade.push(p);
    }
    Ok(pfade
        .iter()
        .map(|p| match NexusProfile::load(p) {
            Ok(n) => ProfilEintrag { name: n.name.clone(), pfad: p.display().to_string(), basis: Some(n.basis()), fehler: None },
            Err(e) => ProfilEintrag {
                name: p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                pfad: p.display().to_string(),
                basis: None,
                fehler: Some(e.to_string()),
            },
        })
        .collect())
}

#[derive(Serialize)]
struct ProfilDetails {
    name: String,
    basis: profile::Basis,
    aenderungen: profile::Aenderungen,
}

#[tauri::command]
fn profil_details(pfad: String) -> Result<ProfilDetails, String> {
    let p = NexusProfile::load(Path::new(&pfad)).map_err(fehler)?;
    Ok(ProfilDetails { name: p.name.clone(), basis: p.basis(), aenderungen: p.aenderungen().map_err(fehler)? })
}

/// Dateiname aus einem Profilnamen (ohne Sonderzeichen, eindeutig im Profilordner).
fn neuer_profilpfad(name: &str) -> PathBuf {
    let slug: String = name
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'ä' => 'a',
            'ö' => 'o',
            'ü' => 'u',
            'ß' => 's',
            c if c.is_ascii_alphanumeric() => c,
            _ => '-',
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = if slug.is_empty() { "profil".to_string() } else { slug };
    let dir = profile_dir();
    let mut p = dir.join(format!("{slug}.toml"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{slug}-{n}.toml"));
        n += 1;
    }
    p
}

/// Speichert ein Profil. Ohne `pfad` wird eine neue Datei angelegt.
#[tauri::command]
fn profil_speichern(pfad: Option<String>, name: String, basis: profile::Basis, aenderungen: profile::Aenderungen) -> Result<String, String> {
    let ziel = match pfad {
        Some(p) => PathBuf::from(p),
        None => neuer_profilpfad(&name),
    };
    NexusProfile::from_parts(&name, &basis, &aenderungen).map_err(fehler)?.save(&ziel).map_err(fehler)?;
    Ok(ziel.display().to_string())
}

#[tauri::command]
fn profil_loeschen(pfad: String) -> Result<(), String> {
    let p = PathBuf::from(&pfad);
    if p.parent() != Some(profile_dir().as_path()) {
        return Err("Nur Profile im Profilordner können gelöscht werden".into());
    }
    fs::remove_file(p).map_err(fehler)
}

/// Kopiert eine Profildatei in den Profilordner (nach Prüfung).
#[tauri::command]
fn profil_importieren(pfad: String) -> Result<String, String> {
    let src = PathBuf::from(&pfad);
    NexusProfile::load(&src).map_err(fehler)?;
    let dir = profile_dir();
    fs::create_dir_all(&dir).map_err(fehler)?;
    let ziel = dir.join(src.file_name().ok_or("Ungültiger Dateiname")?);
    fs::copy(&src, &ziel).map_err(fehler)?;
    Ok(ziel.display().to_string())
}

#[tauri::command]
fn profilordner() -> String {
    profile_dir().display().to_string()
}

/// Vollständige Werte der Basisprofile, von Orca aufgelöst und zwischengespeichert.
#[tauri::command]
async fn orca_basis(basis: profile::Basis) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use std::hash::{Hash, Hasher};
        let cli = OrcaCli::locate().map_err(fehler)?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (&basis.maschine, &basis.prozess, &basis.filament, cli.binary.display().to_string()).hash(&mut h);
        if let Ok(m) = fs::metadata(&cli.binary).and_then(|m| m.modified()) {
            m.hash(&mut h);
        }
        let cache = app_dir().join("orca-basis").join(format!("{:016x}.json", h.finish()));
        if let Ok(text) = fs::read_to_string(&cache) {
            if let Ok(serde_json::Value::Object(m)) = serde_json::from_str(&text) {
                return Ok(m);
            }
        }
        let profil = NexusProfile::from_parts("Nexus Basis", &basis, &profile::Aenderungen::default()).map_err(fehler)?;
        let m = cli.resolve(&ProfileSource::Nexus(profil), &app_dir().join("aufloesen")).map_err(fehler)?;
        if let Some(d) = cache.parent() {
            let _ = fs::create_dir_all(d);
        }
        let _ = fs::write(&cache, serde_json::to_string(&m).unwrap_or_default());
        Ok(m)
    })
    .await
    .map_err(fehler)?
}

// ---------------------------------------------------------------- Modelle

#[derive(Serialize)]
#[derive(Clone)]
struct ModellInfo {
    id: u32,
    name: String,
    groesse: [f32; 3],
    dreiecke: usize,
}

fn neue_id(state: &AppState) -> u32 {
    let mut n = state.naechste_id.lock().unwrap();
    *n += 1;
    *n
}

fn registrieren(state: &AppState, name: String, mesh: Mesh) -> ModellInfo {
    let id = neue_id(state);
    let info = ModellInfo { id, name: name.clone(), groesse: mesh.bounds().map(|b| b.size()).unwrap_or_default(), dreiecke: mesh.triangles.len() };
    state.modelle.lock().unwrap().insert(id, Modell { name, mesh });
    info
}

#[derive(Serialize)]
struct ImportTeilAntwort {
    info: ModellInfo,
    name: String,
    typ: String,
    einstellungen: BTreeMap<String, String>,
    /// Lage relativ zur Mitte des Hauptnetzes (wie die Ansicht Teile führt).
    x: f32,
    y: f32,
    z: f32,
}

#[derive(Serialize)]
struct ImportObjektAntwort {
    info: ModellInfo,
    platte: usize,
    einstellungen: BTreeMap<String, String>,
    /// Mitte des Hauptnetzes in der Quelldatei (die Oberfläche zentriert jede Platte neu).
    x: f32,
    y: f32,
    stuetzen: Vec<(u32, u8)>,
    naht: Vec<(u32, u8)>,
    teile: Vec<ImportTeilAntwort>,
}

#[derive(Serialize)]
struct ImportAntwort {
    objekte: Vec<ImportObjektAntwort>,
    platten: usize,
    mehrfarbig: bool,
    bemalung_vereinfacht: bool,
}

fn liste(v: &Option<Vec<u8>>) -> Vec<(u32, u8)> {
    v.as_ref().map(|v| v.iter().enumerate().filter(|(_, &z)| z != 0).map(|(i, &z)| (i as u32, z)).collect()).unwrap_or_default()
}

/// Importiert eine Projekt-3MF aus Bambu Studio / OrcaSlicer mit Teilen, Einstellungen und Platten.
/// `null`, wenn die Datei keine Projektangaben hat (dann als einfaches Modell laden).
#[tauri::command]
async fn modell_importieren(pfad: String, state: State<'_, AppState>) -> Result<Option<ImportAntwort>, String> {
    let p = PathBuf::from(&pfad);
    let projekt = tauri::async_runtime::spawn_blocking(move || fs::read(&p).map_err(fehler).and_then(|b| import3mf::lies_projekt(&b).map_err(fehler)))
        .await
        .map_err(fehler)??;
    let Some(projekt) = projekt else { return Ok(None) };
    let verschiebe = |m: &mesh::Mesh, d: [f32; 3]| {
        let mut n = mesh::Mesh::default();
        n.append(m, &mesh::Matrix([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [-d[0], -d[1], -d[2]]]));
        n
    };
    let mut objekte = Vec::new();
    for o in projekt.objekte {
        let mut teile = o.teile.into_iter();
        let Some(haupt) = teile.next() else { continue };
        let Some(b) = haupt.mesh.bounds() else { continue };
        let (cx, cy, z0) = ((b.min[0] + b.max[0]) / 2.0, (b.min[1] + b.max[1]) / 2.0, b.min[2]);
        let hz = (b.max[2] - b.min[2]) / 2.0;
        let info = registrieren(&state, o.name.clone(), verschiebe(&haupt.mesh, [cx, cy, z0]));
        let mut antwort_teile = Vec::new();
        for t in teile {
            let Some(tb) = t.mesh.bounds() else { continue };
            let (tx, ty, tz0) = ((tb.min[0] + tb.max[0]) / 2.0, (tb.min[1] + tb.max[1]) / 2.0, tb.min[2]);
            let thz = (tb.max[2] - tb.min[2]) / 2.0;
            let tinfo = registrieren(&state, t.name.clone(), verschiebe(&t.mesh, [tx, ty, tz0]));
            antwort_teile.push(ImportTeilAntwort {
                info: tinfo,
                name: t.name,
                typ: t.typ,
                einstellungen: t.einstellungen,
                x: tx - cx,
                y: ty - cy,
                z: (tz0 + thz) - (z0 + hz),
            });
        }
        objekte.push(ImportObjektAntwort {
            info,
            platte: o.platte,
            einstellungen: o.einstellungen,
            x: cx,
            y: cy,
            stuetzen: liste(&haupt.stuetzen),
            naht: liste(&haupt.naht),
            teile: antwort_teile,
        });
    }
    Ok(Some(ImportAntwort { objekte, platten: projekt.platten, mehrfarbig: projekt.mehrfarbig, bemalung_vereinfacht: projekt.bemalung_vereinfacht }))
}

/// Entpackt STL/3MF/OBJ-Dateien aus einem Zip (z. B. „alle Dateien“ von Thingiverse) in einen eigenen Ordner.
#[tauri::command]
fn zip_entpacken(pfad: String) -> Result<Vec<String>, String> {
    let datei = fs::File::open(&pfad).map_err(fehler)?;
    let mut zip = zip::ZipArchive::new(datei).map_err(fehler)?;
    let ziel = app_dir().join("downloads").join(format!("zip-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)));
    fs::create_dir_all(&ziel).map_err(fehler)?;
    let mut raus = Vec::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(fehler)?;
        // Nur Dateinamen übernehmen (keine Pfade aus dem Archiv), nur Modellformate.
        let Some(name) = f.enclosed_name().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())) else { continue };
        let klein = name.to_ascii_lowercase();
        if !(klein.ends_with(".stl") || klein.ends_with(".3mf")) || name.starts_with("._") {
            continue;
        }
        let p = ziel.join(&name);
        let mut aus = fs::File::create(&p).map_err(fehler)?;
        std::io::copy(&mut f, &mut aus).map_err(fehler)?;
        raus.push(p.to_string_lossy().into_owned());
    }
    raus.sort();
    Ok(raus)
}

#[tauri::command]
async fn modell_laden(pfad: String, state: State<'_, AppState>) -> Result<ModellInfo, String> {
    let path = PathBuf::from(&pfad);
    let mesh = tauri::async_runtime::spawn_blocking(move || mesh::load(&path)).await.map_err(fehler)?.map_err(fehler)?;
    let name = Path::new(&pfad).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Modell".into());
    Ok(registrieren(&state, name, mesh))
}

/// Legt eine Kopie eines geladenen Modells an (gleiche Geometrie, neue ID).
#[tauri::command]
fn modell_kopieren(id: u32, state: State<'_, AppState>) -> Result<ModellInfo, String> {
    let (name, mesh) = {
        let modelle = state.modelle.lock().unwrap();
        let m = modelle.get(&id).ok_or("Modell nicht gefunden")?;
        (m.name.clone(), m.mesh.clone())
    };
    Ok(registrieren(&state, name, mesh))
}

/// Dreiecke des Modells als f32-Positionen (9 je Dreieck), binär.
#[tauri::command]
fn modell_geometrie(id: u32, state: State<'_, AppState>) -> Result<tauri::ipc::Response, String> {
    let modelle = state.modelle.lock().unwrap();
    let m = modelle.get(&id).ok_or("Modell nicht gefunden")?;
    let bytes: Vec<u8> = m.mesh.flat_positions().iter().flat_map(|v| v.to_le_bytes()).collect();
    Ok(tauri::ipc::Response::new(bytes))
}

#[derive(Serialize)]
struct SchnittTeil {
    info: ModellInfo,
    /// Mitte der Hälfte auf der Platte (Weltkoordinaten), damit sie dort bleibt, wo sie war.
    x: f32,
    y: f32,
    oben: bool,
}

#[derive(Serialize)]
struct SchnittAntwort {
    teile: Vec<SchnittTeil>,
    dicht: bool,
}

/// Schneidet ein Modell (mit seiner Lage) waagrecht in der Höhe `z` (Plattenkoordinaten).
#[tauri::command]
fn schneiden(id: u32, matrix: [f32; 12], z: f32, state: State<'_, AppState>) -> Result<SchnittAntwort, String> {
    let (name, m) = {
        let modelle = state.modelle.lock().unwrap();
        let m = modelle.get(&id).ok_or("Modell nicht gefunden")?;
        (m.name.clone(), m.mesh.clone())
    };
    let v = matrix;
    let lage = mesh::Matrix([[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]], [v[9], v[10], v[11]]]);
    let s = schnitt::schneide(&m, &lage, z).ok_or("Die Schnittebene trifft das Modell nicht.")?;
    let mut teile = Vec::new();
    for (mut netz, oben, zusatz) in [(s.unten, false, "unten"), (s.oben, true, "oben")] {
        let Some(b) = netz.bounds() else { continue };
        let (x, y) = ((b.min[0] + b.max[0]) / 2.0, (b.min[1] + b.max[1]) / 2.0);
        netz.normalize();
        let info = registrieren(&state, format!("{name} ({zusatz})"), netz);
        teile.push(SchnittTeil { info, x, y, oben });
    }
    Ok(SchnittAntwort { teile, dicht: s.dicht })
}

fn matrix_aus(v: [f32; 12]) -> mesh::Matrix {
    mesh::Matrix([[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]], [v[9], v[10], v[11]]])
}

/// Adaptive Schichthöhe für ein Modell in seiner Lage (wie Orcas „Adaptiv“).
#[tauri::command]
fn schichthoehe_adaptiv(id: u32, matrix: [f32; 12], parameter: schichthoehe::Parameter, qualitaet: f32, state: State<'_, AppState>) -> Result<Vec<f64>, String> {
    let modelle = state.modelle.lock().unwrap();
    let m = modelle.get(&id).ok_or("Modell nicht gefunden")?;
    Ok(schichthoehe::adaptiv(&m.mesh, &matrix_aus(matrix), parameter, qualitaet))
}

/// Glättet ein Schichthöhenprofil (wie Orcas „Glätten“).
#[tauri::command]
fn schichthoehe_glaetten(profil: Vec<f64>, parameter: schichthoehe::Parameter, radius: u32, min_behalten: bool) -> Vec<f64> {
    schichthoehe::glaetten(&profil, parameter, radius, min_behalten)
}

#[derive(Serialize)]
struct Unterteilt {
    info: ModellInfo,
    /// Für jedes neue Dreieck das ursprüngliche (zum Übertragen der Bemalung).
    herkunft: Vec<u32>,
}

/// Verfeinert das Netz eines Modells (zum feineren Malen); die Nummer bleibt gleich.
#[tauri::command]
async fn unterteilen(id: u32, max_kante: f32, state: State<'_, AppState>) -> Result<Unterteilt, String> {
    let (name, mesh) = {
        let modelle = state.modelle.lock().unwrap();
        let m = modelle.get(&id).ok_or("Modell nicht gefunden")?;
        (m.name.clone(), m.mesh.clone())
    };
    let (neu, herkunft) = tauri::async_runtime::spawn_blocking(move || mesh::unterteile(&mesh, max_kante, 1_500_000)).await.map_err(fehler)?;
    let info = ModellInfo { id, name: name.clone(), groesse: neu.bounds().map(|b| b.size()).unwrap_or_default(), dreiecke: neu.triangles.len() };
    state.modelle.lock().unwrap().insert(id, Modell { name, mesh: neu });
    Ok(Unterteilt { info, herkunft })
}

/// Erzeugt einen Grundkörper (Würfel, Zylinder, Kugel) als Modell, z. B. für Modifier.
#[tauri::command]
fn grundkoerper(art: String, groesse: f32, name: String, state: State<'_, AppState>) -> Result<ModellInfo, String> {
    let mesh = mesh::grundkoerper(&art, groesse).ok_or_else(|| format!("Unbekannter Körper: {art}"))?;
    Ok(registrieren(&state, name, mesh))
}

#[tauri::command]
fn modell_entfernen(id: u32, state: State<'_, AppState>) {
    state.modelle.lock().unwrap().remove(&id);
}

// ---------------------------------------------------------------- Slicen

#[derive(Deserialize)]
struct PlattenObjekt {
    id: u32,
    platzierung: Placement,
    /// Eigene Orca-Einstellungen nur für dieses Objekt.
    #[serde(default)]
    einstellungen: BTreeMap<String, String>,
    #[serde(default)]
    teile: Vec<PlattenTeil>,
    #[serde(default)]
    bereiche: Vec<HoehenBereich>,
    #[serde(default)]
    schichtprofil: Option<Vec<f64>>,
    /// Bemalung je Dreieck als Liste (Dreieck, Zustand 1/2).
    #[serde(default)]
    stuetzen: Vec<(u32, u8)>,
    #[serde(default)]
    naht: Vec<(u32, u8)>,
}

fn bemalung(liste: &[(u32, u8)], n: usize) -> Option<Vec<u8>> {
    if liste.is_empty() {
        return None;
    }
    let mut v = vec![0u8; n];
    for &(i, z) in liste {
        if let Some(x) = v.get_mut(i as usize) {
            *x = z;
        }
    }
    Some(v)
}

/// Höhenbereich eines Objekts (mm über dem Objektboden) mit eigenen Einstellungen.
#[derive(Deserialize)]
struct HoehenBereich {
    von: f64,
    bis: f64,
    #[serde(default)]
    einstellungen: BTreeMap<String, String>,
}

/// Modifier, negativer Körper usw.; `matrix` = Lage relativ zum Hauptnetz (3MF, 12 Werte).
#[derive(Deserialize)]
struct PlattenTeil {
    id: u32,
    typ: String,
    matrix: [f32; 12],
    #[serde(default)]
    einstellungen: BTreeMap<String, String>,
}

#[derive(Serialize)]
struct SliceAntwort {
    gcode: String,
    info: gcode_preview::GcodeInfo,
    log: String,
}

/// Ausgabeordner für den aktuellen Slice-Lauf.
fn slice_dir() -> PathBuf {
    app_dir().join("slices").join("aktuell")
}

/// Schreibt die Platte als 3MF; mit `zustand` als Nexus-Projekt (Zustand der Oberfläche mit Netz-Nummern).
fn schreibe_platte(pfad: &Path, objekte: &[PlattenObjekt], state: &AppState, zustand: Option<serde_json::Value>) -> Result<(), String> {
    let modelle = state.modelle.lock().unwrap();
    let mut items = Vec::new();
    let bemalt: Vec<(Option<Vec<u8>>, Option<Vec<u8>>)> = objekte
        .iter()
        .map(|o| {
            let n = modelle.get(&o.id).map(|m| m.mesh.triangles.len()).unwrap_or(0);
            (bemalung(&o.stuetzen, n), bemalung(&o.naht, n))
        })
        .collect();
    for (o, (st, na)) in objekte.iter().zip(&bemalt) {
        let m = modelle.get(&o.id).ok_or("Modell nicht gefunden")?;
        let mut parts = Vec::new();
        for t in &o.teile {
            let tm = modelle.get(&t.id).ok_or("Teil nicht gefunden")?;
            let v = t.matrix;
            parts.push(mesh::PlatePart {
                name: tm.name.as_str(),
                mesh: &tm.mesh,
                subtype: t.typ.as_str(),
                matrix: mesh::Matrix([[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]], [v[9], v[10], v[11]]]),
                settings: &t.einstellungen,
            });
        }
        items.push(mesh::PlateItem {
            name: m.name.as_str(),
            mesh: &m.mesh,
            placement: o.platzierung,
            settings: &o.einstellungen,
            parts,
            ranges: o.bereiche.iter().filter(|b| b.bis > b.von).map(|b| (b.von, b.bis, &b.einstellungen)).collect(),
            layer_profile: o.schichtprofil.as_deref(),
            paint_supports: st.as_deref(),
            paint_seam: na.as_deref(),
        });
    }
    let extra = |ids: &[mesh::PlateIds]| -> Vec<(String, Vec<u8>)> {
        let Some(mut z) = zustand.clone() else { return Vec::new() };
        if let Some(objs) = z.get_mut("objekte").and_then(|v| v.as_array_mut()) {
            for (o, id) in objs.iter_mut().zip(ids) {
                o["netz"] = id.main.into();
                if let Some(teile) = o.get_mut("teile").and_then(|v| v.as_array_mut()) {
                    for (t, pid) in teile.iter_mut().zip(&id.parts) {
                        t["netz"] = (*pid).into();
                    }
                }
            }
        }
        vec![(mesh::NEXUS_PROJEKT.to_string(), serde_json::to_vec_pretty(&z).unwrap_or_default())]
    };
    mesh::write_plate_3mf_mit(pfad, &items, &extra).map_err(fehler)
}

/// Speichert die Platte als Projekt (3MF, auch in Orca zu öffnen).
#[tauri::command]
fn projekt_speichern(pfad: String, objekte: Vec<PlattenObjekt>, zustand: serde_json::Value, state: State<'_, AppState>) -> Result<(), String> {
    let ziel = PathBuf::from(&pfad);
    // Erst in eine Nachbardatei schreiben, dann umbenennen: Ein Fehler zerstört kein altes Projekt.
    let tmp = ziel.with_extension("3mf.tmp");
    schreibe_platte(&tmp, &objekte, &state, Some(zustand))?;
    fs::rename(&tmp, &ziel).map_err(fehler)
}

/// Öffnet ein Nexus-Projekt. Registriert alle Netze und gibt den Zustand mit `id` (und `groesse`) je Objekt/Teil zurück.
/// `null`, wenn die Datei kein Nexus-Projekt ist (dann als normales Modell laden).
#[tauri::command]
async fn projekt_oeffnen(pfad: String, state: State<'_, AppState>) -> Result<Option<serde_json::Value>, String> {
    let p = PathBuf::from(&pfad);
    let gelesen = tauri::async_runtime::spawn_blocking(move || fs::read(&p).map_err(fehler).and_then(|b| mesh::read_project(&b).map_err(fehler)))
        .await
        .map_err(fehler)??;
    let Some((json, netze)) = gelesen else { return Ok(None) };
    let mut z: serde_json::Value = serde_json::from_str(&json).map_err(|e| format!("Projektdaten beschädigt: {e}"))?;
    let nimm = |eintrag: &mut serde_json::Value| -> Result<(), String> {
        let netz = eintrag.get("netz").and_then(|v| v.as_u64()).ok_or("Projekt: Netznummer fehlt")?.to_string();
        let mut mesh = netze.get(&netz).cloned().ok_or_else(|| format!("Projekt: Netz {netz} fehlt"))?;
        mesh.normalize();
        let name = eintrag.get("name").and_then(|v| v.as_str()).unwrap_or("Modell").to_string();
        let info = registrieren(&state, name, mesh);
        eintrag["id"] = info.id.into();
        eintrag["groesse"] = serde_json::json!(info.groesse);
        eintrag["dreiecke"] = info.dreiecke.into();
        Ok(())
    };
    if let Some(objs) = z.get_mut("objekte").and_then(|v| v.as_array_mut()) {
        for o in objs.iter_mut() {
            nimm(o)?;
            if let Some(teile) = o.get_mut("teile").and_then(|v| v.as_array_mut()) {
                for t in teile.iter_mut() {
                    nimm(t)?;
                }
            }
        }
    }
    Ok(Some(z))
}

#[tauri::command]
async fn platte_slicen(
    objekte: Vec<PlattenObjekt>,
    profil: String,
    platte: Option<u32>,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<SliceAntwort, String> {
    if objekte.is_empty() {
        return Err("Keine Modelle auf der Platte".into());
    }
    // Jede Platte in einem eigenen Ordner, damit mehrere Ergebnisse nebeneinander bestehen.
    let ausgabe = slice_dir().join(format!("platte-{}", platte.unwrap_or(0) + 1));
    let _ = fs::remove_dir_all(&ausgabe);
    fs::create_dir_all(&ausgabe).map_err(fehler)?;
    let platte = ausgabe.join("platte.3mf");
    schreibe_platte(&platte, &objekte, &state, None)?;
    let (antwort, bytes) = tauri::async_runtime::spawn_blocking(move || -> Result<(SliceAntwort, Vec<u8>), String> {
        let cli = OrcaCli::locate().map_err(fehler)?;
        let profile = NexusProfile::load(&PathBuf::from(&profil)).map_err(fehler)?;
        let job = SliceJob { models: vec![platte], profiles: ProfileSource::Nexus(profile), output_dir: ausgabe, arrange: false, orient: false };
        let r = cli
            .slice_with_progress(&job, &|p| {
                let _ = app.emit("slice-fortschritt", &p);
            })
            .map_err(fehler)?;
        let gcode = r.gcode_files.first().cloned().ok_or("Kein G-Code erzeugt")?;
        let text = fs::read_to_string(&gcode).map_err(fehler)?;
        let preview = gcode_preview::parse(&text);
        Ok((SliceAntwort { gcode: gcode.display().to_string(), info: preview.info.clone(), log: r.log }, preview.to_bytes()))
    })
    .await
    .map_err(fehler)??;
    *state.vorschau.lock().unwrap() = Some((PathBuf::from(&antwort.gcode), bytes));
    Ok(antwort)
}

/// Vorschau-Daten (Binärformat NXG1) zu einer G-Code-Datei.
#[tauri::command]
async fn gcode_vorschau(pfad: String, state: State<'_, AppState>) -> Result<tauri::ipc::Response, String> {
    if let Some((p, b)) = state.vorschau.lock().unwrap().as_ref() {
        if p == Path::new(&pfad) {
            return Ok(tauri::ipc::Response::new(b.clone()));
        }
    }
    let bytes = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let text = fs::read_to_string(&pfad).map_err(fehler)?;
        Ok(gcode_preview::parse(&text).to_bytes())
    })
    .await
    .map_err(fehler)??;
    Ok(tauri::ipc::Response::new(bytes))
}

/// Beim Start übergebene Modell- oder Profildateien („Öffnen mit“, Kommandozeile).
#[tauri::command]
fn startdateien() -> Vec<String> {
    std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-') && Path::new(a).is_file())
        .map(|a| fs::canonicalize(&a).map(|p| p.display().to_string()).unwrap_or(a))
        .collect()
}

/// Nur für automatische Tests: nach dem Laden der Startdateien sofort slicen.
#[tauri::command]
fn test_autoslice() -> bool {
    std::env::var("NEXUS_TEST_AUTOSLICE").is_ok_and(|v| v == "1")
}

/// Nur für automatische Tests: öffnet beim Start ein Einstellungsfenster („prozess“, „filament“, „maschine“, „drucker“).
#[tauri::command]
fn test_fenster() -> Option<String> {
    std::env::var("NEXUS_TEST_FENSTER").ok()
}

#[tauri::command]
fn gcode_speichern(quelle: String, ziel: String) -> Result<(), String> {
    fs::copy(quelle, ziel).map(|_| ()).map_err(fehler)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .manage(bibliothek::BibliothekState::default())
        .invoke_handler(tauri::generate_handler![
            app_info,
            engine_status,
            orca_einstellungen,
            orca_katalog,
            orca_basis,
            profile_liste,
            profil_details,
            profil_speichern,
            profil_loeschen,
            profil_importieren,
            profilordner,
            modell_laden,
            modell_kopieren,
            modell_geometrie,
            modell_entfernen,
            grundkoerper,
            bibliothek::bibliothek,
            modell_importieren,
            zip_entpacken,
            schneiden,
            unterteilen,
            schichthoehe_adaptiv,
            schichthoehe_glaetten,
            projekt_speichern,
            projekt_oeffnen,
            platte_slicen,
            gcode_vorschau,
            gcode_speichern,
            startdateien,
            test_autoslice,
            test_fenster
        ])
        .run(tauri::generate_context!())
        .expect("Fehler beim Starten von Nexus Slicer");
}
