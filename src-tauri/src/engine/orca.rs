//! OrcaSlicer als externes Programm über die Kommandozeile.
//!
//! Orca wird nie eingebunden oder verlinkt (AGPLv3), sondern nur als eigener
//! Prozess gestartet.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{EngineError, SliceJob, SliceResult, SlicingEngine};
use crate::profile::OrcaProfilePaths;

/// Umgebungsvariable, mit der sich der Orca-Pfad fest vorgeben lässt.
pub const ORCA_PATH_ENV: &str = "NEXUS_ORCA_PATH";

#[derive(Debug, Clone)]
pub struct OrcaCli {
    pub binary: PathBuf,
    /// Optional eigener Datenordner (`--datadir`), damit die Orca-Einstellungen
    /// des Nutzers unberührt bleiben.
    pub data_dir: Option<PathBuf>,
}

/// Übliche Installationsorte je Betriebssystem.
pub fn candidate_paths() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(p) = std::env::var_os(ORCA_PATH_ENV) {
        v.push(PathBuf::from(p));
    }
    if cfg!(target_os = "macos") {
        v.push("/Applications/OrcaSlicer.app/Contents/MacOS/OrcaSlicer".into());
        if let Some(home) = std::env::var_os("HOME") {
            v.push(PathBuf::from(home).join("Applications/OrcaSlicer.app/Contents/MacOS/OrcaSlicer"));
        }
    } else if cfg!(target_os = "windows") {
        v.push(r"C:\Program Files\OrcaSlicer\orca-slicer.exe".into());
    } else {
        for name in ["orca-slicer", "OrcaSlicer", "orcaslicer"] {
            if let Some(paths) = std::env::var_os("PATH") {
                for dir in std::env::split_paths(&paths) {
                    v.push(dir.join(name));
                }
            }
        }
    }
    v
}

/// Standard-Datenordner der Orca-Oberfläche (enthält `system/` mit den Systemprofilen).
pub fn default_user_data_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Application Support/OrcaSlicer"))
    } else if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("OrcaSlicer"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| home.map(|h| h.join(".config")))
            .map(|c| c.join("OrcaSlicer"))
    }
}

/// Mit Orca ausgelieferte Systemprofile (`resources/profiles`), relativ zum Programm gesucht.
pub fn bundled_profiles_dir(binary: &Path) -> Option<PathBuf> {
    let dir = binary.parent()?;
    [
        dir.join("../Resources/profiles"), // macOS: Contents/MacOS/OrcaSlicer
        dir.join("resources/profiles"),    // AppImage (AppRun im Wurzelordner), Windows
        dir.join("../resources/profiles"), // Linux: bin/orca-slicer
        dir.join("../share/OrcaSlicer/profiles"),
    ]
    .into_iter()
    .find(|p| p.join("Custom.json").is_file() || p.is_dir())
}

/// Eigener Datenordner von Nexus, falls Orca noch nie mit Oberfläche gestartet wurde.
pub fn nexus_data_dir() -> PathBuf {
    std::env::temp_dir().join("nexus-slicer-orca-daten")
}

/// Legt in `data_dir` den Ordner `system` an, der auf die mitgelieferten Profile verweist.
pub fn ensure_system_profiles(data_dir: &Path, binary: &Path) -> Result<(), EngineError> {
    let system = data_dir.join("system");
    if system.exists() {
        return Ok(());
    }
    let profiles = bundled_profiles_dir(binary).ok_or_else(|| {
        EngineError::NotFound(format!("Orca-Systemprofile neben {}", binary.display()))
    })?;
    let profiles = fs::canonicalize(profiles)?;
    fs::create_dir_all(data_dir)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&profiles, &system)?;
    #[cfg(windows)]
    copy_dir(&profiles, &system)?;
    Ok(())
}

#[cfg(windows)]
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        let target = to.join(e.file_name());
        if e.file_type()?.is_dir() { copy_dir(&e.path(), &target)? } else { fs::copy(e.path(), target).map(|_| ())? }
    }
    Ok(())
}

impl OrcaCli {
    pub fn new(binary: impl Into<PathBuf>) -> Self {
        let binary = binary.into();
        // Hat die Orca-Oberfläche schon Systemprofile angelegt, nutzen wir genau
        // diese – dann entspricht der G-Code dem aus der Oberfläche.
        let user_has_system = default_user_data_dir().is_some_and(|d| d.join("system").is_dir());
        let data_dir = if user_has_system { None } else { Some(nexus_data_dir()) };
        Self { binary, data_dir }
    }

    /// Sucht eine Orca-Installation an den üblichen Orten.
    pub fn locate() -> Result<Self, EngineError> {
        let candidates = candidate_paths();
        candidates
            .iter()
            .find(|p| p.is_file())
            .map(|p| Self::new(p.clone()))
            .ok_or_else(|| {
                let wo = if cfg!(target_os = "macos") {
                    "/Applications/OrcaSlicer.app".to_string()
                } else if cfg!(target_os = "windows") {
                    r"C:\Program Files\OrcaSlicer".to_string()
                } else {
                    "orca-slicer im PATH".to_string()
                };
                EngineError::NotFound(format!("{wo} (oder Pfad über Umgebungsvariable {ORCA_PATH_ENV} setzen)"))
            })
    }

    /// Baut die Argumentliste für Orca. Reine Funktion, damit sie testbar ist.
    pub fn build_args(&self, job: &SliceJob, profiles: &OrcaProfilePaths) -> Vec<OsString> {
        let join = |paths: &[&Path]| -> OsString {
            let mut s = OsString::new();
            for (i, p) in paths.iter().enumerate() {
                if i > 0 {
                    s.push(";");
                }
                s.push(p.as_os_str());
            }
            s
        };
        let mut a: Vec<OsString> = Vec::new();
        if let Some(dd) = &self.data_dir {
            a.push("--datadir".into());
            a.push(dd.clone().into_os_string());
        }
        a.push("--load-settings".into());
        a.push(join(&[&profiles.machine, &profiles.process]));
        if !profiles.filaments.is_empty() {
            let f: Vec<&Path> = profiles.filaments.iter().map(|p| p.as_path()).collect();
            a.push("--load-filaments".into());
            a.push(join(&f));
        }
        if job.arrange {
            a.extend(["--arrange".into(), "1".into()]);
        }
        if job.orient {
            a.extend(["--orient".into(), "1".into()]);
        }
        a.extend(["--slice".into(), "0".into()]);
        a.push("--outputdir".into());
        a.push(job.output_dir.clone().into_os_string());
        for m in &job.models {
            a.push(m.clone().into_os_string());
        }
        a
    }
}

/// G-Code-Dateien `plate_N.gcode` im Ordner, nach Plattennummer sortiert.
pub fn find_plate_gcodes(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut found: Vec<(u32, PathBuf)> = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if let Some(rest) = name.strip_prefix("plate_").and_then(|r| r.strip_suffix(".gcode")) {
            if let Ok(n) = rest.parse::<u32>() {
                found.push((n, path));
            }
        }
    }
    found.sort_by_key(|(n, _)| *n);
    Ok(found.into_iter().map(|(_, p)| p).collect())
}

impl SlicingEngine for OrcaCli {
    fn name(&self) -> String {
        "OrcaSlicer (Kommandozeile)".into()
    }

    fn slice(&self, job: &SliceJob) -> Result<SliceResult, EngineError> {
        if job.models.is_empty() {
            return Err(EngineError::NoModels);
        }
        for m in &job.models {
            if !m.is_file() {
                return Err(EngineError::ModelMissing(m.clone()));
            }
        }
        fs::create_dir_all(&job.output_dir)?;
        // Absolute Pfade, damit Orcas Arbeitsverzeichnis keine Rolle spielt.
        let mut job = job.clone();
        job.output_dir = fs::canonicalize(&job.output_dir)?;
        job.models = job.models.iter().map(fs::canonicalize).collect::<Result<_, _>>()?;
        let job = &job;
        // Alte Ergebnisse entfernen, damit keine veralteten Dateien als Erfolg gelten.
        for old in find_plate_gcodes(&job.output_dir)? {
            fs::remove_file(old)?;
        }
        if let Some(dd) = &self.data_dir {
            ensure_system_profiles(dd, &self.binary)?;
        }
        let profiles = job.profiles.materialize(&job.output_dir.join("profile"))?;
        let args = self.build_args(job, &profiles);

        let out = Command::new(&self.binary).args(&args).output()?;
        let mut log = String::new();
        log.push_str(&format!("$ {} {}\n", self.binary.display(), args.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ")));
        log.push_str(&String::from_utf8_lossy(&out.stdout));
        log.push_str(&String::from_utf8_lossy(&out.stderr));

        if !out.status.success() {
            return Err(EngineError::Failed { code: out.status.code(), log });
        }
        let gcode_files = find_plate_gcodes(&job.output_dir)?;
        if gcode_files.is_empty() {
            return Err(EngineError::NoOutput(log));
        }
        Ok(SliceResult { gcode_files, log })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::ProfileSource;

    fn job() -> SliceJob {
        SliceJob {
            models: vec!["/m/wuerfel.stl".into(), "/m/zwei.3mf".into()],
            profiles: ProfileSource::OrcaFiles { machine: "/p/m.json".into(), process: "/p/p.json".into(), filaments: vec![] },
            output_dir: "/out".into(),
            arrange: true,
            orient: false,
        }
    }

    #[test]
    fn argumente_in_richtiger_reihenfolge() {
        let mut cli = OrcaCli::new("/bin/orca");
        cli.data_dir = None;
        let profiles = OrcaProfilePaths {
            machine: "/p/m.json".into(),
            process: "/p/p.json".into(),
            filaments: vec!["/p/f1.json".into(), "/p/f2.json".into()],
        };
        let args: Vec<String> = cli.build_args(&job(), &profiles).iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(
            args,
            [
                "--load-settings", "/p/m.json;/p/p.json",
                "--load-filaments", "/p/f1.json;/p/f2.json",
                "--arrange", "1",
                "--slice", "0",
                "--outputdir", "/out",
                "/m/wuerfel.stl", "/m/zwei.3mf",
            ]
        );
    }

    #[test]
    fn datadir_wird_vorangestellt() {
        let mut cli = OrcaCli::new("/bin/orca");
        cli.data_dir = Some("/daten".into());
        let p = OrcaProfilePaths { machine: "/m".into(), process: "/p".into(), filaments: vec![] };
        let args = cli.build_args(&job(), &p);
        assert_eq!(args[0], "--datadir");
        assert_eq!(args[1], "/daten");
        assert!(!args.iter().any(|a| a == "--load-filaments"));
    }

    #[test]
    fn plattendateien_sortiert() {
        let dir = std::env::temp_dir().join(format!("nexus-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for n in ["plate_10.gcode", "plate_2.gcode", "plate_1.gcode", "andere.gcode", "plate_x.gcode"] {
            fs::write(dir.join(n), "").unwrap();
        }
        let names: Vec<String> = find_plate_gcodes(&dir).unwrap().iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["plate_1.gcode", "plate_2.gcode", "plate_10.gcode"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn systemprofile_werden_verlinkt() {
        let base = std::env::temp_dir().join(format!("nexus-sys-{}", std::process::id()));
        let app = base.join("app");
        fs::create_dir_all(app.join("resources/profiles")).unwrap();
        fs::write(app.join("resources/profiles/Custom.json"), "{}").unwrap();
        fs::write(app.join("AppRun"), "").unwrap();
        let data = base.join("daten");
        ensure_system_profiles(&data, &app.join("AppRun")).unwrap();
        assert!(data.join("system/Custom.json").is_file());
        // Zweiter Aufruf ändert nichts und schlägt nicht fehl.
        ensure_system_profiles(&data, &app.join("AppRun")).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn fehlende_systemprofile_werden_gemeldet() {
        let base = std::env::temp_dir().join(format!("nexus-nosys-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let r = ensure_system_profiles(&base.join("daten"), &base.join("orca"));
        assert!(matches!(r, Err(EngineError::NotFound(_))));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn fehlendes_modell_wird_gemeldet() {
        let cli = OrcaCli::new("/gibt/es/nicht");
        assert!(matches!(cli.slice(&job()), Err(EngineError::ModelMissing(_))));
    }
}
