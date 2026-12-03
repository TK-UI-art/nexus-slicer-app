//! Profil-Verwaltung.
//!
//! Eigenes, typisiertes Profilformat (TOML, deutsche Schlüssel). Daraus werden
//! die drei Orca-Profile (Maschine, Prozess, Filament) als Benutzer-Presets
//! erzeugt: Sie erben per `inherits` von einem Orca-Systemprofil und setzen nur
//! die Werte, die abweichen. Alternativ lassen sich fertige Orca-JSON-Dateien
//! unverändert durchreichen (z. B. aus der Orca-Oberfläche exportiert).

pub mod resolve;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use resolve::{Kind, SystemProfiles};

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("Profil konnte nicht gelesen werden ({0}): {1}")]
    Read(PathBuf, std::io::Error),
    #[error("Profil ist ungültig ({0}): {1}")]
    Parse(PathBuf, String),
    #[error("Ungültiger Wert: {0}")]
    Invalid(String),
    #[error("Profil konnte nicht geschrieben werden: {0}")]
    Write(#[from] std::io::Error),
}

/// Herkunft der Profile für einen Slice-Auftrag.
#[derive(Debug, Clone)]
pub enum ProfileSource {
    /// Fertige Orca-JSON-Dateien, werden 1:1 an Orca übergeben.
    OrcaFiles {
        machine: PathBuf,
        process: PathBuf,
        filaments: Vec<PathBuf>,
    },
    /// Eigenes Nexus-Profil, wird in Orca-JSON übersetzt.
    Nexus(NexusProfile),
}

/// Pfade der Orca-Profile, die tatsächlich an die Engine gehen.
#[derive(Debug, Clone, PartialEq)]
pub struct OrcaProfilePaths {
    pub machine: PathBuf,
    pub process: PathBuf,
    pub filaments: Vec<PathBuf>,
}

impl ProfileSource {
    /// Schreibt die Orca-Profile des Auftrags nach `work_dir` und gibt ihre Pfade zurück.
    ///
    /// Mit `system` wird die Vererbung vollständig aufgelöst (empfohlen: Orca muss
    /// dann nichts nachschlagen). Ohne `system` bleiben `inherits`-Verweise stehen.
    pub fn materialize(&self, work_dir: &Path, system: Option<&SystemProfiles>) -> Result<OrcaProfilePaths, ProfileError> {
        fs::create_dir_all(work_dir)?;
        let (machine, process, filaments): (Value, Value, Vec<Value>) = match self {
            ProfileSource::OrcaFiles { machine, process, filaments } => {
                let load = |p: &PathBuf| -> Result<Value, ProfileError> {
                    let text = fs::read_to_string(p).map_err(|e| ProfileError::Read(p.clone(), e))?;
                    serde_json::from_str(&text).map_err(|e| ProfileError::Parse(p.clone(), e.to_string()))
                };
                (load(machine)?, load(process)?, filaments.iter().map(load).collect::<Result<_, _>>()?)
            }
            ProfileSource::Nexus(p) => (p.machine_json()?, p.process_json()?, vec![p.filament_json()?]),
        };
        let finish = |v: Value, kind: Kind| -> Result<Value, ProfileError> {
            match (system, v) {
                (Some(sys), Value::Object(m)) => Ok(Value::Object(sys.flatten(kind, &m)?)),
                (_, v) => Ok(v),
            }
        };
        let write = |file: String, v: Value| -> Result<PathBuf, ProfileError> {
            let path = work_dir.join(file);
            fs::write(&path, serde_json::to_string_pretty(&v).expect("JSON serialisierbar"))?;
            Ok(path)
        };
        Ok(OrcaProfilePaths {
            machine: write("maschine.json".into(), finish(machine, Kind::Machine)?)?,
            process: write("prozess.json".into(), finish(process, Kind::Process)?)?,
            filaments: filaments
                .into_iter()
                .enumerate()
                .map(|(i, f)| {
                    let name = if i == 0 { "filament.json".to_string() } else { format!("filament_{}.json", i + 1) };
                    write(name, finish(f, Kind::Filament)?)
                })
                .collect::<Result<_, _>>()?,
        })
    }
}

/// Eigenes Profilformat. Alle Felder außer `basis` sind optional:
/// Was fehlt, kommt unverändert aus dem Orca-Systemprofil.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NexusProfile {
    pub name: String,
    #[serde(rename = "maschine")]
    pub machine: MachineProfile,
    #[serde(rename = "prozess")]
    pub process: ProcessProfile,
    pub filament: FilamentProfile,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MachineProfile {
    /// Name des Orca-Systemprofils, von dem geerbt wird.
    pub basis: String,
    pub bett_x: Option<f64>,
    pub bett_y: Option<f64>,
    pub max_hoehe: Option<f64>,
    pub duese: Option<f64>,
    pub start_gcode: Option<String>,
    pub end_gcode: Option<String>,
    /// Beliebige weitere Orca-Schlüssel, unverändert übernommen.
    #[serde(default)]
    pub orca: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ProcessProfile {
    pub basis: String,
    pub schichthoehe: Option<f64>,
    pub erste_schicht: Option<f64>,
    pub wandlinien: Option<u32>,
    /// Infill in Prozent (0–100).
    pub infill_prozent: Option<f64>,
    #[serde(default)]
    pub orca: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FilamentProfile {
    pub basis: String,
    pub duesentemperatur: Option<f64>,
    pub duesentemperatur_erste_schicht: Option<f64>,
    pub betttemperatur: Option<f64>,
    pub betttemperatur_erste_schicht: Option<f64>,
    #[serde(default)]
    pub orca: BTreeMap<String, toml::Value>,
}

/// Zahl im Orca-Stil: ohne überflüssige Nachkommastellen, als String.
fn num(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.into() }
}

fn put(map: &mut Map<String, Value>, key: &str, value: Value) {
    map.insert(key.to_string(), value);
}

fn merge_free(map: &mut Map<String, Value>, free: &BTreeMap<String, toml::Value>) -> Result<(), ProfileError> {
    for (k, v) in free {
        let jv = serde_json::to_value(v).map_err(|e| ProfileError::Invalid(format!("{k}: {e}")))?;
        map.insert(k.clone(), jv);
    }
    Ok(())
}

fn header(kind: &str, name: &str, basis: &str) -> Map<String, Value> {
    let mut m = Map::new();
    put(&mut m, "type", json!(kind));
    put(&mut m, "name", json!(name));
    put(&mut m, "inherits", json!(basis));
    put(&mut m, "from", json!("User"));
    put(&mut m, "instantiation", json!("true"));
    m
}

impl NexusProfile {
    pub fn from_toml_str(s: &str) -> Result<Self, String> {
        toml::from_str(s).map_err(|e| e.to_string())
    }

    pub fn load(path: &Path) -> Result<Self, ProfileError> {
        let text = fs::read_to_string(path).map_err(|e| ProfileError::Read(path.into(), e))?;
        Self::from_toml_str(&text).map_err(|e| ProfileError::Parse(path.into(), e))
    }

    pub fn machine_json(&self) -> Result<Value, ProfileError> {
        let m = &self.machine;
        let name = format!("{} – Maschine", self.name);
        let mut j = header("machine", &name, &m.basis);
        put(&mut j, "printer_settings_id", json!(name));
        match (m.bett_x, m.bett_y) {
            (Some(x), Some(y)) => {
                if x <= 0.0 || y <= 0.0 {
                    return Err(ProfileError::Invalid("Bettgröße muss positiv sein".into()));
                }
                put(&mut j, "printable_area", json!(["0x0", format!("{}x0", num(x)), format!("{}x{}", num(x), num(y)), format!("0x{}", num(y))]));
            }
            (None, None) => {}
            _ => return Err(ProfileError::Invalid("bett_x und bett_y nur gemeinsam angeben".into())),
        }
        if let Some(h) = m.max_hoehe { put(&mut j, "printable_height", json!(num(h))); }
        if let Some(d) = m.duese { put(&mut j, "nozzle_diameter", json!([num(d)])); }
        if let Some(g) = &m.start_gcode { put(&mut j, "machine_start_gcode", json!(g)); }
        if let Some(g) = &m.end_gcode { put(&mut j, "machine_end_gcode", json!(g)); }
        merge_free(&mut j, &m.orca)?;
        Ok(Value::Object(j))
    }

    pub fn process_json(&self) -> Result<Value, ProfileError> {
        let p = &self.process;
        let name = format!("{} – Prozess", self.name);
        let mut j = header("process", &name, &p.basis);
        put(&mut j, "print_settings_id", json!(name));
        if let Some(v) = p.schichthoehe { put(&mut j, "layer_height", json!(num(v))); }
        if let Some(v) = p.erste_schicht { put(&mut j, "initial_layer_print_height", json!(num(v))); }
        if let Some(v) = p.wandlinien { put(&mut j, "wall_loops", json!(v.to_string())); }
        if let Some(v) = p.infill_prozent {
            if !(0.0..=100.0).contains(&v) {
                return Err(ProfileError::Invalid("infill_prozent muss zwischen 0 und 100 liegen".into()));
            }
            put(&mut j, "sparse_infill_density", json!(format!("{}%", num(v))));
        }
        merge_free(&mut j, &p.orca)?;
        Ok(Value::Object(j))
    }

    pub fn filament_json(&self) -> Result<Value, ProfileError> {
        let f = &self.filament;
        let name = format!("{} – Filament", self.name);
        let mut j = header("filament", &name, &f.basis);
        put(&mut j, "filament_settings_id", json!([name]));
        if let Some(v) = f.duesentemperatur { put(&mut j, "nozzle_temperature", json!([num(v)])); }
        if let Some(v) = f.duesentemperatur_erste_schicht { put(&mut j, "nozzle_temperature_initial_layer", json!([num(v)])); }
        if let Some(v) = f.betttemperatur { put(&mut j, "hot_plate_temp", json!([num(v)])); }
        if let Some(v) = f.betttemperatur_erste_schicht { put(&mut j, "hot_plate_temp_initial_layer", json!([num(v)])); }
        merge_free(&mut j, &f.orca)?;
        Ok(Value::Object(j))
    }

    /// Schreibt die drei Orca-Profile nach `dir`.
    pub fn write_orca_files(&self, dir: &Path) -> Result<OrcaProfilePaths, ProfileError> {
        fs::create_dir_all(dir)?;
        let write = |file: &str, v: Value| -> Result<PathBuf, ProfileError> {
            let path = dir.join(file);
            fs::write(&path, serde_json::to_string_pretty(&v).expect("JSON serialisierbar"))?;
            Ok(path)
        };
        Ok(OrcaProfilePaths {
            machine: write("maschine.json", self.machine_json()?)?,
            process: write("prozess.json", self.process_json()?)?,
            filaments: vec![write("filament.json", self.filament_json()?)?],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEISPIEL: &str = include_str!("../../../profiles/beispiel-klipper.toml");

    #[test]
    fn beispielprofil_wird_gelesen() {
        let p = NexusProfile::from_toml_str(BEISPIEL).unwrap();
        assert_eq!(p.machine.basis, "MyKlipper 0.4 nozzle");
    }

    #[test]
    fn maschine_erzeugt_orca_schluessel() {
        let p = NexusProfile::from_toml_str(BEISPIEL).unwrap();
        let j = p.machine_json().unwrap();
        assert_eq!(j["type"], "machine");
        assert_eq!(j["from"], "User");
        assert_eq!(j["inherits"], "MyKlipper 0.4 nozzle");
        assert_eq!(j["printable_area"], json!(["0x0", "235x0", "235x235", "0x235"]));
        assert_eq!(j["nozzle_diameter"], json!(["0.4"]));
    }

    #[test]
    fn prozess_und_filament() {
        let p = NexusProfile::from_toml_str(BEISPIEL).unwrap();
        let pr = p.process_json().unwrap();
        assert_eq!(pr["layer_height"], "0.2");
        assert_eq!(pr["sparse_infill_density"], "15%");
        let f = p.filament_json().unwrap();
        assert_eq!(f["nozzle_temperature"], json!(["215"]));
        assert_eq!(f["hot_plate_temp"], json!(["60"]));
    }

    #[test]
    fn freie_orca_schluessel_werden_uebernommen() {
        let src = r#"
name = "T"
[maschine]
basis = "MyKlipper 0.4 nozzle"
[maschine.orca]
machine_max_acceleration_x = ["8000"]
[prozess]
basis = "0.20mm Standard @MyKlipper"
[filament]
basis = "Generic PLA @System"
"#;
        let p = NexusProfile::from_toml_str(src).unwrap();
        assert_eq!(p.machine_json().unwrap()["machine_max_acceleration_x"], json!(["8000"]));
        // Nicht gesetzte Werte erscheinen nicht – Orca erbt sie.
        assert!(p.process_json().unwrap().get("layer_height").is_none());
    }

    #[test]
    fn tippfehler_wird_abgelehnt() {
        let src = "name='T'\n[maschine]\nbasis='x'\nbett_xx=1\n[prozess]\nbasis='y'\n[filament]\nbasis='z'\n";
        assert!(NexusProfile::from_toml_str(src).is_err());
    }

    #[test]
    fn ungueltige_werte() {
        let mut p = NexusProfile::from_toml_str(BEISPIEL).unwrap();
        p.process.infill_prozent = Some(150.0);
        assert!(p.process_json().is_err());
        p.machine.bett_y = None;
        assert!(p.machine_json().is_err());
    }

    #[test]
    fn zahlenformat() {
        assert_eq!(num(0.2), "0.2");
        assert_eq!(num(235.0), "235");
        assert_eq!(num(0.12), "0.12");
        assert_eq!(num(0.0), "0");
    }
}
