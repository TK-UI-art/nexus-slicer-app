//! OrcaSlicer als externes Programm über die Kommandozeile.
//!
//! Orca wird nie eingebunden oder verlinkt (AGPLv3), sondern nur als eigener
//! Prozess gestartet.
//!
//! ## Datenordner
//! Die Orca-Kommandozeile löst `inherits` nur für Profile auf, die in ihrem
//! Datenordner liegen (`user/default/{machine,process,filament}`). Nexus nutzt
//! deshalb einen eigenen Datenordner (`--datadir`):
//! - `system/` zeigt auf die Systemprofile der Orca-Oberfläche des Nutzers
//!   (gleicher Stand wie dort → gleicher G-Code) oder, falls Orca nie mit
//!   Oberfläche lief, auf die mit Orca ausgelieferten Profile;
//! - `user/default/…` erhält vor jedem Lauf die Profile des Auftrags.
//!
//! Die Einstellungen der Orca-Oberfläche des Nutzers bleiben unberührt.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{EngineError, SliceJob, SliceResult, SlicingEngine};
use crate::profile::resolve::SystemProfiles;
use crate::profile::{OrcaProfilePaths, ProfileSource};

/// Umgebungsvariable, mit der sich der Orca-Pfad fest vorgeben lässt.
pub const ORCA_PATH_ENV: &str = "NEXUS_ORCA_PATH";

#[derive(Debug, Clone)]
pub struct OrcaCli {
    pub binary: PathBuf,
    /// Eigener Orca-Datenordner von Nexus.
    pub data_dir: PathBuf,
    /// Quelle für `system/`. `None` = automatisch (Orca-Oberfläche, sonst mitgeliefert).
    pub system_profiles: Option<PathBuf>,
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
    } else if let Some(paths) = std::env::var_os("PATH") {
        for name in ["orca-slicer", "OrcaSlicer", "orcaslicer"] {
            for dir in std::env::split_paths(&paths) {
                v.push(dir.join(name));
            }
        }
    }
    v
}

/// Datenordner der Orca-Oberfläche (enthält `system/` mit den Systemprofilen).
pub fn orca_gui_data_dir() -> Option<PathBuf> {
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
    .find(|p| p.is_dir())
}

/// Standardort des Nexus-Datenordners für Orca.
pub fn default_nexus_data_dir() -> PathBuf {
    let base = if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support/Nexus Slicer"))
    } else if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Nexus Slicer"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .map(|d| d.join("nexus-slicer"))
    };
    base.unwrap_or_else(std::env::temp_dir).join("orca-daten")
}

/// Ziel für `system/`: Systemprofile der Orca-Oberfläche, sonst die mitgelieferten.
pub fn choose_system_source(binary: &Path) -> Option<PathBuf> {
    orca_gui_data_dir()
        .map(|d| d.join("system"))
        .filter(|s| s.join("OrcaFilamentLibrary.json").is_file() || s.join("Custom.json").is_file())
        .or_else(|| bundled_profiles_dir(binary))
}

/// Richtet `data_dir/system` als Verweis auf `source` ein (unter Windows als Kopie).
pub fn link_system_profiles(data_dir: &Path, source: &Path) -> Result<(), EngineError> {
    let source = fs::canonicalize(source)?;
    let system = data_dir.join("system");
    fs::create_dir_all(data_dir)?;
    if let Ok(meta) = fs::symlink_metadata(&system) {
        if meta.file_type().is_symlink() {
            if fs::read_link(&system).ok().as_deref() == Some(source.as_path()) {
                return Ok(());
            }
            remove_link(&system)?;
        } else {
            // Bereits eine echte Kopie (Windows) – belassen.
            return Ok(());
        }
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&source, &system)?;
    #[cfg(windows)]
    copy_dir(&source, &system)?;
    Ok(())
}

fn remove_link(p: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        fs::remove_dir(p).or_else(|_| fs::remove_file(p))
    }
    #[cfg(not(windows))]
    {
        fs::remove_file(p)
    }
}

#[cfg(windows)]
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        let target = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &target)?
        } else {
            fs::copy(e.path(), target).map(|_| ())?
        }
    }
    Ok(())
}

/// Dateiname aus dem `name`-Feld eines Orca-Profils (sonst Originalname).
fn preset_file_name(src: &Path) -> Result<String, EngineError> {
    let text = fs::read_to_string(src)?;
    let name = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_owned));
    let stem = match name {
        Some(n) if !n.trim().is_empty() => n,
        _ => src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "profil".into()),
    };
    let safe: String = stem
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect();
    Ok(format!("{safe}.json"))
}

/// Legt die Profile des Auftrags in `data_dir/user/default/…` ab (alte werden entfernt).
pub fn install_user_presets(data_dir: &Path, profiles: &OrcaProfilePaths) -> Result<OrcaProfilePaths, EngineError> {
    let user = data_dir.join("user");
    if user.exists() {
        fs::remove_dir_all(&user)?;
    }
    let base = user.join("default");
    let copy = |src: &Path, kind: &str| -> Result<PathBuf, EngineError> {
        let dir = base.join(kind);
        fs::create_dir_all(&dir)?;
        let dst = dir.join(preset_file_name(src)?);
        fs::copy(src, &dst)?;
        Ok(dst)
    };
    Ok(OrcaProfilePaths {
        machine: copy(&profiles.machine, "machine")?,
        process: copy(&profiles.process, "process")?,
        filaments: profiles.filaments.iter().map(|f| copy(f, "filament")).collect::<Result<_, _>>()?,
    })
}

impl OrcaCli {
    pub fn new(binary: impl Into<PathBuf>) -> Self {
        Self { binary: binary.into(), data_dir: default_nexus_data_dir(), system_profiles: None }
    }

    /// Sucht eine Orca-Installation an den üblichen Orten.
    pub fn locate() -> Result<Self, EngineError> {
        candidate_paths().into_iter().find(|p| p.is_file()).map(Self::new).ok_or_else(|| {
            let wo = if cfg!(target_os = "macos") {
                "/Applications/OrcaSlicer.app"
            } else if cfg!(target_os = "windows") {
                r"C:\Program Files\OrcaSlicer"
            } else {
                "orca-slicer im PATH"
            };
            EngineError::NotFound(format!("{wo} (oder Pfad über Umgebungsvariable {ORCA_PATH_ENV} setzen)"))
        })
    }

    /// Ordner mit den Orca-Systemprofilen, die für diesen Lauf gelten.
    pub fn system_source(&self) -> Result<PathBuf, EngineError> {
        match &self.system_profiles {
            Some(s) => Ok(s.clone()),
            None => choose_system_source(&self.binary)
                .ok_or_else(|| EngineError::NotFound(format!("Orca-Systemprofile zu {}", self.binary.display()))),
        }
    }

    /// Erzeugt vollständig aufgelöste Profile in `work_dir`, richtet den
    /// Datenordner ein und gibt die Pfade zurück, die an Orca gehen.
    pub fn prepare(&self, profiles: &ProfileSource, work_dir: &Path) -> Result<OrcaProfilePaths, EngineError> {
        let source = self.system_source()?;
        let system = SystemProfiles::load(&source)?;
        let generated = profiles.materialize(work_dir, Some(&system))?;
        link_system_profiles(&self.data_dir, &source)?;
        install_user_presets(&self.data_dir, &generated)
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
        let mut a: Vec<OsString> = vec!["--datadir".into(), self.data_dir.clone().into_os_string()];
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
        let installed = self.prepare(&job.profiles, &job.output_dir.join("profile"))?;
        let args = self.build_args(job, &installed);

        let out = Command::new(&self.binary).args(&args).output()?;
        let mut log = format!(
            "$ {} {}\n",
            self.binary.display(),
            args.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ")
        );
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

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nexus-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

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
        cli.data_dir = "/daten".into();
        let profiles = OrcaProfilePaths {
            machine: "/p/m.json".into(),
            process: "/p/p.json".into(),
            filaments: vec!["/p/f1.json".into(), "/p/f2.json".into()],
        };
        let args: Vec<String> = cli.build_args(&job(), &profiles).iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(
            args,
            [
                "--datadir", "/daten",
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
    fn ohne_filament_kein_filament_argument() {
        let cli = OrcaCli::new("/bin/orca");
        let p = OrcaProfilePaths { machine: "/m".into(), process: "/p".into(), filaments: vec![] };
        assert!(!cli.build_args(&job(), &p).iter().any(|a| a == "--load-filaments"));
    }

    #[test]
    fn plattendateien_sortiert() {
        let dir = tmp("plates");
        for n in ["plate_10.gcode", "plate_2.gcode", "plate_1.gcode", "andere.gcode", "plate_x.gcode"] {
            fs::write(dir.join(n), "").unwrap();
        }
        let names: Vec<String> =
            find_plate_gcodes(&dir).unwrap().iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["plate_1.gcode", "plate_2.gcode", "plate_10.gcode"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn systemprofile_werden_verlinkt_und_aktualisiert() {
        let base = tmp("sys");
        let a = base.join("a");
        let b = base.join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(a.join("Custom.json"), "a").unwrap();
        fs::write(b.join("Custom.json"), "b").unwrap();
        let data = base.join("daten");
        link_system_profiles(&data, &a).unwrap();
        assert_eq!(fs::read_to_string(data.join("system/Custom.json")).unwrap(), "a");
        link_system_profiles(&data, &a).unwrap(); // unverändert
        link_system_profiles(&data, &b).unwrap(); // neues Ziel
        assert_eq!(fs::read_to_string(data.join("system/Custom.json")).unwrap(), "b");
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn mitgelieferte_profile_werden_gefunden() {
        let base = tmp("bundled");
        fs::create_dir_all(base.join("resources/profiles")).unwrap();
        let found = bundled_profiles_dir(&base.join("AppRun")).unwrap();
        assert!(found.ends_with("resources/profiles"));
        assert!(bundled_profiles_dir(&base.join("x/y/orca")).is_none());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn benutzerprofile_werden_installiert() {
        let base = tmp("user");
        let src = base.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("m.json"), r#"{"name":"Meine Maschine","type":"machine"}"#).unwrap();
        fs::write(src.join("p.json"), r#"{"name":"Mein/Prozess","type":"process"}"#).unwrap();
        fs::write(src.join("f.json"), r#"{"type":"filament"}"#).unwrap();
        let data = base.join("daten");
        fs::create_dir_all(data.join("user/default/machine")).unwrap();
        fs::write(data.join("user/default/machine/alt.json"), "{}").unwrap();
        let p = OrcaProfilePaths { machine: src.join("m.json"), process: src.join("p.json"), filaments: vec![src.join("f.json")] };
        let inst = install_user_presets(&data, &p).unwrap();
        assert_eq!(inst.machine, data.join("user/default/machine/Meine Maschine.json"));
        assert_eq!(inst.process, data.join("user/default/process/Mein_Prozess.json"));
        assert_eq!(inst.filaments[0], data.join("user/default/filament/f.json"));
        assert!(!data.join("user/default/machine/alt.json").exists(), "alte Profile entfernt");
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn fehlendes_modell_wird_gemeldet() {
        let cli = OrcaCli::new("/gibt/es/nicht");
        assert!(matches!(cli.slice(&job()), Err(EngineError::ModelMissing(_))));
    }
}
