//! Dreiecksnetze: STL und 3MF laden, Platte als 3MF schreiben.
//!
//! Jedes geladene Modell wird normiert: in X/Y um den Ursprung zentriert und
//! mit der Unterseite auf Z = 0. Die Platzierung auf der Platte (Position,
//! Drehung um Z, Skalierung) steckt danach nur noch in [`Placement`].

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read, Write};
use std::path::Path;

use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum MeshError {
    #[error("Datei konnte nicht gelesen werden: {0}")]
    Io(#[from] std::io::Error),
    #[error("Unbekanntes Dateiformat: {0} (erwartet .stl oder .3mf)")]
    Format(String),
    #[error("Ungültige STL-Datei: {0}")]
    Stl(String),
    #[error("Ungültige 3MF-Datei: {0}")]
    ThreeMf(String),
    #[error("Das Modell enthält keine Dreiecke")]
    Empty,
}

/// Indiziertes Dreiecksnetz in Millimetern.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Bounds {
    pub fn size(&self) -> [f32; 3] {
        [self.max[0] - self.min[0], self.max[1] - self.min[1], self.max[2] - self.min[2]]
    }
}

impl Mesh {
    pub fn bounds(&self) -> Option<Bounds> {
        let first = *self.vertices.first()?;
        let mut b = Bounds { min: first, max: first };
        for v in &self.vertices {
            for i in 0..3 {
                b.min[i] = b.min[i].min(v[i]);
                b.max[i] = b.max[i].max(v[i]);
            }
        }
        Some(b)
    }

    /// Zentriert in X/Y und setzt die Unterseite auf Z = 0.
    pub fn normalize(&mut self) {
        let Some(b) = self.bounds() else { return };
        let off = [(b.min[0] + b.max[0]) / 2.0, (b.min[1] + b.max[1]) / 2.0, b.min[2]];
        for v in &mut self.vertices {
            for i in 0..3 {
                v[i] -= off[i];
            }
        }
    }

    /// Ungeindizierte Positionen (9 Floats je Dreieck) für die Darstellung.
    pub fn flat_positions(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.triangles.len() * 9);
        for t in &self.triangles {
            for &i in t {
                out.extend_from_slice(&self.vertices[i as usize]);
            }
        }
        out
    }

    pub fn append(&mut self, other: &Mesh, m: &Matrix) {
        let base = self.vertices.len() as u32;
        self.vertices.extend(other.vertices.iter().map(|v| m.apply(*v)));
        self.triangles.extend(other.triangles.iter().map(|t| [t[0] + base, t[1] + base, t[2] + base]));
    }
}

/// Lädt STL oder 3MF anhand der Dateiendung und normiert das Ergebnis.
pub fn load(path: &Path) -> Result<Mesh, MeshError> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let bytes = fs::read(path)?;
    let mut mesh = match ext.as_str() {
        "stl" => parse_stl(&bytes)?,
        "3mf" => parse_3mf(&bytes)?,
        _ => return Err(MeshError::Format(path.display().to_string())),
    };
    if mesh.triangles.is_empty() {
        return Err(MeshError::Empty);
    }
    mesh.normalize();
    Ok(mesh)
}

// ---------------------------------------------------------------- STL

/// Fügt gleiche Punkte zusammen (auf 1 µm gerundet), damit 3MF-Netze kompakt bleiben.
struct Welder {
    map: HashMap<[i64; 3], u32>,
    mesh: Mesh,
}

impl Welder {
    fn new() -> Self {
        Self { map: HashMap::new(), mesh: Mesh::default() }
    }
    fn vertex(&mut self, p: [f32; 3]) -> u32 {
        let key = [(p[0] as f64 * 1000.0).round() as i64, (p[1] as f64 * 1000.0).round() as i64, (p[2] as f64 * 1000.0).round() as i64];
        if let Some(&i) = self.map.get(&key) {
            return i;
        }
        let i = self.mesh.vertices.len() as u32;
        self.mesh.vertices.push(p);
        self.map.insert(key, i);
        i
    }
    fn triangle(&mut self, a: [f32; 3], b: [f32; 3], c: [f32; 3]) {
        let t = [self.vertex(a), self.vertex(b), self.vertex(c)];
        if t[0] != t[1] && t[1] != t[2] && t[0] != t[2] {
            self.mesh.triangles.push(t);
        }
    }
}

pub fn parse_stl(bytes: &[u8]) -> Result<Mesh, MeshError> {
    let mut w = Welder::new();
    // Binär, wenn die Länge exakt zur Dreieckszahl passt (auch wenn der Kopf mit "solid" beginnt).
    if bytes.len() >= 84 {
        let n = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
        if bytes.len() == 84 + n * 50 {
            let f = |o: usize| f32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
            for i in 0..n {
                let o = 84 + i * 50 + 12;
                let p = |k: usize| [f(o + k * 12), f(o + k * 12 + 4), f(o + k * 12 + 8)];
                w.triangle(p(0), p(1), p(2));
            }
            return Ok(w.mesh);
        }
    }
    let text = std::str::from_utf8(bytes).map_err(|_| MeshError::Stl("weder binär noch Text".into()))?;
    if !text.trim_start().starts_with("solid") {
        return Err(MeshError::Stl("unbekannter Aufbau".into()));
    }
    let mut pts: Vec<[f32; 3]> = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        if it.next() == Some("vertex") {
            let mut p = [0f32; 3];
            for c in &mut p {
                *c = it.next().and_then(|s| s.parse().ok()).ok_or_else(|| MeshError::Stl(format!("Punkt: {line}")))?;
            }
            pts.push(p);
            if pts.len() == 3 {
                w.triangle(pts[0], pts[1], pts[2]);
                pts.clear();
            }
        }
    }
    Ok(w.mesh)
}

// ---------------------------------------------------------------- 3MF

/// Affine 3×4-Matrix im 3MF-Format: Zeilen m00 m01 m02 / m10 … / m20 … / Verschiebung.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matrix(pub [[f32; 3]; 4]);

impl Matrix {
    pub const IDENTITY: Matrix = Matrix([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 0.0]]);

    pub fn parse(s: &str) -> Option<Matrix> {
        let v: Vec<f32> = s.split_whitespace().map(|x| x.parse().ok()).collect::<Option<_>>()?;
        if v.len() != 12 {
            return None;
        }
        Some(Matrix([[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]], [v[9], v[10], v[11]]]))
    }

    /// 3MF nutzt Zeilenvektoren: p' = p · M.
    pub fn apply(&self, p: [f32; 3]) -> [f32; 3] {
        let m = &self.0;
        [
            p[0] * m[0][0] + p[1] * m[1][0] + p[2] * m[2][0] + m[3][0],
            p[0] * m[0][1] + p[1] * m[1][1] + p[2] * m[2][1] + m[3][1],
            p[0] * m[0][2] + p[1] * m[1][2] + p[2] * m[2][2] + m[3][2],
        ]
    }

    /// Erst `self`, dann `next`.
    pub fn then(&self, next: &Matrix) -> Matrix {
        let a = &self.0;
        let b = &next.0;
        let mut r = [[0f32; 3]; 4];
        for i in 0..3 {
            for j in 0..3 {
                r[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
            }
        }
        for j in 0..3 {
            r[3][j] = a[3][0] * b[0][j] + a[3][1] * b[1][j] + a[3][2] * b[2][j] + b[3][j];
        }
        Matrix(r)
    }

    pub fn to_3mf(&self) -> String {
        self.0.iter().flatten().map(|v| format!("{}", round6(*v))).collect::<Vec<_>>().join(" ")
    }
}

fn round6(v: f32) -> f64 {
    let r = (v as f64 * 1e6).round() / 1e6;
    if r == 0.0 { 0.0 } else { r }
}

struct Object3mf {
    mesh: Mesh,
    components: Vec<(String, Matrix)>,
}

fn attr(e: &quick_xml::events::BytesStart, name: &[u8]) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.local_name().as_ref() == name).and_then(|a| a.unescape_value().ok()).map(|v| v.into_owned())
}

fn parse_model_xml(xml: &str, objects: &mut HashMap<String, Object3mf>, build: &mut Vec<(String, Matrix)>, unit_scale: &mut f32) -> Result<(), MeshError> {
    let mut reader = Reader::from_str(xml);
    let mut current: Option<String> = None;
    let mut in_build = false;
    loop {
        let ev = reader.read_event().map_err(|e| MeshError::ThreeMf(e.to_string()))?;
        match ev {
            Event::Eof => break,
            Event::Start(ref e) | Event::Empty(ref e) => {
                let empty = matches!(ev, Event::Empty(_));
                match e.local_name().as_ref() {
                    b"model" => {
                        *unit_scale = match attr(e, b"unit").as_deref() {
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
                        objects.insert(id.clone(), Object3mf { mesh: Mesh::default(), components: vec![] });
                        if !empty {
                            current = Some(id);
                        }
                    }
                    b"vertex" => {
                        if let Some(o) = current.as_ref().and_then(|id| objects.get_mut(id)) {
                            let c = |n: &[u8]| attr(e, n).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
                            o.mesh.vertices.push([c(b"x"), c(b"y"), c(b"z")]);
                        }
                    }
                    b"triangle" => {
                        if let Some(o) = current.as_ref().and_then(|id| objects.get_mut(id)) {
                            let c = |n: &[u8]| attr(e, n).and_then(|v| v.parse::<u32>().ok());
                            if let (Some(a), Some(b), Some(cc)) = (c(b"v1"), c(b"v2"), c(b"v3")) {
                                o.mesh.triangles.push([a, b, cc]);
                            }
                        }
                    }
                    b"component" => {
                        if let Some(o) = current.as_ref().and_then(|id| objects.get_mut(id)) {
                            if let Some(oid) = attr(e, b"objectid") {
                                let m = attr(e, b"transform").and_then(|t| Matrix::parse(&t)).unwrap_or(Matrix::IDENTITY);
                                o.components.push((oid, m));
                            }
                        }
                    }
                    b"build" => in_build = !empty,
                    b"item" if in_build => {
                        if let Some(oid) = attr(e, b"objectid") {
                            let m = attr(e, b"transform").and_then(|t| Matrix::parse(&t)).unwrap_or(Matrix::IDENTITY);
                            build.push((oid, m));
                        }
                    }
                    _ => {}
                }
            }
            Event::End(ref e) => match e.local_name().as_ref() {
                b"object" => current = None,
                b"build" => in_build = false,
                _ => {}
            },
            _ => {}
        }
    }
    Ok(())
}

fn flatten_object(id: &str, m: &Matrix, objects: &HashMap<String, Object3mf>, out: &mut Mesh, depth: usize) -> Result<(), MeshError> {
    if depth > 16 {
        return Err(MeshError::ThreeMf("Komponenten zu tief verschachtelt".into()));
    }
    let o = objects.get(id).ok_or_else(|| MeshError::ThreeMf(format!("Objekt {id} fehlt")))?;
    if let Some(bad) = o.mesh.triangles.iter().flatten().find(|&&i| i as usize >= o.mesh.vertices.len()) {
        return Err(MeshError::ThreeMf(format!("Dreieck verweist auf fehlenden Punkt {bad}")));
    }
    out.append(&o.mesh, m);
    for (cid, cm) in &o.components {
        flatten_object(cid, &cm.then(m), objects, out, depth + 1)?;
    }
    Ok(())
}

/// Liest alle Modelle der 3MF-Datei und fasst den Bauauftrag zu einem Netz zusammen.
/// Bambu-/Orca-Projekte verteilen Geometrie auf mehrere `.model`-Dateien; alle werden gelesen.
pub fn parse_3mf(bytes: &[u8]) -> Result<Mesh, MeshError> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| MeshError::ThreeMf(e.to_string()))?;
    let mut names: Vec<String> = zip.file_names().filter(|n| n.to_ascii_lowercase().ends_with(".model")).map(str::to_owned).collect();
    if names.is_empty() {
        return Err(MeshError::ThreeMf("keine .model-Datei gefunden".into()));
    }
    // Hauptmodell zuletzt, damit sein Bauauftrag maßgeblich ist.
    names.sort_by_key(|n| n.eq_ignore_ascii_case("3D/3dmodel.model"));
    let mut objects = HashMap::new();
    let mut build = Vec::new();
    let mut scale = 1.0;
    for name in &names {
        let mut xml = String::new();
        zip.by_name(name).map_err(|e| MeshError::ThreeMf(e.to_string()))?.read_to_string(&mut xml)?;
        let mut b = Vec::new();
        let mut s = 1.0;
        parse_model_xml(&xml, &mut objects, &mut b, &mut s)?;
        if name.eq_ignore_ascii_case("3D/3dmodel.model") || build.is_empty() {
            if !b.is_empty() {
                build = b;
            }
            scale = s;
        }
    }
    let mut mesh = Mesh::default();
    let unit = Matrix([[scale, 0.0, 0.0], [0.0, scale, 0.0], [0.0, 0.0, scale], [0.0, 0.0, 0.0]]);
    if build.is_empty() {
        // Kein Bauauftrag: alle Objekte ohne Verschiebung übernehmen.
        let mut ids: Vec<&String> = objects.keys().collect();
        ids.sort();
        for id in ids {
            flatten_object(id, &unit, &objects, &mut mesh, 0)?;
        }
    } else {
        for (id, m) in &build {
            flatten_object(id, &m.then(&unit), &objects, &mut mesh, 0)?;
        }
    }
    Ok(mesh)
}

/// Liest ein Nexus-Projekt: den gespeicherten Zustand (JSON) und die Netze aller Objekte nach 3MF-Objektnummer
/// (ohne Lage, in Millimetern). `None`, wenn die Datei kein Nexus-Projekt ist.
pub fn read_project(bytes: &[u8]) -> Result<Option<(String, HashMap<String, Mesh>)>, MeshError> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| MeshError::ThreeMf(e.to_string()))?;
    let mut json = String::new();
    match zip.by_name(NEXUS_PROJEKT) {
        Ok(mut f) => f.read_to_string(&mut json)?,
        Err(_) => return Ok(None),
    };
    let mut xml = String::new();
    zip.by_name("3D/3dmodel.model").map_err(|e| MeshError::ThreeMf(e.to_string()))?.read_to_string(&mut xml)?;
    let mut objects = HashMap::new();
    let (mut build, mut scale) = (Vec::new(), 1.0);
    parse_model_xml(&xml, &mut objects, &mut build, &mut scale)?;
    let unit = Matrix([[scale, 0.0, 0.0], [0.0, scale, 0.0], [0.0, 0.0, scale], [0.0, 0.0, 0.0]]);
    let mut netze = HashMap::new();
    for (id, o) in objects {
        if o.mesh.triangles.is_empty() {
            continue;
        }
        let mut m = Mesh::default();
        m.append(&o.mesh, &unit);
        netze.insert(id, m);
    }
    Ok(Some((json, netze)))
}

// ---------------------------------------------------------------- Unterteilen

/// Teilt Kanten länger als `max_kante` (mm), bis keine mehr übrig ist oder `max_dreiecke` erreicht wäre.
/// Kanten werden für beide angrenzenden Dreiecke an derselben Stelle geteilt: Das Netz bleibt rissfrei.
/// Gibt das neue Netz und für jedes neue Dreieck die Nummer des ursprünglichen zurück.
pub fn unterteile(mesh: &Mesh, max_kante: f32, max_dreiecke: usize) -> (Mesh, Vec<u32>) {
    let mut m = mesh.clone();
    let mut herkunft: Vec<u32> = (0..m.triangles.len() as u32).collect();
    let max2 = max_kante * max_kante;
    let laenge2 = |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>();
    for _ in 0..16 {
        let mut mitte: HashMap<(u32, u32), u32> = HashMap::new();
        let lang = |m: &Mesh, a: u32, b: u32| laenge2(m.vertices[a as usize], m.vertices[b as usize]) > max2;
        // Zu teilende Kanten sammeln.
        let mut kanten: Vec<(u32, u32)> = Vec::new();
        for t in &m.triangles {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if lang(&m, a, b) {
                    kanten.push((a.min(b), a.max(b)));
                }
            }
        }
        if kanten.is_empty() {
            break;
        }
        kanten.sort_unstable();
        kanten.dedup();
        // Grobe Schätzung: jede geteilte Kante erzeugt etwa zwei Dreiecke mehr.
        if m.triangles.len() + 2 * kanten.len() > max_dreiecke {
            break;
        }
        for (a, b) in kanten {
            let (p, q) = (m.vertices[a as usize], m.vertices[b as usize]);
            m.vertices.push([(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0, (p[2] + q[2]) / 2.0]);
            mitte.insert((a, b), m.vertices.len() as u32 - 1);
        }
        let mp = |a: u32, b: u32| mitte.get(&(a.min(b), a.max(b))).copied();
        let mut neu = Vec::with_capacity(m.triangles.len() * 2);
        let mut neu_her = Vec::with_capacity(m.triangles.len() * 2);
        for (t, &h) in m.triangles.iter().zip(&herkunft) {
            let [a, b, c] = *t;
            let (ab, bc, ca) = (mp(a, b), mp(b, c), mp(c, a));
            let teile: Vec<[u32; 3]> = match (ab, bc, ca) {
                (None, None, None) => vec![*t],
                (Some(x), None, None) => vec![[a, x, c], [x, b, c]],
                (None, Some(x), None) => vec![[a, b, x], [a, x, c]],
                (None, None, Some(x)) => vec![[a, b, x], [x, b, c]],
                (Some(x), Some(y), None) => vec![[a, x, c], [x, b, y], [x, y, c]],
                (None, Some(y), Some(z)) => vec![[a, b, z], [b, y, z], [z, y, c]],
                (Some(x), None, Some(z)) => vec![[a, x, z], [x, b, c], [x, c, z]],
                (Some(x), Some(y), Some(z)) => vec![[a, x, z], [x, b, y], [z, y, c], [x, y, z]],
            };
            for nt in teile {
                neu.push(nt);
                neu_her.push(h);
            }
        }
        m.triangles = neu;
        herkunft = neu_her;
    }
    (m, herkunft)
}

// ---------------------------------------------------------------- Grundkörper

/// Einfache Körper für Modifier, negative Körper und Stützen-Blocker (wie Orcas „Form hinzufügen“).
/// Alle sind wie geladene Modelle normiert: Mitte in X/Y, Boden bei Z = 0, Dreiecke außen gegen den Uhrzeigersinn.
pub fn grundkoerper(art: &str, groesse: f32) -> Option<Mesh> {
    let g = groesse.max(0.1);
    let mut m = match art {
        "wuerfel" => {
            let h = g / 2.0;
            let vertices = (0..8)
                .map(|i| [if i & 1 == 0 { -h } else { h }, if i & 2 == 0 { -h } else { h }, if i & 4 == 0 { -h } else { h }])
                .collect();
            let triangles = vec![
                [0, 2, 3], [0, 3, 1], [4, 5, 7], [4, 7, 6], [0, 1, 5], [0, 5, 4],
                [2, 6, 7], [2, 7, 3], [0, 4, 6], [0, 6, 2], [1, 3, 7], [1, 7, 5],
            ];
            Mesh { vertices, triangles }
        }
        "zylinder" => {
            let n = 64u32;
            let r = g / 2.0;
            let mut vertices = vec![[0.0, 0.0, 0.0], [0.0, 0.0, g]];
            for i in 0..n {
                let w = i as f32 / n as f32 * std::f32::consts::TAU;
                vertices.push([r * w.cos(), r * w.sin(), 0.0]);
                vertices.push([r * w.cos(), r * w.sin(), g]);
            }
            let mut triangles = Vec::new();
            for i in 0..n {
                let (a0, a1) = (2 + 2 * i, 3 + 2 * i);
                let (b0, b1) = (2 + 2 * ((i + 1) % n), 3 + 2 * ((i + 1) % n));
                triangles.extend([[0, b0, a0], [1, a1, b1], [a0, b0, b1], [a0, b1, a1]]);
            }
            Mesh { vertices, triangles }
        }
        "kugel" => {
            let (ns, nr) = (48u32, 24u32);
            let r = g / 2.0;
            let mut vertices = vec![[0.0, 0.0, -r]];
            for j in 1..nr {
                let t = std::f32::consts::PI * j as f32 / nr as f32;
                for i in 0..ns {
                    let w = i as f32 / ns as f32 * std::f32::consts::TAU;
                    vertices.push([r * t.sin() * w.cos(), r * t.sin() * w.sin(), -r * t.cos()]);
                }
            }
            vertices.push([0.0, 0.0, r]);
            let top = vertices.len() as u32 - 1;
            let idx = |j: u32, i: u32| 1 + (j - 1) * ns + (i % ns);
            let mut triangles = Vec::new();
            for i in 0..ns {
                triangles.push([0, idx(1, i + 1), idx(1, i)]);
                triangles.push([top, idx(nr - 1, i), idx(nr - 1, i + 1)]);
            }
            for j in 1..nr - 1 {
                for i in 0..ns {
                    let (a, b, c, d) = (idx(j, i), idx(j, i + 1), idx(j + 1, i), idx(j + 1, i + 1));
                    triangles.extend([[a, b, d], [a, d, c]]);
                }
            }
            Mesh { vertices, triangles }
        }
        _ => return None,
    };
    m.normalize();
    Some(m)
}

// ---------------------------------------------------------------- Platte

/// Lage eines Modells auf der Platte. Position = Mitte des Modells in Plattenkoordinaten.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    /// Drehung um Z in Grad.
    #[serde(default)]
    pub drehung: f32,
    /// Gleichmäßige Skalierung (1 = Originalgröße).
    #[serde(default = "one")]
    pub skalierung: f32,
    /// Vollständige Lage als 3MF-Matrix (12 Werte, Zeilenvektoren, Verschiebung zuletzt).
    /// Ist sie gesetzt, gilt nur sie (Drehung um alle Achsen, ungleiche Skalierung, Spiegeln).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matrix: Option<[f32; 12]>,
}

fn one() -> f32 {
    1.0
}

impl Placement {
    pub fn new(x: f32, y: f32, drehung: f32, skalierung: f32) -> Placement {
        Placement { x, y, drehung, skalierung, matrix: None }
    }

    pub fn matrix(&self) -> Matrix {
        if let Some(v) = self.matrix {
            return Matrix([[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]], [v[9], v[10], v[11]]]);
        }
        let (s, c) = self.drehung.to_radians().sin_cos();
        let k = self.skalierung;
        // Zeilenvektoren: x' = x·c − y·s, y' = x·s + y·c
        Matrix([[c * k, s * k, 0.0], [-s * k, c * k, 0.0], [0.0, 0.0, k], [self.x, self.y, 0.0]])
    }
}

/// Ein Objekt auf der Platte: Name, Netz, Lage und eigene Orca-Einstellungen (Schlüssel → Wert wie in Orca).
pub struct PlateItem<'a> {
    pub name: &'a str,
    pub mesh: &'a Mesh,
    pub placement: Placement,
    pub settings: &'a BTreeMap<String, String>,
    /// Weitere Teile des Objekts (Modifier, negative Körper, Stützen-Blocker …).
    pub parts: Vec<PlatePart<'a>>,
    /// Höhenbereiche (von, bis in mm über dem Objektboden) mit eigenen Einstellungen.
    pub ranges: Vec<(f64, f64, &'a BTreeMap<String, String>)>,
    /// Variable Schichthöhe: Paare (z, Schichthöhe) wie in Orca.
    pub layer_profile: Option<&'a [f64]>,
    /// Bemalung je Dreieck des Hauptnetzes: 0 = nichts, 1 = erzwingen, 2 = blockieren.
    pub paint_supports: Option<&'a [u8]>,
    pub paint_seam: Option<&'a [u8]>,
}

/// Teil eines Objekts. `matrix` ist die Lage relativ zum Hauptnetz des Objekts (3MF-Komponente).
pub struct PlatePart<'a> {
    pub name: &'a str,
    pub mesh: &'a Mesh,
    /// Orca-Teiltyp: normal_part, modifier_part, negative_part, support_blocker, support_enforcer.
    pub subtype: &'a str,
    pub matrix: Matrix,
    pub settings: &'a BTreeMap<String, String>,
}

pub const PART_TYPES: [&str; 5] = ["normal_part", "modifier_part", "negative_part", "support_blocker", "support_enforcer"];

/// Schreibt die Platte als 3MF. Jedes Modell wird ein eigenes Objekt mit seiner Lage.
/// Eigene Einstellungen je Objekt landen wie bei Orca in `Metadata/model_settings.config`;
/// Orca liest sie auch aus 3MF-Dateien anderer Programme.
pub fn write_plate_3mf(path: &Path, items: &[PlateItem]) -> Result<(), MeshError> {
    write_plate_3mf_mit(path, items, &|_| Vec::new())
}

/// 3MF-Objektnummern eines Plattenobjekts: Hauptnetz und Teile (in Reihenfolge).
#[derive(Debug, Clone, PartialEq)]
pub struct PlateIds {
    pub main: usize,
    pub parts: Vec<usize>,
}

/// Datei im 3MF, in der Nexus seinen vollständigen Zustand ablegt (Orca ignoriert sie).
pub const NEXUS_PROJEKT: &str = "Metadata/nexus_projekt.json";

/// Wie [`write_plate_3mf`]; `extra` bekommt die vergebenen Objektnummern und liefert zusätzliche Dateien.
pub fn write_plate_3mf_mit(path: &Path, items: &[PlateItem], extra: &dyn Fn(&[PlateIds]) -> Vec<(String, Vec<u8>)>) -> Result<(), MeshError> {
    let mut model = String::with_capacity(1 << 16);
    model.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    model.push_str("<model unit=\"millimeter\" xml:lang=\"de-DE\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\n");
    model.push_str(" <metadata name=\"Application\">Nexus Slicer</metadata>\n <resources>\n");
    let attr = |v: &str| quick_xml::escape::escape(v).replace('"', "&quot;");
    let mesh_object = |model: &mut String, id: usize, name: &str, mesh: &Mesh, stuetzen: Option<&[u8]>, naht: Option<&[u8]>| {
        model.push_str(&format!("  <object id=\"{id}\" name=\"{}\" type=\"model\">\n   <mesh>\n    <vertices>\n", attr(name)));
        for v in &mesh.vertices {
            model.push_str(&format!("     <vertex x=\"{}\" y=\"{}\" z=\"{}\"/>\n", v[0], v[1], v[2]));
        }
        model.push_str("    </vertices>\n    <triangles>\n");
        // Orca-Kodierung eines ungeteilten Dreiecks: Zustand · 4 als Hexziffer (4 = erzwingen, 8 = blockieren).
        let farbe = |p: Option<&[u8]>, i: usize, name: &str| match p.and_then(|p| p.get(i)).copied().unwrap_or(0) {
            1 => format!(" {name}=\"4\""),
            2 => format!(" {name}=\"8\""),
            _ => String::new(),
        };
        for (i, t) in mesh.triangles.iter().enumerate() {
            model.push_str(&format!(
                "     <triangle v1=\"{}\" v2=\"{}\" v3=\"{}\"{}{}/>\n",
                t[0],
                t[1],
                t[2],
                farbe(stuetzen, i, "paint_supports"),
                farbe(naht, i, "paint_seam")
            ));
        }
        model.push_str("    </triangles>\n   </mesh>\n  </object>\n");
    };
    let metadata = |config: &mut String, einr: &str, settings: &BTreeMap<String, String>| {
        for (k, v) in settings {
            config.push_str(&format!("{einr}<metadata key=\"{}\" value=\"{}\"/>\n", attr(k), attr(v)));
        }
    };
    let mut config = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<config>\n");
    let mut build = String::new();
    let mut next = 1usize;
    let mut alle_ids = Vec::new();
    for it in items {
        let main = next;
        next += 1;
        mesh_object(&mut model, main, it.name, it.mesh, it.paint_supports, it.paint_seam);
        let mut part_ids = Vec::new();
        for p in &it.parts {
            mesh_object(&mut model, next, p.name, p.mesh, None, None);
            part_ids.push(next);
            next += 1;
        }
        alle_ids.push(PlateIds { main, parts: part_ids.clone() });
        // Mit Teilen: Behälterobjekt aus Komponenten (Hauptnetz unverändert, Teile mit ihrer Lage).
        let top = if it.parts.is_empty() {
            main
        } else {
            let c = next;
            next += 1;
            model.push_str(&format!("  <object id=\"{c}\" name=\"{}\" type=\"model\">\n   <components>\n", attr(it.name)));
            model.push_str(&format!("    <component objectid=\"{main}\"/>\n"));
            for (p, id) in it.parts.iter().zip(&part_ids) {
                model.push_str(&format!("    <component objectid=\"{id}\" transform=\"{}\"/>\n", p.matrix.to_3mf()));
            }
            model.push_str("   </components>\n  </object>\n");
            c
        };
        build.push_str(&format!("  <item objectid=\"{top}\" transform=\"{}\"/>\n", it.placement.matrix().to_3mf()));
        config.push_str(&format!("  <object id=\"{top}\">\n    <metadata key=\"name\" value=\"{}\"/>\n", attr(it.name)));
        metadata(&mut config, "    ", it.settings);
        config.push_str(&format!("    <part id=\"{main}\" subtype=\"normal_part\">\n      <metadata key=\"name\" value=\"{}\"/>\n    </part>\n", attr(it.name)));
        for (p, id) in it.parts.iter().zip(&part_ids) {
            let sub = if PART_TYPES.contains(&p.subtype) { p.subtype } else { "modifier_part" };
            config.push_str(&format!("    <part id=\"{id}\" subtype=\"{sub}\">\n      <metadata key=\"name\" value=\"{}\"/>\n", attr(p.name)));
            metadata(&mut config, "      ", p.settings);
            config.push_str("    </part>\n");
        }
        config.push_str("  </object>\n");
    }
    model.push_str(" </resources>\n <build>\n");
    model.push_str(&build);
    model.push_str(" </build>\n</model>\n");
    config.push_str("</config>\n");

    let file = fs::File::create(path)?;
    let mut zip = zip::ZipWriter::new(file);
    let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let io = |e: zip::result::ZipError| MeshError::Io(std::io::Error::other(e));
    zip.start_file("[Content_Types].xml", opt).map_err(io)?;
    zip.write_all(br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
 <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
 <Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>
</Types>
"#)?;
    zip.start_file("_rels/.rels", opt).map_err(io)?;
    zip.write_all(br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
 <Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>
"#)?;
    zip.start_file("3D/3dmodel.model", opt).map_err(io)?;
    zip.write_all(model.as_bytes())?;
    zip.start_file("Metadata/model_settings.config", opt).map_err(io)?;
    zip.write_all(config.as_bytes())?;
    // Höhenbereiche und Schichthöhenprofile: Orca zählt die Objekte ab 1 in der Reihenfolge des Bauauftrags.
    let mut ranges = String::new();
    let mut profile = String::new();
    for (i, it) in items.iter().enumerate() {
        if !it.ranges.is_empty() {
            ranges.push_str(&format!(" <object id=\"{}\">\n", i + 1));
            for (von, bis, settings) in &it.ranges {
                ranges.push_str(&format!("  <range min_z=\"{von}\" max_z=\"{bis}\">\n"));
                for (k, v) in settings.iter() {
                    ranges.push_str(&format!("   <option opt_key=\"{}\">{}</option>\n", attr(k), quick_xml::escape::escape(v.as_str())));
                }
                ranges.push_str("  </range>\n");
            }
            ranges.push_str(" </object>\n");
        }
        if let Some(p) = it.layer_profile.filter(|p| p.len() >= 4 && p.len() % 2 == 0) {
            let werte: Vec<String> = p.iter().map(|v| format!("{v:.6}")).collect();
            profile.push_str(&format!("object_id={}|{}\n", i + 1, werte.join(";")));
        }
    }
    if !ranges.is_empty() {
        zip.start_file("Metadata/layer_config_ranges.xml", opt).map_err(io)?;
        zip.write_all(format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<objects>\n{ranges}</objects>\n").as_bytes())?;
    }
    if !profile.is_empty() {
        zip.start_file("Metadata/layer_heights_profile.txt", opt).map_err(io)?;
        zip.write_all(profile.as_bytes())?;
    }
    for (name, daten) in extra(&alle_ids) {
        zip.start_file(name, opt).map_err(io)?;
        zip.write_all(&daten)?;
    }
    zip.finish().map_err(io)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube_ascii() -> String {
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/wuerfel_20mm.stl")).unwrap()
    }

    fn approx(a: [f32; 3], b: [f32; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-4)
    }

    #[test]
    fn ascii_stl_wird_verschweisst() {
        let m = parse_stl(cube_ascii().as_bytes()).unwrap();
        assert_eq!(m.vertices.len(), 8);
        assert_eq!(m.triangles.len(), 12);
    }

    #[test]
    fn binaer_stl() {
        let ascii = parse_stl(cube_ascii().as_bytes()).unwrap();
        let mut b = vec![0u8; 80];
        b.extend_from_slice(&(ascii.triangles.len() as u32).to_le_bytes());
        for t in &ascii.triangles {
            b.extend_from_slice(&[0u8; 12]);
            for &i in t {
                for c in ascii.vertices[i as usize] {
                    b.extend_from_slice(&c.to_le_bytes());
                }
            }
            b.extend_from_slice(&[0u8; 2]);
        }
        let m = parse_stl(&b).unwrap();
        assert_eq!(m.triangles.len(), 12);
        assert_eq!(m.vertices.len(), 8);
    }

    #[test]
    fn normieren() {
        let mut m = parse_stl(cube_ascii().as_bytes()).unwrap();
        m.normalize();
        let b = m.bounds().unwrap();
        assert!(approx(b.min, [-10.0, -10.0, 0.0]));
        assert!(approx(b.max, [10.0, 10.0, 20.0]));
    }

    #[test]
    fn platzierung_mit_drehung() {
        let p = Placement::new(100.0, 50.0, 90.0, 2.0);
        let r = p.matrix().apply([1.0, 0.0, 3.0]);
        assert!(approx(r, [100.0, 52.0, 6.0]), "{r:?}");
    }

    #[test]
    fn matrix_verkettung() {
        let a = Placement::new(1.0, 0.0, 0.0, 2.0).matrix();
        let b = Placement::new(0.0, 5.0, 90.0, 1.0).matrix();
        let p = [1.0, 0.0, 0.0];
        assert!(approx(a.then(&b).apply(p), b.apply(a.apply(p))));
    }

    #[test]
    fn platte_3mf_hin_und_zurueck() {
        let mut cube = parse_stl(cube_ascii().as_bytes()).unwrap();
        cube.normalize();
        let path = std::env::temp_dir().join(format!("nexus-platte-{}.3mf", std::process::id()));
        let leer = BTreeMap::new();
        let eigene = BTreeMap::from([("wall_loops".to_string(), "5".to_string()), ("sparse_infill_pattern".to_string(), "gyroid".to_string())]);
        let items = [
            PlateItem { name: "Würfel <1>", mesh: &cube, placement: Placement::new(50.0, 60.0, 0.0, 1.0), settings: &leer, parts: vec![], ranges: vec![], layer_profile: None, paint_supports: None, paint_seam: None },
            PlateItem { name: "Würfel 2", mesh: &cube, placement: Placement::new(150.0, 150.0, 45.0, 0.5), settings: &eigene, parts: vec![], ranges: vec![], layer_profile: None, paint_supports: None, paint_seam: None },
        ];
        write_plate_3mf(&path, &items).unwrap();
        let back = parse_3mf(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(back.triangles.len(), 24);
        let b = back.bounds().unwrap();
        assert!(approx(b.min, [40.0, 50.0, 0.0]), "{b:?}");
        assert!((b.max[0] - (150.0 + 10.0 * std::f32::consts::SQRT_2 * 0.5)).abs() < 1e-3, "{b:?}");
        assert!((b.max[2] - 20.0).abs() < 1e-4);
        let mut zip = zip::ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
        let mut cfg = String::new();
        zip.by_name("Metadata/model_settings.config").unwrap().read_to_string(&mut cfg).unwrap();
        assert!(cfg.contains(r#"<object id="2">"#) && cfg.contains(r#"<metadata key="wall_loops" value="5"/>"#), "{cfg}");
        assert!(cfg.contains(r#"value="Würfel &lt;1&gt;""#), "{cfg}");
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn grundkoerper_sind_geschlossen() {
        for art in ["wuerfel", "zylinder", "kugel"] {
            let m = grundkoerper(art, 20.0).unwrap();
            let b = m.bounds().unwrap();
            assert!(approx(b.min, [-10.0, -10.0, 0.0]) || art == "kugel" && (b.min[2]).abs() < 1e-4, "{art} {b:?}");
            assert!((b.max[2] - 20.0).abs() < 1e-3, "{art} {b:?}");
            // Geschlossen: jede Kante genau zweimal, gegenläufig.
            let mut kanten = std::collections::HashMap::new();
            for t in &m.triangles {
                for k in 0..3 {
                    *kanten.entry((t[k], t[(k + 1) % 3])).or_insert(0) += 1;
                }
            }
            assert!(kanten.iter().all(|(&(a, b), &n)| n == 1 && kanten.get(&(b, a)) == Some(&1)), "{art} nicht geschlossen");
            // Außen orientiert: Volumen positiv.
            let vol: f32 = m.triangles.iter().map(|t| {
                let (a, b, c) = (m.vertices[t[0] as usize], m.vertices[t[1] as usize], m.vertices[t[2] as usize]);
                (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0
            }).sum();
            assert!(vol > 0.0, "{art} Volumen {vol}");
        }
        assert!(grundkoerper("pyramide", 1.0).is_none());
    }

    #[test]
    fn teile_als_komponenten() {
        let mut cube = parse_stl(cube_ascii().as_bytes()).unwrap();
        cube.normalize();
        let klotz = grundkoerper("wuerfel", 10.0).unwrap();
        let leer = BTreeMap::new();
        let dicht = BTreeMap::from([("sparse_infill_density".to_string(), "100%".to_string())]);
        let mut verschoben = Matrix::IDENTITY;
        verschoben.0[3] = [0.0, 0.0, 15.0];
        let path = std::env::temp_dir().join(format!("nexus-teile-{}.3mf", std::process::id()));
        let items = [PlateItem {
            name: "Würfel",
            mesh: &cube,
            placement: Placement::new(50.0, 50.0, 0.0, 1.0),
            settings: &leer,
            parts: vec![PlatePart { name: "Modifier", mesh: &klotz, subtype: "modifier_part", matrix: verschoben, settings: &dicht }],
            ranges: vec![(5.0, 10.0, &dicht)],
            layer_profile: Some(&[0.0, 0.2, 0.2, 0.2, 10.0, 0.1, 20.0, 0.1]),
            paint_supports: Some(&[1, 2]),
            paint_seam: Some(&[0, 0, 1]),
        }];
        write_plate_3mf(&path, &items).unwrap();
        let back = parse_3mf(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(back.triangles.len(), 24);
        assert!((back.bounds().unwrap().max[2] - 25.0).abs() < 1e-4, "Modifier (10 mm, um 15 mm angehoben) ragt bis 25 mm");
        let mut zip = zip::ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
        let mut cfg = String::new();
        zip.by_name("Metadata/model_settings.config").unwrap().read_to_string(&mut cfg).unwrap();
        assert!(cfg.contains(r#"<object id="3">"#), "{cfg}");
        assert!(cfg.contains(r#"<part id="2" subtype="modifier_part">"#) && cfg.contains(r#"key="sparse_infill_density" value="100%""#), "{cfg}");
        let mut r = String::new();
        zip.by_name("Metadata/layer_config_ranges.xml").unwrap().read_to_string(&mut r).unwrap();
        assert!(r.contains(r#"<object id="1">"#) && r.contains(r#"<range min_z="5" max_z="10">"#) && r.contains(r#"<option opt_key="sparse_infill_density">100%</option>"#), "{r}");
        let mut l = String::new();
        zip.by_name("Metadata/layer_heights_profile.txt").unwrap().read_to_string(&mut l).unwrap();
        assert!(l.starts_with("object_id=1|0.000000;0.200000;"), "{l}");
        let mut m = String::new();
        zip.by_name("3D/3dmodel.model").unwrap().read_to_string(&mut m).unwrap();
        assert!(m.contains(r#"paint_supports="4"/>"#) && m.contains(r#"paint_supports="8"/>"#) && m.contains(r#"paint_seam="4"/>"#), "Bemalung fehlt");
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn projekt_hin_und_zurueck() {
        let mut cube = parse_stl(cube_ascii().as_bytes()).unwrap();
        cube.normalize();
        let kugel = grundkoerper("kugel", 8.0).unwrap();
        let leer = BTreeMap::new();
        let path = std::env::temp_dir().join(format!("nexus-projekt-{}.3mf", std::process::id()));
        let items = [
            PlateItem { name: "A", mesh: &cube, placement: Placement::new(50.0, 50.0, 0.0, 1.0), settings: &leer, parts: vec![], ranges: vec![], layer_profile: None, paint_supports: None, paint_seam: None },
            PlateItem {
                name: "B",
                mesh: &cube,
                placement: Placement::new(100.0, 50.0, 0.0, 1.0),
                settings: &leer,
                parts: vec![PlatePart { name: "K", mesh: &kugel, subtype: "negative_part", matrix: Matrix::IDENTITY, settings: &leer }],
                ranges: vec![],
                layer_profile: None,
                paint_supports: None,
                paint_seam: None,
            },
        ];
        write_plate_3mf_mit(&path, &items, &|ids| {
            assert_eq!(ids, &[PlateIds { main: 1, parts: vec![] }, PlateIds { main: 2, parts: vec![3] }]);
            vec![(NEXUS_PROJEKT.to_string(), br#"{"version":1}"#.to_vec())]
        })
        .unwrap();
        let (json, netze) = read_project(&fs::read(&path).unwrap()).unwrap().unwrap();
        assert_eq!(json, r#"{"version":1}"#);
        assert_eq!(netze["1"].triangles.len(), 12);
        assert_eq!(netze["3"].triangles.len(), kugel.triangles.len());
        assert!(!netze.contains_key("4"), "Behälterobjekt hat kein eigenes Netz");
        // Ohne Projektdaten: kein Nexus-Projekt, aber normal ladbar.
        write_plate_3mf(&path, &items[..1]).unwrap();
        assert!(read_project(&fs::read(&path).unwrap()).unwrap().is_none());
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn unterteilen_bleibt_dicht() {
        let w = grundkoerper("wuerfel", 20.0).unwrap();
        let (u, her) = unterteile(&w, 3.0, 1_000_000);
        assert!(u.triangles.len() > 12 * 30, "{}", u.triangles.len());
        assert_eq!(her.len(), u.triangles.len());
        assert!(her.iter().all(|&h| h < 12));
        let mut k = HashMap::new();
        for t in &u.triangles {
            for i in 0..3 {
                *k.entry((t[i], t[(i + 1) % 3])).or_insert(0) += 1;
            }
        }
        assert!(k.iter().all(|(&(a, b), &n)| n == 1 && k.get(&(b, a)) == Some(&1)), "Risse");
        let l = |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt();
        assert!(u.triangles.iter().all(|t| (0..3).all(|i| l(u.vertices[t[i] as usize], u.vertices[t[(i + 1) % 3] as usize]) <= 3.0 + 1e-4)));
        // Grenze wird eingehalten.
        let (b, _) = unterteile(&w, 0.1, 500);
        assert!(b.triangles.len() <= 500);
    }

    #[test]
    fn volle_matrix_hat_vorrang() {
        let mut p = Placement::new(1.0, 2.0, 90.0, 3.0);
        p.matrix = Some([-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 10.0, 20.0, 5.0]);
        assert!(approx(p.matrix().apply([1.0, 1.0, 1.0]), [9.0, 21.0, 6.0]));
    }

    #[test]
    fn komponenten_und_einheiten() {
        let xml = r#"<?xml version="1.0"?>
<model unit="centimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
 <resources>
  <object id="1" type="model"><mesh><vertices>
   <vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/>
  </vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object>
  <object id="2" type="model"><components>
   <component objectid="1" transform="1 0 0 0 1 0 0 0 1 2 0 0"/>
   <component objectid="1"/>
  </components></object>
 </resources>
 <build><item objectid="2" transform="1 0 0 0 1 0 0 0 1 0 0 1"/></build>
</model>"#;
        let path = std::env::temp_dir().join(format!("nexus-komp-{}.3mf", std::process::id()));
        {
            let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
            zip.start_file("3D/3dmodel.model", zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(xml.as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        let m = parse_3mf(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(m.triangles.len(), 2);
        let b = m.bounds().unwrap();
        // Zentimeter → Millimeter, Komponente um 2 cm verschoben, Bauauftrag 1 cm hoch.
        assert!(approx(b.min, [0.0, 0.0, 10.0]), "{b:?}");
        assert!(approx(b.max, [30.0, 10.0, 10.0]), "{b:?}");
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn falsches_format() {
        assert!(matches!(load(Path::new("/x/modell.obj")), Err(MeshError::Io(_)) | Err(MeshError::Format(_))));
        assert!(parse_stl(b"kein stl").is_err());
    }
}
