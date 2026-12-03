pub mod engine;
pub mod gcode_compare;
pub mod gcode_preview;
pub mod mesh;
pub mod profile;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use engine::orca::{default_nexus_data_dir, OrcaCli};
use engine::{SliceJob, SlicingEngine};
use mesh::{Mesh, Placement};
use profile::{NexusProfile, ProfileSource};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, State};

/// Beispielprofil, das beim ersten Start in den Profilordner gelegt wird.
const BEISPIEL_PROFIL: &str = include_str!("../../profiles/beispiel-klipper.toml");
/// Bettgröße, falls ein Profil keine angibt.
const STANDARD_BETT: [f32; 2] = [235.0, 235.0];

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

#[derive(Serialize)]
struct ProfilEintrag {
    name: String,
    pfad: String,
    bett: [f32; 2],
    hoehe: f32,
    /// Bettgröße stammt aus dem Profil (sonst Standardwert).
    bett_bekannt: bool,
    schichthoehe: Option<f64>,
    duese: Option<f64>,
    filament: String,
    duesentemperatur: Option<f64>,
    betttemperatur: Option<f64>,
    infill: Option<f64>,
    wandlinien: Option<u32>,
    fehler: Option<String>,
}

fn eintrag(pfad: &Path) -> ProfilEintrag {
    let leer = |name: String, fehler: Option<String>| ProfilEintrag {
        name,
        pfad: pfad.display().to_string(),
        bett: STANDARD_BETT,
        hoehe: 250.0,
        bett_bekannt: false,
        schichthoehe: None,
        duese: None,
        filament: String::new(),
        duesentemperatur: None,
        betttemperatur: None,
        infill: None,
        wandlinien: None,
        fehler,
    };
    match NexusProfile::load(pfad) {
        Ok(p) => {
            let bett = match (p.machine.bett_x, p.machine.bett_y) {
                (Some(x), Some(y)) => Some([x as f32, y as f32]),
                _ => None,
            };
            ProfilEintrag {
                bett: bett.unwrap_or(STANDARD_BETT),
                hoehe: p.machine.max_hoehe.unwrap_or(250.0) as f32,
                bett_bekannt: bett.is_some(),
                schichthoehe: p.process.schichthoehe,
                duese: p.machine.duese,
                filament: p.filament.basis.clone(),
                duesentemperatur: p.filament.duesentemperatur,
                betttemperatur: p.filament.betttemperatur,
                infill: p.process.infill_prozent,
                wandlinien: p.process.wandlinien,
                ..leer(p.name, None)
            }
        }
        Err(e) => leer(pfad.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), Some(e.to_string())),
    }
}

/// Alle Profile im Profilordner; legt beim ersten Mal das Beispielprofil an.
#[tauri::command]
fn profile_liste() -> Result<Vec<ProfilEintrag>, String> {
    let dir = profile_dir();
    fs::create_dir_all(&dir).map_err(fehler)?;
    let mut pfade: Vec<PathBuf> = fs::read_dir(&dir)
        .map_err(fehler)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    if pfade.is_empty() {
        let p = dir.join("beispiel-klipper.toml");
        fs::write(&p, BEISPIEL_PROFIL).map_err(fehler)?;
        pfade.push(p);
    }
    pfade.sort();
    Ok(pfade.iter().map(|p| eintrag(p)).collect())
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

// ---------------------------------------------------------------- Modelle

#[derive(Serialize)]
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

#[tauri::command]
fn modell_entfernen(id: u32, state: State<'_, AppState>) {
    state.modelle.lock().unwrap().remove(&id);
}

// ---------------------------------------------------------------- Slicen

#[derive(Deserialize)]
struct PlattenObjekt {
    id: u32,
    platzierung: Placement,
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

#[tauri::command]
async fn platte_slicen(objekte: Vec<PlattenObjekt>, profil: String, app: tauri::AppHandle, state: State<'_, AppState>) -> Result<SliceAntwort, String> {
    if objekte.is_empty() {
        return Err("Keine Modelle auf der Platte".into());
    }
    let ausgabe = slice_dir();
    let _ = fs::remove_dir_all(&ausgabe);
    fs::create_dir_all(&ausgabe).map_err(fehler)?;
    let platte = ausgabe.join("platte.3mf");
    {
        let modelle = state.modelle.lock().unwrap();
        let mut items = Vec::new();
        for o in &objekte {
            let m = modelle.get(&o.id).ok_or("Modell nicht gefunden")?;
            items.push((m.name.as_str(), &m.mesh, o.platzierung));
        }
        mesh::write_plate_3mf(&platte, &items).map_err(fehler)?;
    }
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
    std::env::var_os("NEXUS_TEST_AUTOSLICE").is_some()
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
        .invoke_handler(tauri::generate_handler![
            app_info,
            engine_status,
            profile_liste,
            profil_importieren,
            profilordner,
            modell_laden,
            modell_kopieren,
            modell_geometrie,
            modell_entfernen,
            platte_slicen,
            gcode_vorschau,
            gcode_speichern,
            startdateien,
            test_autoslice
        ])
        .run(tauri::generate_context!())
        .expect("Fehler beim Starten von Nexus Slicer");
}
