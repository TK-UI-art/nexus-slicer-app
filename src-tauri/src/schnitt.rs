//! Schneiden: Ein Netz wird an einer waagrechten Ebene geteilt, die Schnittflächen werden geschlossen.
//!
//! Die Ebene liegt in Weltkoordinaten (nach Drehung und Skalierung des Objekts); beide Hälften
//! werden in dieser Lage zurückgegeben, damit sie auf der Platte dort bleiben, wo sie waren.

use std::collections::HashMap;

use crate::mesh::{Matrix, Mesh};

/// Ergebnis: untere und obere Hälfte (jeweils geschlossen) und ob alle Schnittkanten zu Ringen gefunden wurden.
pub struct Schnitt {
    pub unten: Mesh,
    pub oben: Mesh,
    /// false: Das Netz war an der Schnittstelle nicht geschlossen; manche Deckel fehlen.
    pub dicht: bool,
}

/// Teilt `mesh` (mit Lage `m`) an der Höhe `z`. `None`, wenn die Ebene das Netz nicht schneidet.
pub fn schneide(mesh: &Mesh, m: &Matrix, z: f32) -> Option<Schnitt> {
    let pts: Vec<[f32; 3]> = mesh.vertices.iter().map(|v| m.apply(*v)).collect();
    let (lo, hi) = pts.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[2]), b.max(p[2])));
    if z <= lo + 1e-4 || z >= hi - 1e-4 {
        return None;
    }
    // Punkte genau auf der Ebene leicht nach oben schieben: so entstehen keine entarteten Dreiecke.
    let oben: Vec<bool> = pts.iter().map(|p| p[2] >= z).collect();

    // Gemeinsamer Punktvorrat: Originalpunkte, danach Schnittpunkte auf Kanten (je Kante einmal).
    let mut alle = pts.clone();
    let mut kante: HashMap<(u32, u32), u32> = HashMap::new();
    let mut schnittpunkt = |a: u32, b: u32, alle: &mut Vec<[f32; 3]>| -> u32 {
        let key = (a.min(b), a.max(b));
        *kante.entry(key).or_insert_with(|| {
            let (p, q) = (pts[key.0 as usize], pts[key.1 as usize]);
            let t = (z - p[2]) / (q[2] - p[2]);
            alle.push([p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, z]);
            alle.len() as u32 - 1
        })
    };

    let mut tri_unten: Vec<[u32; 3]> = Vec::new();
    let mut tri_oben: Vec<[u32; 3]> = Vec::new();
    // Schnittkanten (ungerichtet) zwischen Schnittpunkten.
    let mut segmente: Vec<(u32, u32)> = Vec::new();

    for t in &mesh.triangles {
        let s = [oben[t[0] as usize], oben[t[1] as usize], oben[t[2] as usize]];
        let n_oben = s.iter().filter(|&&x| x).count();
        if n_oben == 3 {
            tri_oben.push(*t);
            continue;
        }
        if n_oben == 0 {
            tri_unten.push(*t);
            continue;
        }
        // Den einzelnen Punkt (allein auf seiner Seite) nach vorn drehen, Umlaufsinn bleibt erhalten.
        let allein_oben = n_oben == 1;
        let k = (0..3).find(|&i| s[i] == allein_oben).unwrap();
        let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
        let ab = schnittpunkt(a, b, &mut alle);
        let ac = schnittpunkt(a, c, &mut alle);
        let (allein, paar) = if allein_oben { (&mut tri_oben, &mut tri_unten) } else { (&mut tri_unten, &mut tri_oben) };
        allein.push([a, ab, ac]);
        paar.push([ab, b, c]);
        paar.push([ab, c, ac]);
        if ab != ac {
            segmente.push((ab, ac));
        }
    }

    // Schnittkanten zu Ringen verketten.
    let mut nachbarn: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, &(a, b)) in segmente.iter().enumerate() {
        nachbarn.entry(a).or_default().push(i);
        nachbarn.entry(b).or_default().push(i);
    }
    let mut benutzt = vec![false; segmente.len()];
    let mut ringe: Vec<Vec<u32>> = Vec::new();
    let mut dicht = true;
    for start in 0..segmente.len() {
        if benutzt[start] {
            continue;
        }
        benutzt[start] = true;
        let (erster, mut aktuell) = segmente[start];
        let mut ring = vec![erster];
        loop {
            ring.push(aktuell);
            let weiter = nachbarn.get(&aktuell).and_then(|v| v.iter().copied().find(|&i| !benutzt[i]));
            let Some(i) = weiter else {
                break;
            };
            benutzt[i] = true;
            let (a, b) = segmente[i];
            aktuell = if a == aktuell { b } else { a };
            if aktuell == erster {
                break;
            }
        }
        if aktuell == erster && ring.len() >= 3 {
            ringe.push(ring);
        } else {
            dicht = false;
        }
    }

    // Deckel: Ringe nach Verschachtelung ordnen (gerade Tiefe = Außenrand, ungerade = Loch) und triangulieren.
    let xy = |i: u32| [alle[i as usize][0] as f64, alle[i as usize][1] as f64];
    let flaeche = |r: &[u32]| -> f64 {
        let n = r.len();
        (0..n).map(|i| {
            let (p, q) = (xy(r[i]), xy(r[(i + 1) % n]));
            p[0] * q[1] - q[0] * p[1]
        }).sum::<f64>() / 2.0
    };
    let enthaelt = |r: &[u32], p: [f64; 2]| -> bool {
        let n = r.len();
        let mut drin = false;
        for i in 0..n {
            let (a, b) = (xy(r[i]), xy(r[(i + 1) % n]));
            if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
                drin = !drin;
            }
        }
        drin
    };
    let tiefe: Vec<usize> = (0..ringe.len())
        .map(|i| {
            let p = xy(ringe[i][0]);
            (0..ringe.len()).filter(|&j| j != i && enthaelt(&ringe[j], p)).count()
        })
        .collect();
    let mut deckel: Vec<[u32; 3]> = Vec::new();
    for (i, aussen) in ringe.iter().enumerate() {
        if tiefe[i] % 2 == 1 {
            continue;
        }
        // Löcher: Ringe eine Ebene tiefer, die in diesem Außenrand liegen.
        let loecher: Vec<&Vec<u32>> = (0..ringe.len())
            .filter(|&j| tiefe[j] == tiefe[i] + 1 && enthaelt(aussen, xy(ringe[j][0])))
            .map(|j| &ringe[j])
            .collect();
        let mut idx: Vec<u32> = Vec::new();
        let mut coords: Vec<f64> = Vec::new();
        let mut loch_start = Vec::new();
        let add = |r: &[u32], ccw: bool, idx: &mut Vec<u32>, coords: &mut Vec<f64>| {
            let mut v = r.to_vec();
            if (flaeche(r) > 0.0) != ccw {
                v.reverse();
            }
            for i in v {
                idx.push(i);
                coords.extend(xy(i));
            }
        };
        add(aussen, true, &mut idx, &mut coords);
        for l in loecher {
            loch_start.push(idx.len());
            add(l, false, &mut idx, &mut coords);
        }
        let Ok(tris) = earcutr::earcut(&coords, &loch_start, 2) else {
            dicht = false;
            continue;
        };
        // Fast kollineare Punkte (gerade Schnittkanten über mehrere Dreiecke) ergeben dünne Dreiecke,
        // deren eigene Orientierung unzuverlässig ist. Earcut liefert alle Dreiecke im selben Umlaufsinn:
        // Er wird einmal über die Gesamtfläche bestimmt (Normale nach oben = Deckel der unteren Hälfte).
        let mut summe = 0.0;
        for t in tris.chunks(3) {
            let (p, q, r) = (xy(idx[t[0]]), xy(idx[t[1]]), xy(idx[t[2]]));
            summe += (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
        }
        for t in tris.chunks(3) {
            let (a, b, c) = (idx[t[0]], idx[t[1]], idx[t[2]]);
            if a == b || b == c || a == c {
                continue;
            }
            deckel.push(if summe > 0.0 { [a, b, c] } else { [a, c, b] });
        }
    }
    tri_unten.extend(deckel.iter().copied());
    tri_oben.extend(deckel.iter().map(|t| [t[0], t[2], t[1]]));

    let kompakt = |tris: &[[u32; 3]]| -> Mesh {
        let mut neu: HashMap<u32, u32> = HashMap::new();
        let mut m = Mesh::default();
        for t in tris {
            let mut nt = [0u32; 3];
            for k in 0..3 {
                nt[k] = *neu.entry(t[k]).or_insert_with(|| {
                    m.vertices.push(alle[t[k] as usize]);
                    m.vertices.len() as u32 - 1
                });
            }
            m.triangles.push(nt);
        }
        m
    };
    Some(Schnitt { unten: kompakt(&tri_unten), oben: kompakt(&tri_oben), dicht })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::grundkoerper;

    fn volumen(m: &Mesh) -> f32 {
        m.triangles
            .iter()
            .map(|t| {
                let (a, b, c) = (m.vertices[t[0] as usize], m.vertices[t[1] as usize], m.vertices[t[2] as usize]);
                (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0
            })
            .sum()
    }

    fn geschlossen(m: &Mesh) -> bool {
        let mut k = HashMap::new();
        for t in &m.triangles {
            for i in 0..3 {
                *k.entry((t[i], t[(i + 1) % 3])).or_insert(0) += 1;
            }
        }
        let schlecht: Vec<_> = k.iter().filter(|(&(a, b), &n)| !(n == 1 && k.get(&(b, a)) == Some(&1))).collect();
        if !schlecht.is_empty() {
            eprintln!("{} schlechte Kanten, z. B. {:?}", schlecht.len(), &schlecht[..schlecht.len().min(6)]);
            for (&(a, b), _) in schlecht.iter().take(3) {
                eprintln!("  {:?} {:?}", m.vertices[a as usize], m.vertices[b as usize]);
            }
        }
        schlecht.is_empty()
    }

    #[test]
    fn wuerfel_halbieren() {
        let w = grundkoerper("wuerfel", 20.0).unwrap();
        let s = schneide(&w, &Matrix::IDENTITY, 5.0).unwrap();
        assert!(s.dicht);
        assert!(geschlossen(&s.unten) && geschlossen(&s.oben));
        assert!((volumen(&s.unten) - 20.0 * 20.0 * 5.0).abs() < 1.0, "{}", volumen(&s.unten));
        assert!((volumen(&s.oben) - 20.0 * 20.0 * 15.0).abs() < 1.0, "{}", volumen(&s.oben));
    }

    #[test]
    fn rohr_mit_loch() {
        // Zylinder minus kleinerer Zylinder (umgedreht eingefügt) = Rohr; Deckel muss ein Loch haben.
        let aussen = grundkoerper("zylinder", 20.0).unwrap();
        let mut innen = grundkoerper("zylinder", 10.0).unwrap();
        for t in &mut innen.triangles {
            t.swap(1, 2);
        }
        let mut rohr = aussen.clone();
        let base = rohr.vertices.len() as u32;
        rohr.vertices.extend(innen.vertices.iter().map(|v| [v[0], v[1], v[2] * 2.0]));
        rohr.triangles.extend(innen.triangles.iter().map(|t| [t[0] + base, t[1] + base, t[2] + base]));
        let s = schneide(&rohr, &Matrix::IDENTITY, 10.0).unwrap();
        assert!(s.dicht);
        let soll = std::f32::consts::PI * (100.0 - 25.0) * 10.0;
        assert!((volumen(&s.unten) - soll).abs() / soll < 0.02, "{} statt {soll}", volumen(&s.unten));
        assert!(geschlossen(&s.unten));
    }

    #[test]
    fn gedreht_und_ausserhalb() {
        let w = grundkoerper("wuerfel", 10.0).unwrap();
        assert!(schneide(&w, &Matrix::IDENTITY, 12.0).is_none());
        // 45° um X: Höhe 10·√2, Schnitt in der Mitte → zwei gleiche Hälften.
        let (s, c) = std::f32::consts::FRAC_PI_4.sin_cos();
        let m = Matrix([[1.0, 0.0, 0.0], [0.0, c, s], [0.0, -s, c], [0.0, 0.0, 0.0]]);
        let lo = w.vertices.iter().map(|v| m.apply(*v)[2]).fold(f32::MAX, f32::min);
        let hi = w.vertices.iter().map(|v| m.apply(*v)[2]).fold(f32::MIN, f32::max);
        let sch = schneide(&w, &m, (lo + hi) / 2.0).unwrap();
        assert!((volumen(&sch.unten) - 500.0).abs() < 1.0 && (volumen(&sch.oben) - 500.0).abs() < 1.0);
    }
}
