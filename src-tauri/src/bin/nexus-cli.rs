//! nexus-cli – Slicen und G-Code vergleichen ohne Oberfläche.
//!
//!   nexus-cli slice --profil P.toml [--orca PFAD] [--ausgabe DIR] MODELL...
//!   nexus-cli slice --orca-profile maschine.json prozess.json filament.json [...] MODELL...
//!   nexus-cli orca-json --profil P.toml --ausgabe DIR
//!   nexus-cli vergleich [--nur-befehle] A.gcode B.gcode
//!   nexus-cli finde-orca

use std::path::PathBuf;
use std::process::ExitCode;

use nexus_slicer_lib::engine::orca::OrcaCli;
use nexus_slicer_lib::engine::{SliceJob, SlicingEngine};
use nexus_slicer_lib::gcode_compare::{compare, CompareMode};
use nexus_slicer_lib::profile::resolve::SystemProfiles;
use nexus_slicer_lib::profile::{NexusProfile, ProfileSource};

const HILFE: &str = "\
nexus-cli – Nexus Slicer ohne Oberfläche

Befehle:
  slice --profil P.toml [--orca PFAD] [--ausgabe DIR] [--ohne-anordnen] MODELL...
  slice --orca-profile MASCHINE.json PROZESS.json FILAMENT.json [--orca PFAD] [--ausgabe DIR] MODELL...
  orca-json --profil P.toml --ausgabe DIR [--system PROFILORDNER | --orca PFAD]
                                              Orca-Profile aus Nexus-Profil erzeugen
                                              (mit Systemprofilen vollständig aufgelöst)
  vergleich [--nur-befehle] A.gcode B.gcode   G-Code vergleichen (Exit 0 = gleich)
  finde-orca                                  Orca-Installation suchen
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("slice") => cmd_slice(&args[1..]),
        Some("orca-json") => cmd_orca_json(&args[1..]),
        Some("vergleich") => cmd_vergleich(&args[1..]),
        Some("finde-orca") => OrcaCli::locate().map(|c| println!("{}", c.binary.display())).map(|_| ExitCode::SUCCESS).map_err(|e| e.to_string()),
        _ => {
            eprint!("{HILFE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("Fehler: {e}");
            ExitCode::FAILURE
        }
    }
}

fn take_value(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    args.get(*i).cloned().ok_or_else(|| format!("{flag} braucht einen Wert"))
}

fn cmd_slice(args: &[String]) -> Result<ExitCode, String> {
    let mut profil: Option<PathBuf> = None;
    let mut orca_profile: Option<(PathBuf, PathBuf, PathBuf)> = None;
    let mut orca: Option<PathBuf> = None;
    let mut ausgabe = PathBuf::from("nexus-ausgabe");
    let mut arrange = true;
    let mut models = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--profil" => profil = Some(take_value(args, &mut i, "--profil")?.into()),
            "--orca" => orca = Some(take_value(args, &mut i, "--orca")?.into()),
            "--ausgabe" => ausgabe = take_value(args, &mut i, "--ausgabe")?.into(),
            "--ohne-anordnen" => arrange = false,
            "--orca-profile" => {
                let m = take_value(args, &mut i, "--orca-profile")?;
                let p = take_value(args, &mut i, "--orca-profile")?;
                let f = take_value(args, &mut i, "--orca-profile")?;
                orca_profile = Some((m.into(), p.into(), f.into()));
            }
            other if other.starts_with("--") => return Err(format!("Unbekannte Option {other}")),
            model => models.push(PathBuf::from(model)),
        }
        i += 1;
    }
    let profiles = match (profil, orca_profile) {
        (Some(p), None) => ProfileSource::Nexus(NexusProfile::load(&p).map_err(|e| e.to_string())?),
        (None, Some((m, p, f))) => ProfileSource::OrcaFiles { machine: m, process: p, filaments: vec![f] },
        _ => return Err("Genau eines von --profil oder --orca-profile angeben".into()),
    };
    let cli = match orca {
        Some(p) => OrcaCli::new(p),
        None => OrcaCli::locate().map_err(|e| e.to_string())?,
    };
    let job = SliceJob { models, profiles, output_dir: ausgabe, arrange, orient: false };
    eprintln!("Slice mit {} …", cli.name());
    match cli.slice(&job) {
        Ok(r) => {
            for g in &r.gcode_files {
                println!("{}", g.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => Err(e.to_string()),
    }
}

fn cmd_orca_json(args: &[String]) -> Result<ExitCode, String> {
    let mut profil = None;
    let mut ausgabe = None;
    let mut system: Option<PathBuf> = None;
    let mut orca: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--profil" => profil = Some(PathBuf::from(take_value(args, &mut i, "--profil")?)),
            "--ausgabe" => ausgabe = Some(PathBuf::from(take_value(args, &mut i, "--ausgabe")?)),
            "--system" => system = Some(PathBuf::from(take_value(args, &mut i, "--system")?)),
            "--orca" => orca = Some(PathBuf::from(take_value(args, &mut i, "--orca")?)),
            o => return Err(format!("Unbekannte Option {o}")),
        }
        i += 1;
    }
    let (Some(profil), Some(ausgabe)) = (profil, ausgabe) else {
        return Err("--profil und --ausgabe angeben".into());
    };
    let p = NexusProfile::load(&profil).map_err(|e| e.to_string())?;
    if let Some(o) = orca {
        system = Some(OrcaCli::new(o).system_source().map_err(|e| e.to_string())?);
    }
    let sys = match &system {
        Some(dir) => Some(SystemProfiles::load(dir).map_err(|e| e.to_string())?),
        None => None,
    };
    let paths = ProfileSource::Nexus(p).materialize(&ausgabe, sys.as_ref()).map_err(|e| e.to_string())?;
    println!("{}\n{}\n{}", paths.machine.display(), paths.process.display(), paths.filaments[0].display());
    Ok(ExitCode::SUCCESS)
}

fn cmd_vergleich(args: &[String]) -> Result<ExitCode, String> {
    let mut mode = CompareMode::Full;
    let mut files = Vec::new();
    for a in args {
        if a == "--nur-befehle" { mode = CompareMode::CommandsOnly } else { files.push(a) }
    }
    let [a, b] = files.as_slice() else { return Err("Genau zwei G-Code-Dateien angeben".into()) };
    let ta = std::fs::read_to_string(a).map_err(|e| format!("{a}: {e}"))?;
    let tb = std::fs::read_to_string(b).map_err(|e| format!("{b}: {e}"))?;
    let r = compare(&ta, &tb, mode, 15);
    println!("Relevante Zeilen: A = {}, B = {}", r.lines_a, r.lines_b);
    if r.identical() {
        println!("ERGEBNIS: identisch");
        return Ok(ExitCode::SUCCESS);
    }
    println!("ERGEBNIS: {} abweichende Zeilen", r.difference_count);
    for d in &r.differences {
        println!("  A:{:>7}  {}\n  B:{:>7}  {}", d.line_a, d.a, d.line_b, d.b);
    }
    Ok(ExitCode::from(1))
}
