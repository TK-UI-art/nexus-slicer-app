//! G-Code für die Vorschau zerlegen: Extrusionsbahnen je Schicht mit Linientyp,
//! dazu Kennzahlen aus den Orca-Kommentaren (Druckzeit, Filament).

use serde::Serialize;

/// Linientypen; die Nummer geht in das Binärformat für die Oberfläche.
pub const TYPE_NAMES: &[&str] = &[
    "Sonstiges",
    "Außenwand",
    "Innenwand",
    "Überhangwand",
    "Lockeres Infill",
    "Massives Infill",
    "Oberfläche",
    "Unterseite",
    "Brücke",
    "Lückenfüllung",
    "Stützstruktur",
    "Stützschnittstelle",
    "Skirt/Brim",
    "Bügeln",
    "Reinigungsturm",
];

pub fn type_code(orca_name: &str) -> u8 {
    let n = orca_name.trim().to_ascii_lowercase();
    match n.as_str() {
        "outer wall" | "external perimeter" => 1,
        "inner wall" | "perimeter" => 2,
        "overhang wall" | "overhang perimeter" => 3,
        "sparse infill" | "internal infill" => 4,
        "internal solid infill" | "solid infill" => 5,
        "top surface" | "top solid infill" => 6,
        "bottom surface" => 7,
        "bridge" | "internal bridge" | "bridge infill" => 8,
        "gap infill" | "gap fill" => 9,
        "support" | "support material" | "support transition" => 10,
        "support interface" | "support material interface" => 11,
        "skirt" | "brim" | "skirt/brim" => 12,
        "ironing" => 13,
        "prime tower" | "wipe tower" => 14,
        _ => 0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Layer {
    pub z: f32,
    /// Index des ersten Segments dieser Schicht.
    pub first: u32,
    pub count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct GcodeInfo {
    pub druckzeit: Option<String>,
    pub druckzeit_s: Option<u64>,
    pub filament_m: Option<f64>,
    pub filament_g: Option<f64>,
    pub schichten: usize,
    /// Umriss der Modellbahnen (ohne Skirt/Brim, Reinigungsturm).
    pub min: Option<[f32; 3]>,
    pub max: Option<[f32; 3]>,
}

#[derive(Debug, Clone, Default)]
pub struct Preview {
    pub layers: Vec<Layer>,
    /// Je Segment: x1, y1, z1, x2, y2, z2.
    pub segs: Vec<[f32; 6]>,
    pub types: Vec<u8>,
    pub info: GcodeInfo,
}

/// Wert eines Parameters wie `X12.5` aus den Wörtern einer G-Code-Zeile.
fn param(words: &[&str], letter: char) -> Option<f64> {
    words.iter().skip(1).find_map(|w| {
        let mut c = w.chars();
        let first = c.next()?;
        if first.eq_ignore_ascii_case(&letter) { c.as_str().parse().ok() } else { None }
    })
}

/// Orca-Zeitangabe wie „1d 2h 3m 4s“ in Sekunden.
pub fn parse_duration(s: &str) -> Option<u64> {
    let mut total = 0u64;
    let mut any = false;
    for part in s.split_whitespace() {
        let (num, unit) = part.split_at(part.find(|c: char| c.is_alphabetic())?);
        let n: u64 = num.parse().ok()?;
        total += n * match unit {
            "d" => 86400,
            "h" => 3600,
            "m" => 60,
            "s" => 1,
            _ => return None,
        };
        any = true;
    }
    any.then_some(total)
}

fn comment_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(';')?.trim_start();
    let rest = rest.strip_prefix(key)?;
    Some(rest.trim_start().strip_prefix('=')?.trim())
}

/// Punkte eines Bogens von `a` nach `b` (ohne Startpunkt, mit Endpunkt), höchstens ~0,5 mm bzw. 5° je Stück.
/// Mitte über I/J (relativ zum Start) oder Radius R. Leer, wenn der Bogen nicht bestimmt ist.
fn bogen(words: &[&str], im_uhrzeigersinn: bool, a: (f64, f64, f64), b: (f64, f64, f64)) -> Vec<(f64, f64, f64)> {
    use std::f64::consts::TAU;
    let (i, j) = (param(words, 'I'), param(words, 'J'));
    let (cx, cy) = if i.is_some() || j.is_some() {
        (a.0 + i.unwrap_or(0.0), a.1 + j.unwrap_or(0.0))
    } else if let Some(r) = param(words, 'R') {
        // Mitte auf der Mittelsenkrechten; negatives R = Bogen über 180°.
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let d = (dx * dx + dy * dy).sqrt();
        if d < 1e-9 || r.abs() < d / 2.0 {
            return Vec::new();
        }
        let h = (r * r - d * d / 4.0).sqrt();
        let s = if im_uhrzeigersinn == (r > 0.0) { -1.0 } else { 1.0 };
        ((a.0 + b.0) / 2.0 - s * h * dy / d, (a.1 + b.1) / 2.0 + s * h * dx / d)
    } else {
        return Vec::new();
    };
    let r = ((a.0 - cx).powi(2) + (a.1 - cy).powi(2)).sqrt();
    if r < 1e-6 {
        return Vec::new();
    }
    let w0 = (a.1 - cy).atan2(a.0 - cx);
    let w1 = (b.1 - cy).atan2(b.0 - cx);
    let mut dw = w1 - w0;
    if im_uhrzeigersinn {
        while dw >= -1e-9 {
            dw -= TAU;
        }
    } else {
        while dw <= 1e-9 {
            dw += TAU;
        }
    }
    // Start = Ende ist ein Vollkreis; sonst nicht mehr als einen Umlauf.
    if dw.abs() > TAU + 1e-9 {
        dw -= dw.signum() * TAU;
    }
    let n = ((dw.abs() * r / 0.5).ceil()).max((dw.abs() / 5f64.to_radians()).ceil()).clamp(1.0, 720.0) as usize;
    (1..=n)
        .map(|k| {
            let t = k as f64 / n as f64;
            if k == n {
                return b;
            }
            let w = w0 + dw * t;
            (cx + r * w.cos(), cy + r * w.sin(), a.2 + (b.2 - a.2) * t)
        })
        .collect()
}

pub fn parse(text: &str) -> Preview {
    let mut p = Preview::default();
    let (mut x, mut y, mut z, mut e) = (0f64, 0f64, 0f64, 0f64);
    let (mut abs_xyz, mut abs_e) = (true, true);
    let mut ty = 0u8;
    let mut pending_layer = false;
    let mut have_markers = false;
    let mut layer_z: Option<f32> = None;
    let mut have_model = false;
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with(';') {
            if line == ";LAYER_CHANGE" || line.starts_with("; CHANGE_LAYER") {
                have_markers = true;
                pending_layer = true;
            } else if let Some(t) = line.strip_prefix(";TYPE:").or_else(|| line.strip_prefix("; FEATURE:")) {
                ty = type_code(t);
            } else if let Some(v) = comment_value(line, "estimated printing time (normal mode)") {
                p.info.druckzeit = Some(v.to_string());
                p.info.druckzeit_s = parse_duration(v);
            } else if let Some(pos) = line.find("total estimated time:") {
                // Bambu-Variante: "; model printing time: 28m 40s; total estimated time: 34m 3s"
                if p.info.druckzeit.is_none() {
                    let v = line[pos + "total estimated time:".len()..].split(';').next().unwrap_or("").trim();
                    p.info.druckzeit = Some(v.to_string());
                    p.info.druckzeit_s = parse_duration(v);
                }
            } else if let Some(v) = comment_value(line, "filament used [mm]") {
                p.info.filament_m = v.split(',').filter_map(|s| s.trim().parse::<f64>().ok()).reduce(|a, b| a + b).map(|mm| mm / 1000.0);
            } else if let Some(v) = comment_value(line, "filament used [g]") {
                p.info.filament_g = v.split(',').filter_map(|s| s.trim().parse::<f64>().ok()).reduce(|a, b| a + b);
            }
            continue;
        }
        let code = line.split(';').next().unwrap_or("").trim();
        let words: Vec<&str> = code.split_whitespace().collect();
        let Some(cmd) = words.first().map(|w| w.to_ascii_uppercase()) else { continue };
        match cmd.as_str() {
            "G90" => {
                abs_xyz = true;
            }
            "G91" => abs_xyz = false,
            "M82" => abs_e = true,
            "M83" => abs_e = false,
            "G92" => {
                if let Some(v) = param(&words, 'E') {
                    e = v;
                }
                if let Some(v) = param(&words, 'Z') {
                    z = v;
                }
            }
            "G0" | "G1" | "G2" | "G3" => {
                let nx = param(&words, 'X').map(|v| if abs_xyz { v } else { x + v }).unwrap_or(x);
                let ny = param(&words, 'Y').map(|v| if abs_xyz { v } else { y + v }).unwrap_or(y);
                let nz = param(&words, 'Z').map(|v| if abs_xyz { v } else { z + v }).unwrap_or(z);
                let de = match param(&words, 'E') {
                    Some(v) if abs_e => {
                        let d = v - e;
                        e = v;
                        d
                    }
                    Some(v) => v,
                    None => 0.0,
                };
                // Bögen (G2 im, G3 gegen den Uhrzeigersinn) in kurze Geraden zerlegen.
                let mut punkte: Vec<(f64, f64, f64)> = Vec::new();
                if cmd == "G2" || cmd == "G3" {
                    punkte = bogen(&words, cmd == "G2", (x, y, z), (nx, ny, nz));
                }
                if punkte.is_empty() {
                    punkte.push((nx, ny, nz));
                }
                let moved_xy = punkte.len() > 1 || (nx - x).abs() > 1e-9 || (ny - y).abs() > 1e-9;
                if de > 1e-9 && moved_xy {
                    let zf = nz as f32;
                    let new_layer = match layer_z {
                        None => true,
                        Some(lz) if have_markers => pending_layer || (zf - lz).abs() > 1e-4 && zf > lz,
                        Some(lz) => (zf - lz).abs() > 1e-4,
                    };
                    if new_layer {
                        p.layers.push(Layer { z: zf, first: p.segs.len() as u32, count: 0 });
                        layer_z = Some(zf);
                        pending_layer = false;
                    }
                    let (mut ax, mut ay, mut az) = (x, y, z);
                    for &(bx, by, bz) in &punkte {
                        let seg = [ax as f32, ay as f32, az as f32, bx as f32, by as f32, bz as f32];
                        // Umriss nur aus Modellbahnen, ohne Skirt/Brim und Reinigungsturm.
                        if ty != 12 && ty != 14 {
                            have_model = true;
                            for (i, v) in seg.iter().enumerate() {
                                min[i % 3] = min[i % 3].min(*v);
                                max[i % 3] = max[i % 3].max(*v);
                            }
                        }
                        p.segs.push(seg);
                        p.types.push(ty);
                        if let Some(l) = p.layers.last_mut() {
                            l.count += 1;
                        }
                        (ax, ay, az) = (bx, by, bz);
                    }
                }
                x = nx;
                y = ny;
                z = nz;
            }
            _ => {}
        }
    }
    p.info.schichten = p.layers.len();
    if have_model {
        p.info.min = Some(min);
        p.info.max = Some(max);
    }
    p
}

impl Preview {
    /// Binärformat für die Oberfläche (Little Endian):
    /// `"NXG1"`, u32 Schichten, u32 Segmente, je Schicht (f32 z, u32 erstes, u32 Anzahl),
    /// je Segment 6 × f32, danach je Segment ein u8 Linientyp.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(12 + self.layers.len() * 12 + self.segs.len() * 25);
        b.extend_from_slice(b"NXG1");
        b.extend_from_slice(&(self.layers.len() as u32).to_le_bytes());
        b.extend_from_slice(&(self.segs.len() as u32).to_le_bytes());
        for l in &self.layers {
            b.extend_from_slice(&l.z.to_le_bytes());
            b.extend_from_slice(&l.first.to_le_bytes());
            b.extend_from_slice(&l.count.to_le_bytes());
        }
        for s in &self.segs {
            for v in s {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        b.extend_from_slice(&self.types);
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boegen_werden_zerlegt() {
        // Halbkreis um (10,0) mit r = 10 von (0,0) nach (20,0), gegen den Uhrzeigersinn → über y < 0.
        let p = parse("G90\nM83\n;LAYER_CHANGE\nG1 X0 Y0 Z0.2\nG3 X20 Y0 I10 J0 E1\n");
        assert!(p.segs.len() > 20, "{}", p.segs.len());
        let tief = p.segs.iter().map(|s| s[1]).fold(f32::MAX, f32::min);
        assert!((tief + 10.0).abs() < 0.05, "{tief}");
        let ende = p.segs.last().unwrap();
        assert!((ende[3] - 20.0).abs() < 1e-4 && ende[4].abs() < 1e-4);
        // Im Uhrzeigersinn: über y > 0.
        let p = parse("G90\nM83\n;LAYER_CHANGE\nG1 X0 Y0 Z0.2\nG2 X20 Y0 I10 J0 E1\n");
        let hoch = p.segs.iter().map(|s| s[1]).fold(f32::MIN, f32::max);
        assert!((hoch - 10.0).abs() < 0.05, "{hoch}");
        // Vollkreis (Start = Ende) und Radius-Form.
        let p = parse("G90\nM83\n;LAYER_CHANGE\nG1 X0 Y0 Z0.2\nG2 X0 Y0 I5 J0 E1\n");
        assert!(p.segs.len() > 30);
        let p = parse("G90\nM83\n;LAYER_CHANGE\nG1 X0 Y0 Z0.2\nG3 X20 Y0 R10 E1\n");
        let tief = p.segs.iter().map(|s| s[1]).fold(f32::MAX, f32::min);
        assert!((tief + 10.0).abs() < 0.05, "R-Form: {tief}");
    }

    const SAMPLE: &str = "\
; generated by OrcaSlicer
; estimated printing time (normal mode) = 1h 2m 3s
G90
M83
G28
G1 Z0.2 F600
;LAYER_CHANGE
;Z:0.2
;TYPE:Skirt
G1 X10 Y10
G1 X20 Y10 E0.5
;TYPE:Outer wall
G1 X20 Y20 E0.5 ; Kante
G1 X25 Y25 ; Fahrt
G1 E-0.8 ; Rückzug
G1 Z0.4
;LAYER_CHANGE
;Z:0.4
;TYPE:Sparse infill
G1 X30 Y25 E0.4
G2 X35 Y30 I5 J0 E0.3
; filament used [mm] = 1234.5
; filament used [g] = 3.7
";

    #[test]
    fn schichten_und_typen() {
        let p = parse(SAMPLE);
        assert_eq!(p.layers.len(), 2);
        assert_eq!(p.layers[0], Layer { z: 0.2, first: 0, count: 2 });
        // Schicht 2 enthält einen Bogen (G2), der in viele kurze Stücke zerlegt wird.
        let n = p.segs.len() as u32;
        assert!(n > 4);
        assert_eq!(p.layers[1], Layer { z: 0.4, first: 2, count: n - 2 });
        assert_eq!(&p.types[..3], &[12, 1, 4]);
        assert!(p.types[3..].iter().all(|&t| t == 4));
        assert_eq!(p.segs[0], [10.0, 10.0, 0.2, 20.0, 10.0, 0.2]);
    }

    #[test]
    fn kennzahlen() {
        let p = parse(SAMPLE);
        assert_eq!(p.info.druckzeit_s, Some(3723));
        assert_eq!(p.info.filament_m, Some(1.2345));
        assert_eq!(p.info.filament_g, Some(3.7));
        assert_eq!(p.info.schichten, 2);
        // Ohne Skirt: Umriss beginnt bei der Außenwand.
        assert_eq!(p.info.min, Some([20.0, 10.0, 0.2]));
        assert_eq!(p.info.max, Some([35.0, 30.0, 0.4]));
    }

    #[test]
    fn absolute_extrusion_und_g92() {
        let g = "M82\nG1 X0 Y0 Z0.3\nG1 X10 E1\nG1 X20 E1\nG92 E0\nG1 X30 E0.5\n";
        let p = parse(g);
        // Zweite Bewegung ohne E-Zuwachs ist eine Fahrt.
        assert_eq!(p.segs.len(), 2);
        assert_eq!(p.segs[1][0], 20.0);
    }

    #[test]
    fn ohne_layer_markierungen_nach_z() {
        let g = "M83\nG1 Z0.2\nG1 X1 Y0 E1\nG1 Z0.4\nG1 X2 Y0 E1\nG1 Z0.6\nG1 X3 Y0 E1\n";
        assert_eq!(parse(g).layers.len(), 3);
    }

    #[test]
    fn druckzeit_im_bambu_format() {
        let p = parse("; model printing time: 28m 40s; total estimated time: 34m 3s\nM83\n");
        assert_eq!(p.info.druckzeit_s, Some(34 * 60 + 3));
    }

    #[test]
    fn dauer() {
        assert_eq!(parse_duration("2d 1h 0m 5s"), Some(176405));
        assert_eq!(parse_duration("9m 18s"), Some(558));
        assert_eq!(parse_duration("abc"), None);
    }

    #[test]
    fn binaerformat() {
        let p = parse(SAMPLE);
        let b = p.to_bytes();
        assert_eq!(&b[0..4], b"NXG1");
        assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()), 2);
        let n = p.segs.len();
        assert_eq!(u32::from_le_bytes(b[8..12].try_into().unwrap()) as usize, n);
        assert_eq!(b.len(), 12 + 2 * 12 + n * 24 + n);
    }
}
