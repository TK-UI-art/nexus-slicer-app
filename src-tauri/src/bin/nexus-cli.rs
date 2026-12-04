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
use nexus_slicer_lib::profile::{NexusProfile, ProfileSource};

const HILFE: &str = "\
nexus-cli – Nexus Slicer ohne Oberfläche

Befehle:
  slice --profil P.toml [--orca PFAD] [--ausgabe DIR] [--ohne-anordnen] MODELL...
  slice --orca-profile MASCHINE.json PROZESS.json FILAMENT.json [--orca PFAD] [--ausgabe DIR] MODELL...
  orca-json --profil P.toml --ausgabe DIR     Orca-Profile aus Nexus-Profil erzeugen
  platte --profil P.toml [--orca PFAD] [--ausgabe DIR] DATEI@X,Y[,DREHUNG[,SKALIERUNG]][%SCHLÜSSEL=WERT...]...
                                              Modelle an festen Positionen slicen (ohne Anordnen),
                                              optional mit eigenen Orca-Einstellungen je Objekt;
                                              --teil TYP:KÖRPER:GRÖSSE@DX,DY,DZ[%SCHLÜSSEL=WERT] hängt an das
                                              vorige Modell einen Grundkörper (wuerfel/zylinder/kugel) als
                                              modifier_part, negative_part, support_blocker … an;
                                              --bereich VON:BIS%SCHLÜSSEL=WERT setzt einen Höhenbereich,
                                              --adaptiv QUALITÄT variable Schichthöhe (0 fein … 1 schnell),
                                              --male stuetzen|naht:erzwingen|blockieren:unten|x+ (Test; x+ = äußerste 20 % in +X)
  aufloesen --profil P.toml [--orca PFAD] [--ausgabe DIR]
                                              Profil von Orca vollständig auflösen lassen (JSON)
  gcode-info DATEI.gcode                      Druckzeit, Filament, Schichten, Umriss der Bahnen
  vergleich [--nur-befehle] A.gcode B.gcode   G-Code vergleichen (Exit 0 = gleich)
  finde-orca                                  Orca-Installation suchen
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("slice") => cmd_slice(&args[1..]),
        Some("orca-json") => cmd_orca_json(&args[1..]),
        Some("vergleich") => cmd_vergleich(&args[1..]),
        Some("platte") => cmd_platte(&args[1..]),
        Some("gcode-info") => cmd_gcode_info(&args[1..]),
        Some("aufloesen") => cmd_aufloesen(&args[1..]),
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
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--profil" => profil = Some(PathBuf::from(take_value(args, &mut i, "--profil")?)),
            "--ausgabe" => ausgabe = Some(PathBuf::from(take_value(args, &mut i, "--ausgabe")?)),
            o => return Err(format!("Unbekannte Option {o}")),
        }
        i += 1;
    }
    let (Some(profil), Some(ausgabe)) = (profil, ausgabe) else {
        return Err("--profil und --ausgabe angeben".into());
    };
    let p = NexusProfile::load(&profil).map_err(|e| e.to_string())?;
    let paths = p.write_orca_files(&ausgabe).map_err(|e| e.to_string())?;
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

fn cmd_platte(args: &[String]) -> Result<ExitCode, String> {
    use nexus_slicer_lib::mesh::{self, Placement};
    let mut profil: Option<PathBuf> = None;
    let mut orca: Option<PathBuf> = None;
    let mut ausgabe = PathBuf::from("nexus-ausgabe");
    let mut teile: Vec<(PathBuf, Placement, std::collections::BTreeMap<String, String>)> = Vec::new();
    // Zusatzteile je Objekt: (Objektindex, Typ, Netz, Verschiebung, Einstellungen)
    #[allow(clippy::type_complexity)]
    let mut bereiche: Vec<(usize, f64, f64, std::collections::BTreeMap<String, String>)> = Vec::new();
    let mut adaptiv: Vec<(usize, f32)> = Vec::new();
    // (Objekt, naht?, Zustand, Regel)
    let mut malen: Vec<(usize, bool, u8, String)> = Vec::new();
    let mut zusatz: Vec<(usize, String, mesh::Mesh, [f32; 3], std::collections::BTreeMap<String, String>)> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--profil" => profil = Some(take_value(args, &mut i, "--profil")?.into()),
            "--orca" => orca = Some(take_value(args, &mut i, "--orca")?.into()),
            "--ausgabe" => ausgabe = take_value(args, &mut i, "--ausgabe")?.into(),
            "--bereich" => {
                // VON:BIS%schlüssel=wert… – Höhenbereich für das zuletzt genannte Modell.
                let v = take_value(args, &mut i, "--bereich")?;
                let obj = teile.len().checked_sub(1).ok_or("--bereich erst nach einem Modell angeben")?;
                let mut stuecke = v.split('%');
                let (a, b) = stuecke.next().unwrap_or_default().split_once(':').ok_or("--bereich: erwartet VON:BIS")?;
                let mut eigene = std::collections::BTreeMap::new();
                for kv in stuecke.filter(|x| !x.is_empty()) {
                    let (k, w) = kv.split_once('=').ok_or_else(|| format!("{kv}: erwartet SCHLÜSSEL=WERT"))?;
                    eigene.insert(k.to_string(), w.to_string());
                }
                bereiche.push((obj, a.parse().map_err(|_| "--bereich: VON")?, b.parse().map_err(|_| "--bereich: BIS")?, eigene));
            }
            "--male" => {
                // stuetzen|naht:erzwingen|blockieren:unten|x+ – einfache Mal-Regel für Tests.
                let v = take_value(args, &mut i, "--male")?;
                let obj = teile.len().checked_sub(1).ok_or("--male erst nach einem Modell angeben")?;
                let k: Vec<&str> = v.split(':').collect();
                if k.len() != 3 {
                    return Err("--male: erwartet ART:MODUS:REGEL".into());
                }
                malen.push((obj, k[0] == "naht", if k[1] == "blockieren" { 2 } else { 1 }, k[2].to_string()));
            }
            "--adaptiv" => {
                // QUALITÄT (0 fein … 1 schnell) – variable Schichthöhe für das zuletzt genannte Modell.
                let v = take_value(args, &mut i, "--adaptiv")?;
                let obj = teile.len().checked_sub(1).ok_or("--adaptiv erst nach einem Modell angeben")?;
                adaptiv.push((obj, v.parse().map_err(|_| "--adaptiv: Zahl erwartet")?));
            }
            "--teil" => {
                // TYP:KÖRPER:GRÖSSE@DX,DY,DZ[%schlüssel=wert…] – gehört zum zuletzt genannten Modell.
                let v = take_value(args, &mut i, "--teil")?;
                let obj = teile.len().checked_sub(1).ok_or("--teil erst nach einem Modell angeben")?;
                let (kopf, rest) = v.split_once('@').ok_or("--teil: erwartet TYP:KÖRPER:GRÖSSE@DX,DY,DZ")?;
                let k: Vec<&str> = kopf.split(':').collect();
                if k.len() != 3 {
                    return Err("--teil: erwartet TYP:KÖRPER:GRÖSSE".into());
                }
                let groesse: f32 = k[2].parse().map_err(|_| "--teil: Größe ist keine Zahl")?;
                let m = mesh::grundkoerper(k[1], groesse).ok_or_else(|| format!("Unbekannter Körper {}", k[1]))?;
                let mut stuecke = rest.split('%');
                let d: Vec<f32> = stuecke.next().unwrap_or_default().split(',').map(|x| x.parse().unwrap_or(0.0)).collect();
                let mut eigene = std::collections::BTreeMap::new();
                for kv in stuecke.filter(|x| !x.is_empty()) {
                    let (a, b) = kv.split_once('=').ok_or_else(|| format!("{kv}: erwartet SCHLÜSSEL=WERT"))?;
                    eigene.insert(a.to_string(), b.to_string());
                }
                zusatz.push((obj, k[0].to_string(), m, [d.first().copied().unwrap_or(0.0), d.get(1).copied().unwrap_or(0.0), d.get(2).copied().unwrap_or(0.0)], eigene));
            }
            other if other.starts_with("--") => return Err(format!("Unbekannte Option {other}")),
            teil => {
                let (datei, rest) = teil.rsplit_once('@').ok_or_else(|| format!("{teil}: erwartet DATEI@X,Y"))?;
                let mut stuecke = rest.split('%');
                let lage = stuecke.next().unwrap_or_default();
                let mut eigene = std::collections::BTreeMap::new();
                for kv in stuecke.filter(|k| !k.is_empty()) {
                    let (k, v) = kv.split_once('=').ok_or_else(|| format!("{kv}: erwartet SCHLÜSSEL=WERT"))?;
                    eigene.insert(k.to_string(), v.to_string());
                }
                let w: Vec<f32> = lage.split(',').map(|v| v.parse().map_err(|_| format!("Ungültige Zahl in {lage}"))).collect::<Result<_, _>>()?;
                if w.len() < 2 {
                    return Err(format!("{teil}: mindestens X und Y angeben"));
                }
                teile.push((
                    datei.into(),
                    Placement::new(w[0], w[1], w.get(2).copied().unwrap_or(0.0), w.get(3).copied().unwrap_or(1.0)),
                    eigene,
                ));
            }
        }
        i += 1;
    }
    let profil = profil.ok_or("--profil angeben")?;
    if teile.is_empty() {
        return Err("Mindestens ein Modell angeben".into());
    }
    let meshes: Vec<(String, mesh::Mesh)> = teile
        .iter()
        .map(|(d, _, _)| {
            let m = mesh::load(d).map_err(|e| format!("{}: {e}", d.display()))?;
            Ok((d.file_stem().unwrap_or_default().to_string_lossy().into_owned(), m))
        })
        .collect::<Result<_, String>>()?;
    std::fs::create_dir_all(&ausgabe).map_err(|e| e.to_string())?;
    let platte = ausgabe.join("platte.3mf");
    let profile: Vec<Option<Vec<f64>>> = (0..meshes.len())
        .map(|i| {
            adaptiv.iter().find(|a| a.0 == i).map(|&(_, q)| {
                let p = nexus_slicer_lib::schichthoehe::Parameter { erste: 0.2, normal: 0.2, min: 0.08, max: 0.28 };
                nexus_slicer_lib::schichthoehe::adaptiv(&meshes[i].1, &teile[i].1.matrix(), p, q)
            })
        })
        .collect();
    let bemalung: Vec<(Option<Vec<u8>>, Option<Vec<u8>>)> = (0..meshes.len())
        .map(|i| {
            let m = &meshes[i].1;
            let mut st: Option<Vec<u8>> = None;
            let mut na: Option<Vec<u8>> = None;
            let max_x = m.vertices.iter().map(|v| v[0]).fold(f32::MIN, f32::max);
            for (_, naht, zustand, regel) in malen.iter().filter(|x| x.0 == i) {
                let ziel = if *naht { &mut na } else { &mut st };
                let v = ziel.get_or_insert_with(|| vec![0; m.triangles.len()]);
                for (ti, t) in m.triangles.iter().enumerate() {
                    let (a, b, c) = (m.vertices[t[0] as usize], m.vertices[t[1] as usize], m.vertices[t[2] as usize]);
                    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                    let w = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                    let n = [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]];
                    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-12);
                    let nz = n[2] / l;
                    let cx = (a[0] + b[0] + c[0]) / 3.0;
                    let treffer = match regel.as_str() {
                        "unten" => nz < -0.5 && (a[2] + b[2] + c[2]) / 3.0 > 0.5,
                        "x+" => cx > 0.8 * max_x && nz.abs() < 0.5,
                        _ => false,
                    };
                    if treffer {
                        v[ti] = *zustand;
                    }
                }
            }
            (st, na)
        })
        .collect();
    let items: Vec<mesh::PlateItem> = meshes
        .iter()
        .zip(&teile)
        .enumerate()
        .map(|(i, ((n, m), (_, p, e)))| mesh::PlateItem {
            name: n.as_str(),
            mesh: m,
            placement: *p,
            settings: e,
            parts: zusatz
                .iter()
                .filter(|z| z.0 == i)
                .map(|(_, typ, zm, d, ze)| {
                    let mut matrix = mesh::Matrix::IDENTITY;
                    matrix.0[3] = *d;
                    mesh::PlatePart { name: typ.as_str(), mesh: zm, subtype: typ.as_str(), matrix, settings: ze }
                })
                .collect(),
            ranges: bereiche.iter().filter(|b| b.0 == i).map(|b| (b.1, b.2, &b.3)).collect(),
            layer_profile: profile[i].as_deref(),
            paint_supports: bemalung[i].0.as_deref(),
            paint_seam: bemalung[i].1.as_deref(),
        })
        .collect();
    mesh::write_plate_3mf(&platte, &items).map_err(|e| e.to_string())?;
    let cli = match orca {
        Some(p) => OrcaCli::new(p),
        None => OrcaCli::locate().map_err(|e| e.to_string())?,
    };
    let job = SliceJob {
        models: vec![platte],
        profiles: ProfileSource::Nexus(NexusProfile::load(&profil).map_err(|e| e.to_string())?),
        output_dir: ausgabe,
        arrange: false,
        orient: false,
    };
    let r = cli
        .slice_with_progress(&job, &|p| eprintln!("{:>3.0} % {}", p.prozent, p.meldung))
        .map_err(|e| e.to_string())?;
    for g in &r.gcode_files {
        println!("{}", g.display());
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_gcode_info(args: &[String]) -> Result<ExitCode, String> {
    let [datei] = args else { return Err("Genau eine G-Code-Datei angeben".into()) };
    let text = std::fs::read_to_string(datei).map_err(|e| format!("{datei}: {e}"))?;
    let p = nexus_slicer_lib::gcode_preview::parse(&text);
    println!("{}", serde_json::to_string_pretty(&p.info).map_err(|e| e.to_string())?);
    Ok(ExitCode::SUCCESS)
}

fn cmd_aufloesen(args: &[String]) -> Result<ExitCode, String> {
    let mut profil: Option<PathBuf> = None;
    let mut orca: Option<PathBuf> = None;
    let mut ausgabe = std::env::temp_dir().join("nexus-aufloesen");
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--profil" => profil = Some(take_value(args, &mut i, "--profil")?.into()),
            "--orca" => orca = Some(take_value(args, &mut i, "--orca")?.into()),
            "--ausgabe" => ausgabe = take_value(args, &mut i, "--ausgabe")?.into(),
            o => return Err(format!("Unbekannte Option {o}")),
        }
        i += 1;
    }
    let profil = profil.ok_or("--profil angeben")?;
    let cli = match orca {
        Some(p) => OrcaCli::new(p),
        None => OrcaCli::locate().map_err(|e| e.to_string())?,
    };
    let p = ProfileSource::Nexus(NexusProfile::load(&profil).map_err(|e| e.to_string())?);
    let m = cli.resolve(&p, &ausgabe).map_err(|e| e.to_string())?;
    println!("{}", serde_json::to_string_pretty(&m).map_err(|e| e.to_string())?);
    Ok(ExitCode::SUCCESS)
}
