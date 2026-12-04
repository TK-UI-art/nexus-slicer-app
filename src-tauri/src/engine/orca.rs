//! OrcaSlicer als externes Programm über die Kommandozeile.
//!
//! Orca wird nie eingebunden oder verlinkt (AGPLv3), sondern nur als eigener
//! Prozess gestartet.
//!
//! ## Datenordner
//! Die Orca-Kommandozeile löst `inherits` nur für Profile auf, die in ihrem
//! Datenordner liegen (`user/default/{machine,process,filament}`, mit gültigem
//! `version`-Feld). Orca übernimmt dabei die Vererbung selbst, inklusive der
//! Sonderfälle für Extruder-Varianten. Nexus nutzt einen eigenen Datenordner
//! (`--datadir`):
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

use super::{EngineError, Progress, SliceJob, SliceResult, SlicingEngine};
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

/// Anzahl der Herstellerpakete (`*.json`/`*.opc` auf oberster Ebene) in einem Profilordner.
fn vendor_count(dir: &Path) -> usize {
    fs::read_dir(dir)
        .map(|it| {
            it.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|x| x == "json" || x == "opc") && e.path().is_file())
                .count()
        })
        .unwrap_or(0)
}

/// Ziel für `system/`: die Systemprofile der Orca-Oberfläche (gleicher Stand wie dort),
/// sofern sie mindestens so vollständig sind wie die mit Orca ausgelieferten – die Oberfläche
/// legt mitunter nur die eingerichteten Hersteller an. Sonst die ausgelieferten.
pub fn choose_system_source(binary: &Path) -> Option<PathBuf> {
    let gui = orca_gui_data_dir().map(|d| d.join("system")).filter(|s| vendor_count(s) > 0);
    let bundled = bundled_profiles_dir(binary);
    match (gui, bundled) {
        (Some(g), Some(b)) => Some(if vendor_count(&g) >= vendor_count(&b) { g } else { b }),
        (g, b) => g.or(b),
    }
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

    /// Richtet den Datenordner ein (Systemprofile + Auftragsprofile) und gibt
    /// die Pfade der installierten Profile zurück, die an Orca gehen.
    pub fn prepare(&self, profiles: &OrcaProfilePaths) -> Result<OrcaProfilePaths, EngineError> {
        link_system_profiles(&self.data_dir, &self.system_source()?)?;
        install_user_presets(&self.data_dir, profiles)
    }

    /// Lässt Orca die Profile vollständig auflösen (`--export-settings -`) und gibt
    /// die zusammengeführten Einstellungen von Maschine, Prozess und Filament zurück.
    /// `work_dir` nimmt die erzeugten Profildateien und Orcas Protokolle auf.
    pub fn resolve(&self, profiles: &ProfileSource, work_dir: &Path) -> Result<serde_json::Map<String, serde_json::Value>, EngineError> {
        fs::create_dir_all(work_dir)?;
        let work_dir = fs::canonicalize(work_dir)?;
        let generated = profiles.materialize(&work_dir.join("profile"))?;
        let installed = self.prepare(&generated)?;
        let mut args: Vec<OsString> = vec!["--datadir".into(), self.data_dir.clone().into_os_string()];
        args.push("--load-settings".into());
        let mut ls = OsString::from(installed.machine.as_os_str());
        ls.push(";");
        ls.push(installed.process.as_os_str());
        args.push(ls);
        if !installed.filaments.is_empty() {
            let mut lf = OsString::new();
            for (i, f) in installed.filaments.iter().enumerate() {
                if i > 0 {
                    lf.push(";");
                }
                lf.push(f.as_os_str());
            }
            args.push("--load-filaments".into());
            args.push(lf);
        }
        args.extend(["--export-settings".into(), "-".into()]);
        let out = Command::new(&self.binary).args(&args).current_dir(&work_dir).output()?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() {
            return Err(EngineError::Failed { code: out.status.code(), log: error_tail(&out.stdout, &out.stderr) });
        }
        parse_exported_settings(&stdout).ok_or_else(|| EngineError::NoOutput(error_tail(&out.stdout, &out.stderr)))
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
        // Immer ausdrücklich: Ohne `--arrange 0` ordnet Orca Fremd-3MF-Dateien selbst an
        // und verwirft die Positionen der Platte.
        a.extend(["--arrange".into(), if job.arrange { "1" } else { "0" }.into()]);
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

/// Liest eine Fortschrittszeile von Orca (`--pipe`), z. B.
/// `{"plate_index":1,"plate_count":1,"plate_percent":40,"total_percent":39,"message":"…"}`.
pub fn parse_progress_line(line: &str) -> Option<Progress> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let prozent = v.get("total_percent").and_then(|p| p.as_f64())? as f32;
    let (meldung, warnung) = match (v.get("warning").and_then(|m| m.as_str()), v.get("message").and_then(|m| m.as_str())) {
        (Some(w), _) => (w.to_string(), true),
        (None, Some(m)) => (m.to_string(), false),
        _ => (String::new(), false),
    };
    Some(Progress { prozent: prozent.clamp(0.0, 100.0), meldung, warnung })
}

/// Benannte Pipe, über die Orca Fortschritt meldet (nur Unix).
struct ProgressPipe {
    path: PathBuf,
    #[cfg(unix)]
    file: fs::File,
}

const PIPE_END: &str = "__nexus_ende__";

impl ProgressPipe {
    #[cfg(unix)]
    fn create(dir: &Path) -> Option<Self> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let path = dir.join(".orca-fortschritt");
        let _ = fs::remove_file(&path);
        let c = CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: gültiger, nullterminierter Pfad; mkfifo verändert keinen Rust-Speicher.
        if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 {
            return None;
        }
        // Lesen und Schreiben: blockiert nicht beim Öffnen, und Orca findet sofort einen Leser.
        let file = fs::OpenOptions::new().read(true).write(true).open(&path).ok()?;
        Some(Self { path, file })
    }

    #[cfg(not(unix))]
    fn create(_dir: &Path) -> Option<Self> {
        None
    }

    #[cfg(unix)]
    fn read_until_done(&self, on_progress: &(dyn Fn(Progress) + Sync)) {
        use std::io::{BufRead, BufReader};
        let Ok(f) = self.file.try_clone() else { return };
        for line in BufReader::new(f).lines() {
            let Ok(line) = line else { break };
            if line.trim() == PIPE_END {
                break;
            }
            if let Some(p) = parse_progress_line(&line) {
                on_progress(p);
            }
        }
    }

    #[cfg(not(unix))]
    fn read_until_done(&self, _on_progress: &(dyn Fn(Progress) + Sync)) {}

    /// Beendet den Lesefaden, nachdem Orca fertig ist.
    fn finish(&self) {
        #[cfg(unix)]
        {
            use std::io::Write;
            if let Ok(mut f) = self.file.try_clone() {
                let _ = writeln!(f, "{PIPE_END}");
            }
        }
    }
}

impl Drop for ProgressPipe {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Liest Orcas `--export-settings -`-Ausgabe. Vor dem JSON können Protokollzeilen stehen.
pub fn parse_exported_settings(stdout: &str) -> Option<serde_json::Map<String, serde_json::Value>> {
    let start = stdout.find('{')?;
    let end = stdout.rfind('}')?;
    match serde_json::from_str::<serde_json::Value>(&stdout[start..=end]).ok()? {
        serde_json::Value::Object(m) => Some(m),
        _ => None,
    }
}

/// Die letzten aussagekräftigen Zeilen der Orca-Ausgabe für eine Fehlermeldung.
pub fn error_tail(stdout: &[u8], stderr: &[u8]) -> String {
    let text = format!("{}\n{}", String::from_utf8_lossy(stdout), String::from_utf8_lossy(stderr));
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let start = lines.len().saturating_sub(8);
    if lines.is_empty() { "(keine Ausgabe)".into() } else { lines[start..].join("\n") }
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

    fn slice_with_progress(&self, job: &SliceJob, on_progress: &(dyn Fn(Progress) + Sync)) -> Result<SliceResult, EngineError> {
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
        let generated = job.profiles.materialize(&job.output_dir.join("profile"))?;
        let installed = self.prepare(&generated)?;
        let mut args = self.build_args(job, &installed);

        let pipe = ProgressPipe::create(&job.output_dir);
        if let Some(p) = &pipe {
            args.splice(0..0, [OsString::from("--pipe"), p.path.clone().into_os_string()]);
        }
        let out = std::thread::scope(|scope| {
            let reader = pipe.as_ref().map(|p| scope.spawn(|| p.read_until_done(on_progress)));
            // Eigener, beschreibbarer Arbeitsordner: Orca legt dort Protokolldateien
            // (z. B. 00000.log) an. Aus dem Finder gestartete Apps haben sonst „/“.
            let out = Command::new(&self.binary).args(&args).current_dir(&job.output_dir).output();
            if let Some(p) = &pipe {
                p.finish();
            }
            if let Some(r) = reader {
                let _ = r.join();
            }
            out
        })?;
        drop(pipe);
        let mut log = format!(
            "$ {} {}\n",
            self.binary.display(),
            args.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ")
        );
        log.push_str(&String::from_utf8_lossy(&out.stdout));
        log.push_str(&String::from_utf8_lossy(&out.stderr));

        if !out.status.success() {
            return Err(EngineError::Failed { code: out.status.code(), log: error_tail(&out.stdout, &out.stderr) });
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
    fn ohne_anordnen_wird_arrange_0_uebergeben() {
        let cli = OrcaCli::new("/bin/orca");
        let p = OrcaProfilePaths { machine: "/m".into(), process: "/p".into(), filaments: vec![] };
        let mut j = job();
        j.arrange = false;
        let args: Vec<String> = cli.build_args(&j, &p).iter().map(|a| a.to_string_lossy().into_owned()).collect();
        let i = args.iter().position(|a| a == "--arrange").expect("--arrange fehlt");
        assert_eq!(args[i + 1], "0");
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
    fn export_ausgabe_wird_gelesen() {
        let m = parse_exported_settings("Info: lade\n{\"layer_height\": \"0.2\", \"nozzle_temperature\": [\"220\"]}\n").unwrap();
        assert_eq!(m["layer_height"], "0.2");
        assert!(parse_exported_settings("kein json").is_none());
    }

    #[test]
    fn fehlerausgabe_wird_gekuerzt() {
        let out: String = (1..=20).map(|i| format!("Zeile {i}\n")).collect();
        let t = error_tail(out.as_bytes(), b"\nlibc++abi: Absturz\n");
        assert_eq!(t.lines().count(), 8);
        assert!(t.ends_with("libc++abi: Absturz"));
        assert_eq!(error_tail(b"", b""), "(keine Ausgabe)");
    }

    #[test]
    fn fortschrittszeilen() {
        let p = parse_progress_line(r#"{"plate_index":1,"plate_count":1,"plate_percent":40,"total_percent":39,"message":"Generating perimeters"}"#).unwrap();
        assert_eq!(p, Progress { prozent: 39.0, meldung: "Generating perimeters".into(), warnung: false });
        let w = parse_progress_line(r#"{"total_percent":120,"warning":"Objekt schwebt"}"#).unwrap();
        assert!(w.warnung);
        assert_eq!(w.prozent, 100.0);
        assert!(parse_progress_line("kein json").is_none());
    }

    /// Simuliert Orca mit einem Shell-Skript, das in die Pipe schreibt und G-Code anlegt.
    #[cfg(unix)]
    #[test]
    fn fortschritt_ueber_pipe() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Mutex;
        let base = tmp("pipe");
        let fake = base.join("orca");
        fs::write(
            &fake,
            "#!/bin/sh\n\
             pipe=$2; out=''\n\
             while [ $# -gt 0 ]; do [ \"$1\" = --outputdir ] && out=$2; shift; done\n\
             echo '{\"total_percent\":10,\"message\":\"A\"}' > \"$pipe\"\n\
             echo '{\"total_percent\":90,\"message\":\"B\"}' > \"$pipe\"\n\
             echo G28 > \"$out/plate_1.gcode\"\n",
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let sys = base.join("sys");
        fs::create_dir_all(&sys).unwrap();
        let model = base.join("w.stl");
        fs::write(&model, "solid x\nendsolid x\n").unwrap();
        let prof = base.join("p.json");
        fs::write(&prof, r#"{"name":"P"}"#).unwrap();
        let mut cli = OrcaCli::new(&fake);
        cli.data_dir = base.join("daten");
        cli.system_profiles = Some(sys);
        let job = SliceJob {
            models: vec![model],
            profiles: ProfileSource::OrcaFiles { machine: prof.clone(), process: prof.clone(), filaments: vec![prof] },
            output_dir: base.join("aus"),
            arrange: false,
            orient: false,
        };
        let seen = Mutex::new(Vec::new());
        let r = cli.slice_with_progress(&job, &|p| seen.lock().unwrap().push(p.prozent)).unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![10.0, 90.0]);
        assert_eq!(r.gcode_files.len(), 1);
        assert!(!base.join("aus/.orca-fortschritt").exists(), "Pipe aufgeräumt");
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn fehlendes_modell_wird_gemeldet() {
        let cli = OrcaCli::new("/gibt/es/nicht");
        assert!(matches!(cli.slice(&job()), Err(EngineError::ModelMissing(_))));
    }
}
