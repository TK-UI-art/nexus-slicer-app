//! Löst Orca-Profilvererbung (`inherits`) selbst auf.
//!
//! Orca-Systemprofile liegen je Hersteller als Indexdatei `<Hersteller>.json`
//! (mit `machine_list`, `process_list`, `filament_list` und `sub_path`) plus
//! Ordner `<Hersteller>/…`. Ein Profil wird aufgelöst, indem die Kette der
//! Eltern von oben nach unten zusammengeführt wird; spätere Werte überschreiben
//! frühere. Das Ergebnis ist ein vollständiges Profil ohne `inherits`, das die
//! Orca-Kommandozeile ohne eigene Nachschlagelogik verarbeitet.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::ProfileError;

/// Bibliothek, von der Filamente aller Hersteller erben dürfen.
const FILAMENT_LIBRARY: &str = "OrcaFilamentLibrary";
/// Schutz gegen zyklische Vererbung.
const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Machine,
    Process,
    Filament,
}

impl Kind {
    pub fn from_type(t: &str) -> Option<Self> {
        match t {
            "machine" | "printer" => Some(Kind::Machine),
            "process" | "print" => Some(Kind::Process),
            "filament" => Some(Kind::Filament),
            _ => None,
        }
    }
    fn list_key(self) -> &'static str {
        match self {
            Kind::Machine => "machine_list",
            Kind::Process => "process_list",
            Kind::Filament => "filament_list",
        }
    }
}

#[derive(Debug, Clone)]
struct Entry {
    vendor: String,
    path: PathBuf,
}

/// Index aller Systemprofile in einem Orca-Profilordner.
#[derive(Debug, Clone)]
pub struct SystemProfiles {
    pub root: PathBuf,
    index: HashMap<(Kind, String), Vec<Entry>>,
    /// Indexdateien, die nicht gelesen werden konnten (für Fehlermeldungen).
    pub skipped: Vec<String>,
}

fn read_json(path: &Path) -> Result<Value, ProfileError> {
    let text = fs::read_to_string(path).map_err(|e| ProfileError::Read(path.into(), e))?;
    serde_json::from_str(&text).map_err(|e| ProfileError::Parse(path.into(), e.to_string()))
}

impl SystemProfiles {
    /// Liest alle Herstellerindizes im Ordner `root` (z. B. `resources/profiles`).
    pub fn load(root: &Path) -> Result<Self, ProfileError> {
        let mut index: HashMap<(Kind, String), Vec<Entry>> = HashMap::new();
        let mut skipped = Vec::new();
        let mut manifests: Vec<PathBuf> = fs::read_dir(root)
            .map_err(|e| ProfileError::Read(root.into(), e))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json") && p.is_file())
            .collect();
        manifests.sort();
        for manifest in manifests {
            let vendor = manifest.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let v = match read_json(&manifest) {
                Ok(v) => v,
                Err(e) => {
                    skipped.push(e.to_string());
                    continue;
                }
            };
            for kind in [Kind::Machine, Kind::Process, Kind::Filament] {
                let Some(list) = v.get(kind.list_key()).and_then(Value::as_array) else { continue };
                for item in list {
                    let (Some(name), Some(sub)) = (item.get("name").and_then(Value::as_str), item.get("sub_path").and_then(Value::as_str)) else {
                        continue;
                    };
                    index.entry((kind, name.to_string())).or_default().push(Entry {
                        vendor: vendor.clone(),
                        path: root.join(&vendor).join(sub),
                    });
                }
            }
        }
        Ok(Self { root: root.into(), index, skipped })
    }

    /// Anzahl bekannter Profile (für Diagnose).
    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    pub fn contains(&self, kind: Kind, name: &str) -> bool {
        self.index.contains_key(&(kind, name.to_string()))
    }

    fn find(&self, kind: Kind, name: &str, prefer_vendor: Option<&str>) -> Option<&Entry> {
        let list = self.index.get(&(kind, name.to_string()))?;
        prefer_vendor
            .and_then(|pv| list.iter().find(|e| e.vendor == pv))
            .or_else(|| list.iter().find(|e| e.vendor == FILAMENT_LIBRARY))
            .or_else(|| list.first())
    }

    /// Vollständig aufgelöstes Systemprofil `name` (inklusive aller Eltern).
    pub fn resolve(&self, kind: Kind, name: &str) -> Result<Map<String, Value>, ProfileError> {
        self.resolve_inner(kind, name, None, 0)
    }

    fn resolve_inner(&self, kind: Kind, name: &str, vendor: Option<&str>, depth: usize) -> Result<Map<String, Value>, ProfileError> {
        if depth > MAX_DEPTH {
            return Err(ProfileError::Invalid(format!("Vererbung zu tief oder zyklisch bei „{name}“")));
        }
        let entry = self
            .find(kind, name, vendor)
            .ok_or_else(|| {
                let mut msg = format!(
                    "Orca-Systemprofil „{name}“ nicht gefunden in {} ({} Profile bekannt)",
                    self.root.display(),
                    self.index.len()
                );
                if !self.skipped.is_empty() {
                    msg.push_str(&format!("; nicht lesbar: {}", self.skipped.join(" | ")));
                }
                ProfileError::Invalid(msg)
            })?;
        let own = match read_json(&entry.path)? {
            Value::Object(m) => m,
            _ => return Err(ProfileError::Parse(entry.path.clone(), "kein JSON-Objekt".into())),
        };
        let parent = own.get("inherits").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
        let mut merged = match parent {
            Some(p) => self.resolve_inner(kind, &p, Some(&entry.vendor), depth + 1)?,
            None => Map::new(),
        };
        for (k, v) in own {
            merged.insert(k, v);
        }
        Ok(merged)
    }

    /// Löst ein beliebiges Profil (Systemprofil-Erbe + eigene Werte) vollständig auf.
    /// Profile ohne `inherits` werden unverändert, aber bereinigt zurückgegeben.
    pub fn flatten(&self, kind: Kind, profile: &Map<String, Value>) -> Result<Map<String, Value>, ProfileError> {
        let parent = profile.get("inherits").and_then(Value::as_str).filter(|s| !s.is_empty());
        let mut merged = match parent {
            Some(p) => self.resolve(kind, p)?,
            None => Map::new(),
        };
        for (k, v) in profile {
            merged.insert(k.clone(), v.clone());
        }
        Ok(finish(kind, merged))
    }
}

/// Entfernt Vererbungs- und Systemmetadaten und macht das Profil zu einem
/// eigenständigen Benutzerprofil, das mit jedem Drucker kombinierbar ist.
fn finish(kind: Kind, mut m: Map<String, Value>) -> Map<String, Value> {
    for key in ["inherits", "setting_id", "base_id", "include"] {
        m.remove(key);
    }
    m.insert("from".into(), Value::String("User".into()));
    m.insert("instantiation".into(), Value::String("true".into()));
    if kind != Kind::Machine {
        m.insert("compatible_printers".into(), Value::Array(vec![]));
        m.insert("compatible_printers_condition".into(), Value::String(String::new()));
    }
    if kind == Kind::Filament {
        m.insert("compatible_prints".into(), Value::Array(vec![]));
        m.insert("compatible_prints_condition".into(), Value::String(String::new()));
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write(p: &Path, v: Value) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, serde_json::to_string_pretty(&v).unwrap()).unwrap();
    }

    /// Kleiner Profilbaum mit zwei Herstellern, die beide „common“ heißen lassen.
    fn fixture(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("nexus-resolve-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        write(&root.join("Custom.json"), json!({
            "machine_list": [
                {"name": "common", "sub_path": "machine/common.json"},
                {"name": "Meine 0.4", "sub_path": "machine/meine.json"}
            ],
            "process_list": [{"name": "0.2 Standard", "sub_path": "process/std.json"}],
            "filament_list": []
        }));
        write(&root.join("Andere.json"), json!({
            "machine_list": [{"name": "common", "sub_path": "machine/common.json"}]
        }));
        write(&root.join("OrcaFilamentLibrary.json"), json!({
            "filament_list": [
                {"name": "fdm_filament_pla", "sub_path": "filament/pla_base.json"},
                {"name": "Generic PLA", "sub_path": "filament/pla.json"}
            ]
        }));
        write(&root.join("Custom/machine/common.json"), json!({"name": "common", "gcode_flavor": "klipper", "printable_height": "200", "setting_id": "x"}));
        write(&root.join("Andere/machine/common.json"), json!({"name": "common", "gcode_flavor": "marlin"}));
        write(&root.join("Custom/machine/meine.json"), json!({"name": "Meine 0.4", "inherits": "common", "printable_height": "250", "from": "system"}));
        write(&root.join("Custom/process/std.json"), json!({"name": "0.2 Standard", "layer_height": "0.2", "compatible_printers": ["Meine 0.4"]}));
        write(&root.join("OrcaFilamentLibrary/filament/pla_base.json"), json!({"name": "fdm_filament_pla", "nozzle_temperature": ["210"], "filament_type": ["PLA"]}));
        write(&root.join("OrcaFilamentLibrary/filament/pla.json"), json!({"name": "Generic PLA", "inherits": "fdm_filament_pla", "nozzle_temperature": ["220"]}));
        root
    }

    #[test]
    fn kette_wird_zusammengefuehrt_gleicher_hersteller_bevorzugt() {
        let root = fixture("kette");
        let sp = SystemProfiles::load(&root).unwrap();
        let m = sp.resolve(Kind::Machine, "Meine 0.4").unwrap();
        assert_eq!(m["gcode_flavor"], "klipper", "Elternteil vom selben Hersteller");
        assert_eq!(m["printable_height"], "250", "Kind überschreibt Elternteil");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn benutzerprofil_wird_flach_und_kompatibel() {
        let root = fixture("flach");
        let sp = SystemProfiles::load(&root).unwrap();
        let user = json!({"type": "process", "name": "Mein Prozess", "inherits": "0.2 Standard", "from": "User", "wall_loops": "3"});
        let flat = sp.flatten(Kind::Process, user.as_object().unwrap()).unwrap();
        assert_eq!(flat["layer_height"], "0.2");
        assert_eq!(flat["wall_loops"], "3");
        assert_eq!(flat["name"], "Mein Prozess");
        assert_eq!(flat["from"], "User");
        assert!(flat.get("inherits").is_none());
        assert_eq!(flat["compatible_printers"], json!([]));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn filament_aus_bibliothek() {
        let root = fixture("filament");
        let sp = SystemProfiles::load(&root).unwrap();
        let user = json!({"type": "filament", "name": "F", "inherits": "Generic PLA", "hot_plate_temp": ["60"]});
        let flat = sp.flatten(Kind::Filament, user.as_object().unwrap()).unwrap();
        assert_eq!(flat["nozzle_temperature"], json!(["220"]));
        assert_eq!(flat["filament_type"], json!(["PLA"]));
        assert_eq!(flat["hot_plate_temp"], json!(["60"]));
        assert!(flat.get("setting_id").is_none());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn unbekanntes_elternprofil_wird_gemeldet() {
        let root = fixture("unbekannt");
        let sp = SystemProfiles::load(&root).unwrap();
        let user = json!({"inherits": "Gibt es nicht"});
        let err = sp.flatten(Kind::Machine, user.as_object().unwrap()).unwrap_err().to_string();
        assert!(err.contains("Gibt es nicht"), "{err}");
        fs::remove_dir_all(&root).unwrap();
    }

    /// Prüft gegen echte Orca-Profile, wenn NEXUS_ORCA_PROFILES gesetzt ist.
    #[test]
    fn echte_orca_profile() {
        let Some(root) = std::env::var_os("NEXUS_ORCA_PROFILES") else { return };
        let sp = SystemProfiles::load(Path::new(&root)).unwrap();
        let m = sp.resolve(Kind::Machine, "MyKlipper 0.4 nozzle").unwrap();
        assert_eq!(m["gcode_flavor"], "klipper");
        let p = sp.resolve(Kind::Process, "0.20mm Standard @MyKlipper").unwrap();
        assert_eq!(p["layer_height"], "0.2");
        let f = sp.resolve(Kind::Filament, "Generic PLA @System").unwrap();
        assert_eq!(f["filament_type"], json!(["PLA"]));
    }
}
