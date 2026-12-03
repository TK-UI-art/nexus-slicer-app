pub mod engine;
pub mod gcode_compare;
pub mod profile;

use std::path::PathBuf;

use engine::orca::OrcaCli;
use engine::{SliceJob, SlicingEngine};
use profile::{NexusProfile, ProfileSource};
use serde::Serialize;

/// Kurze Info für die Oberfläche; bestätigt, dass Webview und Rust-Backend reden.
#[tauri::command]
fn app_info() -> String {
    format!(
        "Version {} · {} / {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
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
        Ok(cli) => EngineStatus {
            gefunden: true,
            pfad: Some(cli.binary.display().to_string()),
            meldung: "OrcaSlicer gefunden".into(),
        },
        Err(e) => EngineStatus { gefunden: false, pfad: None, meldung: e.to_string() },
    }
}

#[derive(Serialize)]
struct SliceAntwort {
    gcode: Vec<String>,
    log: String,
}

/// Slicet Modelle mit einem Nexus-Profil (TOML-Datei). Läuft im Hintergrund-Thread.
#[tauri::command]
async fn slice(modelle: Vec<String>, profil: String, ausgabe: String) -> Result<SliceAntwort, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let cli = OrcaCli::locate().map_err(|e| e.to_string())?;
        let profile = NexusProfile::load(&PathBuf::from(&profil)).map_err(|e| e.to_string())?;
        let job = SliceJob {
            models: modelle.into_iter().map(PathBuf::from).collect(),
            profiles: ProfileSource::Nexus(profile),
            output_dir: PathBuf::from(ausgabe),
            arrange: true,
            orient: false,
        };
        let r = cli.slice(&job).map_err(|e| e.to_string())?;
        Ok(SliceAntwort { gcode: r.gcode_files.iter().map(|p| p.display().to_string()).collect(), log: r.log })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![app_info, engine_status, slice])
        .run(tauri::generate_context!())
        .expect("Fehler beim Starten von Nexus Slicer");
}
