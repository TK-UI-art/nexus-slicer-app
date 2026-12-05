//! Import von Projekt-3MF-Dateien aus Bambu Studio und OrcaSlicer (z. B. von MakerWorld).
//!
//! Übernommen werden Objekte mit allen Teilen (normale Teile, Modifier, negative Körper, Stützen-Blocker
//! und -Erzwinger), Objekt- und Teileinstellungen, Platten und ungeteilte Bemalung (Stützen, Naht).
//! Die Drucker-, Filament- und Prozesseinstellungen der Datei (`project_settings.config`) werden bewusst
//! nicht übernommen: Es gilt das eigene Profil.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::mesh::{Matrix, Mesh, MeshError};

/// Ein Teil eines importierten Objekts, schon in Plattenlage (Weltkoordinaten der Quelldatei).
#[derive(Debug, Clone)]
pub struct ImportTeil {
    pub name: String,
    /// normal_part, modifier_part, negative_part, support_blocker, support_enforcer
    pub typ: String,
    pub mesh: Mesh,
    pub einstellungen: BTreeMap<String, String>,
    /// Ungeteilte Bemalung je Dreieck (0 / 1 erzwingen / 2 blockieren), falls vorhanden.
    pub stuetzen: Option<Vec<u8>>,
    pub naht: Option<Vec<u8>>,
    /// Filament (Extruder ab 1) laut Datei; Nexus druckt noch einfarbig.
    pub extruder: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct ImportObjekt {
    pub name: String,
    /// Platte der Quelldatei (ab 0).
    pub platte: usize,
    pub einstellungen: BTreeMap<String, String>,
    pub teile: Vec<ImportTeil>,
}

#[derive(Debug, Default)]
pub struct ImportProjekt {
    pub objekte: Vec<ImportObjekt>,
    /// Anzahl der Platten der Quelldatei (mindestens 1).
    pub platten: usize,
    /// Anzahl der Objekte mit mehreren Filamenten (für einen Hinweis).
    pub mehrfarbig: bool,
    /// Bemalung, die wegen feiner Unterteilung nicht übernommen werden konnte.
    pub bemalung_vereinfacht: bool,
}

/// Schlüssel, die keine Druckeinstellungen sind.
const META: &[&str] = &[
    "name", "matrix", "source_file", "source_object_id", "source_volume_id", "source_offset_x", "source_offset_y", "source_offset_z",
    "source_in_inches", "source_in_meters", "extruder", "volume_type", "mesh_stat", "identify_id", "instance_id", "object_id",
];

#[derive(Default)]
struct Roh {
    mesh: Mesh,
    stuetzen: Vec<String>,
    naht: Vec<String>,
    farbe: Vec<String>,
    /// Komponenten: (Schlüssel „Pfad#id“, Lage)
    components: Vec<(String, Matrix)>,
}

fn attr(e: &quick_xml::events::BytesStart, name: &[u8]) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.local_name().as_ref() == name).and_then(|a| a.unescape_value().ok()).map(|v| v.into_owned())
}

fn norm_pfad(p: &str) -> String {
    p.trim_start_matches('/').to_string()
}

fn lies_model(xml: &str, datei: &str, objekte: &mut HashMap<String, Roh>, build: &mut Vec<(String, Matrix)>, skala: &mut f32) -> Result<(), MeshError> {
    let mut reader = Reader::from_str(xml);
    let mut aktuell: Option<String> = None;
    let mut im_build = false;
    loop {
        let ev = reader.read_event().map_err(|e| MeshError::ThreeMf(e.to_string()))?;
        match ev {
            Event::Eof => break,
            Event::Start(ref e) | Event::Empty(ref e) => {
                let leer = matches!(ev, Event::Empty(_));
                match e.local_name().as_ref() {
                    b"model" => {
                        *skala = match attr(e, b"unit").as_deref() {
                            Some("micron") => 0.001,
                            Some("centimeter") => 10.0,
                            Some("inch") => 25.4,
                            Some("foot") => 304.8,
                            Some("meter") => 1000.0,
                            _ => 1.0,
                        };
                    }
                    b"object" => {
                        let id = attr(e, b"id").ok_or_else(|| MeshError::ThreeMf("object ohne id".into()))?;
                        let key = format!("{datei}#{id}");
                        objekte.insert(key.clone(), Roh::default());
                        if !leer {
                            aktuell = Some(key);
                        }
                    }
                    b"vertex" => {
                        if let Some(o) = aktuell.as_ref().and_then(|k| objekte.get_mut(k)) {
                            let c = |n: &[u8]| attr(e, n).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
                            o.mesh.vertices.push([c(b"x"), c(b"y"), c(b"z")]);
                        }
                    }
                    b"triangle" => {
                        if let Some(o) = aktuell.as_ref().and_then(|k| objekte.get_mut(k)) {
                            let c = |n: &[u8]| attr(e, n).and_then(|v| v.parse::<u32>().ok());
                            if let (Some(a), Some(b), Some(cc)) = (c(b"v1"), c(b"v2"), c(b"v3")) {
                                o.mesh.triangles.push([a, b, cc]);
                                // Bemalung: Bambu/Orca „paint_supports“, „paint_seam“, „paint_color“; PrusaSlicer „slic3rpe:…“
                                let p = |namen: &[&[u8]]| namen.iter().find_map(|n| attr(e, n)).unwrap_or_default();
                                o.stuetzen.push(p(&[b"paint_supports", b"custom_supports"]));
                                o.naht.push(p(&[b"paint_seam", b"custom_seam"]));
                                o.farbe.push(p(&[b"paint_color", b"mmu_segmentation"]));
                            }
                        }
                    }
                    b"component" => {
                        if let Some(o) = aktuell.as_ref().and_then(|k| objekte.get_mut(k)) {
                            if let Some(oid) = attr(e, b"objectid") {
                                let pfad = attr(e, b"path").map(|p| norm_pfad(&p)).unwrap_or_else(|| datei.to_string());
                                let m = attr(e, b"transform").and_then(|t| Matrix::parse(&t)).unwrap_or(Matrix::IDENTITY);
                                o.components.push((format!("{pfad}#{oid}"), m));
                            }
                        }
                    }
                    b"build" => im_build = !leer,
                    b"item" if im_build => {
                        if let Some(oid) = attr(e, b"objectid") {
                            let m = attr(e, b"transform").and_then(|t| Matrix::parse(&t)).unwrap_or(Matrix::IDENTITY);
                            build.push((format!("{datei}#{oid}"), m));
                        }
                    }
                    _ => {}
                }
            }
            Event::End(ref e) => match e.local_name().as_ref() {
                b"object" => aktuell = None,
                b"build" => im_build = false,
                _ => {}
            },
            _ => {}
        }
    }
    Ok(())
}

#[derive(Default, Debug)]
struct ObjEinst {
    name: Option<String>,
    werte: BTreeMap<String, String>,
    extruder: Option<u32>,
    /// Teile nach Objektnummer der Komponente
    teile: HashMap<String, TeilEinst>,
}

#[derive(Default, Debug, Clone)]
struct TeilEinst {
    name: Option<String>,
    typ: String,
    werte: BTreeMap<String, String>,
    extruder: Option<u32>,
}

/// model_settings.config: Einstellungen je Objekt und Teil sowie Platten (Objektnummer → Platte).
fn lies_einstellungen(xml: &str) -> (HashMap<String, ObjEinst>, HashMap<String, usize>, usize) {
    let mut objekte: HashMap<String, ObjEinst> = HashMap::new();
    let mut platte_von: HashMap<String, usize> = HashMap::new();
    let mut platten = 0usize;
    let mut reader = Reader::from_str(xml);
    let mut obj: Option<String> = None;
    let mut teil: Option<String> = None;
    let mut in_platte = false;
    let mut in_instanz = false;
    loop {
        let Ok(ev) = reader.read_event() else { break };
        match ev {
            Event::Eof => break,
            Event::Start(ref e) | Event::Empty(ref e) => {
                let leer = matches!(ev, Event::Empty(_));
                match e.local_name().as_ref() {
                    b"object" if !in_platte => {
                        if let Some(id) = attr(e, b"id") {
                            objekte.entry(id.clone()).or_default();
                            if !leer {
                                obj = Some(id);
                            }
                        }
                    }
                    b"part" | b"volume" => {
                        if let (Some(o), Some(id)) = (obj.as_ref(), attr(e, b"id")) {
                            let typ = attr(e, b"subtype").unwrap_or_else(|| "normal_part".into());
                            objekte.get_mut(o).unwrap().teile.insert(id.clone(), TeilEinst { typ, ..Default::default() });
                            if !leer {
                                teil = Some(id);
                            }
                        }
                    }
                    b"plate" => {
                        in_platte = true;
                        platten += 1;
                    }
                    b"model_instance" if in_platte => in_instanz = true,
                    b"metadata" => {
                        let (Some(k), Some(v)) = (attr(e, b"key"), attr(e, b"value")) else { continue };
                        if in_platte {
                            if in_instanz && k == "object_id" {
                                platte_von.entry(v).or_insert(platten.saturating_sub(1));
                            }
                            continue;
                        }
                        let Some(o) = obj.as_ref().and_then(|o| objekte.get_mut(o)) else { continue };
                        if let Some(t) = teil.as_ref().and_then(|t| o.teile.get_mut(t)) {
                            match k.as_str() {
                                "name" => t.name = Some(v),
                                "extruder" => t.extruder = v.parse().ok(),
                                "volume_type" => {
                                    // PrusaSlicer-Schreibweise
                                    t.typ = match v.as_str() {
                                        "ModelPart" => "normal_part",
                                        "NegativeVolume" => "negative_part",
                                        "ParameterModifier" => "modifier_part",
                                        "SupportBlocker" => "support_blocker",
                                        "SupportEnforcer" => "support_enforcer",
                                        _ => "normal_part",
                                    }
                                    .into()
                                }
                                _ if META.contains(&k.as_str()) => {}
                                _ => {
                                    t.werte.insert(k, v);
                                }
                            }
                        } else {
                            match k.as_str() {
                                "name" => o.name = Some(v),
                                "extruder" => o.extruder = v.parse().ok(),
                                _ if META.contains(&k.as_str()) => {}
                                _ => {
                                    o.werte.insert(k, v);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Event::End(ref e) => match e.local_name().as_ref() {
                b"object" if !in_platte => obj = None,
                b"part" | b"volume" => teil = None,
                b"plate" => in_platte = false,
                b"model_instance" => in_instanz = false,
                _ => {}
            },
            _ => {}
        }
    }
    (objekte, platte_von, platten.max(1))
}

/// Ungeteilte Bemalung: eine Hexziffer „4“ (erzwingen) oder „8“ (blockieren). Geteilte Dreiecke
/// (längere Zeichenketten) werden nach dem häufigsten Zustand ihrer Blätter grob übernommen.
fn bemalung(werte: &[String], vereinfacht: &mut bool) -> Option<Vec<u8>> {
    if werte.iter().all(|w| w.is_empty()) {
        return None;
    }
    Some(
        werte
            .iter()
            .map(|w| match w.as_str() {
                "" => 0,
                "4" => 1,
                "8" => 2,
                _ => {
                    *vereinfacht = true;
                    // Häufigste Zustandsziffer (4 oder 8) in der Zeichenkette.
                    let (n4, n8) = (w.matches('4').count(), w.matches('8').count());
                    if n4 == 0 && n8 == 0 {
                        0
                    } else if n4 >= n8 {
                        1
                    } else {
                        2
                    }
                }
            })
            .collect(),
    )
}

/// Liest eine Projekt-3MF. `None`, wenn die Datei keine Projektangaben (model_settings.config) hat;
/// dann genügt das einfache Laden als ein Modell.
pub fn lies_projekt(bytes: &[u8]) -> Result<Option<ImportProjekt>, MeshError> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| MeshError::ThreeMf(e.to_string()))?;
    let namen: Vec<String> = zip.file_names().map(str::to_owned).collect();
    let einst_name = namen.iter().find(|n| n.eq_ignore_ascii_case("Metadata/model_settings.config") || n.eq_ignore_ascii_case("Metadata/Slic3r_PE_model.config"));
    let Some(einst_name) = einst_name.cloned() else { return Ok(None) };
    // Eigene Nexus-Projekte laufen über ihren eigenen Weg.
    if namen.iter().any(|n| n == crate::mesh::NEXUS_PROJEKT) {
        return Ok(None);
    }
    let mut xml = String::new();
    zip.by_name(&einst_name).map_err(|e| MeshError::ThreeMf(e.to_string()))?.read_to_string(&mut xml)?;
    let (einst, platte_von, platten) = lies_einstellungen(&xml);

    let mut roh: HashMap<String, Roh> = HashMap::new();
    let mut build = Vec::new();
    let mut skala = 1.0f32;
    let mut modelle: Vec<String> = namen.iter().filter(|n| n.to_ascii_lowercase().ends_with(".model")).cloned().collect();
    modelle.sort_by_key(|n| n.eq_ignore_ascii_case("3D/3dmodel.model"));
    for n in &modelle {
        let mut x = String::new();
        zip.by_name(n).map_err(|e| MeshError::ThreeMf(e.to_string()))?.read_to_string(&mut x)?;
        let mut b = Vec::new();
        let mut s = 1.0;
        lies_model(&x, &norm_pfad(n), &mut roh, &mut b, &mut s)?;
        if n.eq_ignore_ascii_case("3D/3dmodel.model") {
            build = b;
            skala = s;
        }
    }
    let einheit = Matrix([[skala, 0.0, 0.0], [0.0, skala, 0.0], [0.0, 0.0, skala], [0.0, 0.0, 0.0]]);

    let mut projekt = ImportProjekt { platten, ..Default::default() };
    let mut vereinfacht = false;
    for (key, item) in &build {
        let Some(o) = roh.get(key) else { continue };
        let id = key.rsplit('#').next().unwrap_or_default().to_string();
        let leer = ObjEinst::default();
        let oe = einst.get(&id).unwrap_or(&leer);
        let welt = item.then(&einheit);
        // Volumen sammeln: Komponenten (je eines) oder das Netz des Objekts selbst.
        let mut teile = Vec::new();
        let mut volumen: Vec<(String, Matrix)> = Vec::new();
        if o.components.is_empty() {
            volumen.push((key.clone(), Matrix::IDENTITY));
        } else {
            volumen.extend(o.components.iter().cloned());
        }
        for (vkey, vm) in volumen {
            let Some(v) = roh.get(&vkey) else { continue };
            if v.mesh.triangles.is_empty() {
                continue;
            }
            if v.mesh.triangles.iter().flatten().any(|&i| i as usize >= v.mesh.vertices.len()) {
                return Err(MeshError::ThreeMf(format!("Dreieck verweist auf fehlenden Punkt in {vkey}")));
            }
            let vid = vkey.rsplit('#').next().unwrap_or_default();
            let te = oe.teile.get(vid).cloned().unwrap_or(TeilEinst { typ: "normal_part".into(), ..Default::default() });
            let mut mesh = Mesh::default();
            mesh.append(&v.mesh, &vm.then(&welt));
            teile.push(ImportTeil {
                name: te.name.clone().or_else(|| oe.name.clone()).unwrap_or_else(|| "Teil".into()),
                typ: te.typ.clone(),
                mesh,
                einstellungen: te.werte.clone(),
                stuetzen: bemalung(&v.stuetzen, &mut vereinfacht),
                naht: bemalung(&v.naht, &mut vereinfacht),
                extruder: te.extruder.or(oe.extruder),
            });
            if v.farbe.iter().any(|f| !f.is_empty()) {
                projekt.mehrfarbig = true;
            }
        }
        // Das Hauptnetz zuerst (erstes normales Teil), damit Lage und Höhe daran hängen.
        if let Some(i) = teile.iter().position(|t| t.typ == "normal_part") {
            let t = teile.remove(i);
            teile.insert(0, t);
        } else {
            continue; // nur Modifier ohne Körper: nichts zu drucken
        }
        let extruder: std::collections::HashSet<u32> = teile.iter().filter(|t| t.typ == "normal_part").filter_map(|t| t.extruder).collect();
        if extruder.len() > 1 {
            projekt.mehrfarbig = true;
        }
        projekt.objekte.push(ImportObjekt {
            name: oe.name.clone().unwrap_or_else(|| format!("Objekt {id}")),
            platte: platte_von.get(&id).copied().unwrap_or(0),
            einstellungen: oe.werte.clone(),
            teile,
        });
    }
    projekt.bemalung_vereinfacht = vereinfacht;
    Ok(Some(projekt))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kleines Projekt wie Bambu Studio es schreibt: Objekt aus zwei Komponenten in einer Unterdatei,
    /// davon ein Modifier mit eigener Füllung; zwei Platten.
    fn beispiel() -> Vec<u8> {
        let wuerfel = |id: u32, paint: &str| {
            let v = [[0., 0., 0.], [10., 0., 0.], [0., 10., 0.], [10., 10., 0.], [0., 0., 10.], [10., 0., 10.], [0., 10., 10.], [10., 10., 10.]];
            let t = [[0, 2, 3], [0, 3, 1], [4, 5, 7], [4, 7, 6], [0, 1, 5], [0, 5, 4], [2, 6, 7], [2, 7, 3], [0, 4, 6], [0, 6, 2], [1, 3, 7], [1, 7, 5]];
            let mut s = format!("<object id=\"{id}\" type=\"model\"><mesh><vertices>");
            for p in v {
                s += &format!("<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>", p[0], p[1], p[2]);
            }
            s += "</vertices><triangles>";
            for (i, d) in t.iter().enumerate() {
                let a = if i == 0 { paint } else { "" };
                s += &format!("<triangle v1=\"{}\" v2=\"{}\" v3=\"{}\"{a}/>", d[0], d[1], d[2]);
            }
            s + "</triangles></mesh></object>"
        };
        let unter = format!("<?xml version=\"1.0\"?><model unit=\"millimeter\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\"><resources>{}{}{}</resources><build/></model>", wuerfel(1, " paint_supports=\"4\""), wuerfel(2, ""), wuerfel(3, ""));
        let haupt = r#"<?xml version="1.0"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06"><resources>
<object id="10" type="model"><components><component p:path="/3D/Objects/a.model" objectid="1"/><component p:path="/3D/Objects/a.model" objectid="2" transform="1 0 0 0 1 0 0 0 1 2 2 5"/></components></object>
<object id="11" type="model"><components><component p:path="/3D/Objects/a.model" objectid="3"/></components></object>
</resources><build><item objectid="10" transform="1 0 0 0 1 0 0 0 1 100 100 0"/><item objectid="11" transform="1 0 0 0 1 0 0 0 1 300 100 0"/></build></model>"#;
        let einst = r#"<?xml version="1.0" encoding="UTF-8"?><config>
<object id="10"><metadata key="name" value="Halter"/><metadata key="wall_loops" value="4"/><metadata key="extruder" value="1"/>
<part id="1" subtype="normal_part"><metadata key="name" value="Körper"/><metadata key="matrix" value="1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1"/></part>
<part id="2" subtype="modifier_part"><metadata key="name" value="Verstärkung"/><metadata key="sparse_infill_density" value="80%"/></part></object>
<object id="11"><metadata key="name" value="Deckel"/><part id="3" subtype="normal_part"/></object>
<plate><metadata key="plater_id" value="1"/><model_instance><metadata key="object_id" value="10"/></model_instance></plate>
<plate><metadata key="plater_id" value="2"/><model_instance><metadata key="object_id" value="11"/></model_instance></plate>
</config>"#;
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            use std::io::Write;
            let mut z = zip::ZipWriter::new(&mut buf);
            let o: zip::write::SimpleFileOptions = Default::default();
            z.start_file("3D/3dmodel.model", o).unwrap();
            z.write_all(haupt.as_bytes()).unwrap();
            z.start_file("3D/Objects/a.model", o).unwrap();
            z.write_all(unter.as_bytes()).unwrap();
            z.start_file("Metadata/model_settings.config", o).unwrap();
            z.write_all(einst.as_bytes()).unwrap();
            z.start_file("Metadata/project_settings.config", o).unwrap();
            z.write_all(br#"{"printable_area":["0x0","256x0","256x256","0x256"]}"#).unwrap();
            z.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn bambu_projekt() {
        let p = lies_projekt(&beispiel()).unwrap().unwrap();
        assert_eq!(p.platten, 2);
        assert_eq!(p.objekte.len(), 2);
        let h = &p.objekte[0];
        assert_eq!((h.name.as_str(), h.platte), ("Halter", 0));
        assert_eq!(h.einstellungen.get("wall_loops").map(String::as_str), Some("4"));
        assert!(!h.einstellungen.contains_key("extruder"));
        assert_eq!(h.teile.len(), 2);
        assert_eq!((h.teile[0].name.as_str(), h.teile[0].typ.as_str()), ("Körper", "normal_part"));
        assert_eq!(h.teile[1].typ, "modifier_part");
        assert_eq!(h.teile[1].einstellungen.get("sparse_infill_density").map(String::as_str), Some("80%"));
        // Lage: Bauauftrag (100,100) + Komponente (2,2,5)
        let b = h.teile[1].mesh.bounds().unwrap();
        assert_eq!((b.min[0], b.min[1], b.min[2]), (102.0, 102.0, 5.0));
        assert_eq!(h.teile[0].stuetzen.as_ref().unwrap()[..2], [1, 0]);
        assert_eq!(p.objekte[1].platte, 1);
        assert!(!p.mehrfarbig);
    }

    #[test]
    fn ohne_projektangaben_kein_projekt() {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            use std::io::Write;
            let mut z = zip::ZipWriter::new(&mut buf);
            z.start_file("3D/3dmodel.model", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"<model/>").unwrap();
            z.finish().unwrap();
        }
        assert!(lies_projekt(&buf.into_inner()).unwrap().is_none());
    }

    #[test]
    fn orca_badge_falls_vorhanden() {
        // Echte Datei aus dem OrcaSlicer-Paket (nur wenn lokal entpackt).
        let pfad = std::path::Path::new("/tmp/orcaapp/squashfs-root/resources/handy_models/OrcaBadge.3mf");
        let Ok(b) = std::fs::read(pfad) else { return };
        let p = lies_projekt(&b).unwrap().unwrap();
        assert_eq!(p.objekte.len(), 3);
        assert!(p.objekte.iter().all(|o| o.teile.len() >= 5 && o.teile.iter().all(|t| !t.mesh.triangles.is_empty())));
        assert!(p.mehrfarbig);
    }
}
