//! Engine-Schnittstelle: feste Grenze zwischen App und Slicing-Kern.
//!
//! Die App kennt nur [`SlicingEngine`]. Das erste Backend ist die
//! OrcaSlicer-Kommandozeile ([`orca::OrcaCli`]); weitere (z. B. CuraEngine)
//! können später dieselbe Schnittstelle umsetzen.

pub mod orca;

use std::path::PathBuf;

use crate::profile::ProfileSource;

/// Ein Slice-Auftrag: Modelle + Profile + Zielordner.
#[derive(Debug, Clone)]
pub struct SliceJob {
    /// STL-/3MF-Dateien, die auf die Platte kommen.
    pub models: Vec<PathBuf>,
    /// Woher Maschine/Prozess/Filament kommen.
    pub profiles: ProfileSource,
    /// Ordner für G-Code und Hilfsdateien.
    pub output_dir: PathBuf,
    /// Modelle automatisch anordnen.
    pub arrange: bool,
    /// Modelle automatisch ausrichten.
    pub orient: bool,
}

/// Ergebnis eines erfolgreichen Slice-Laufs.
#[derive(Debug, Clone)]
pub struct SliceResult {
    /// Erzeugte G-Code-Dateien (eine pro Platte).
    pub gcode_files: Vec<PathBuf>,
    /// Vollständige Ausgabe des Engine-Prozesses (für Fehlersuche).
    pub log: String,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("OrcaSlicer wurde nicht gefunden. Gesucht: {0}")]
    NotFound(String),
    #[error("Kein Modell angegeben")]
    NoModels,
    #[error("Modelldatei fehlt: {0}")]
    ModelMissing(PathBuf),
    #[error("Profilfehler: {0}")]
    Profile(#[from] crate::profile::ProfileError),
    #[error("Ein-/Ausgabefehler: {0}")]
    Io(#[from] std::io::Error),
    #[error("OrcaSlicer ist abgebrochen ({}):\n{log}", match code { Some(c) => format!("Exit-Code {c}"), None => "abgestürzt".to_string() })]
    Failed { code: Option<i32>, log: String },
    #[error("Slicen lief durch, aber es entstand kein G-Code.\n{0}")]
    NoOutput(String),
}

/// Zwischenstand eines laufenden Slice-Vorgangs.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Progress {
    /// Gesamtfortschritt 0–100.
    pub prozent: f32,
    /// Meldung der Engine (z. B. „Generating perimeters“).
    pub meldung: String,
    /// Warnung statt normaler Meldung.
    pub warnung: bool,
}

/// Gemeinsame Schnittstelle aller Slicing-Engines.
pub trait SlicingEngine {
    /// Anzeigename, z. B. „OrcaSlicer (CLI)“.
    fn name(&self) -> String;

    /// Führt einen Slice-Auftrag aus, meldet Zwischenstände und blockiert bis zum Ende.
    fn slice_with_progress(&self, job: &SliceJob, on_progress: &(dyn Fn(Progress) + Sync)) -> Result<SliceResult, EngineError>;

    /// Führt einen Slice-Auftrag ohne Fortschrittsmeldungen aus.
    fn slice(&self, job: &SliceJob) -> Result<SliceResult, EngineError> {
        self.slice_with_progress(job, &|_| {})
    }
}
