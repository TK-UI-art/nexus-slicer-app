//! Variable Schichthöhe: Profil aus (z, Schichthöhe)-Paaren wie in Orca (`layer_heights_profile.txt`).
//!
//! `adaptiv` folgt Orcas `layer_height_profile_adaptive` (SlicingAdaptive: Höhe aus der Neigung der
//! Oberfläche, Änderung je Schicht höchstens 0,04 mm), `glaetten` Orcas `smooth_height_profile`.

use serde::Deserialize;

use crate::mesh::{Matrix, Mesh};

/// Größte Änderung der Schichthöhe von einer Schicht zur nächsten (Orca: LAYER_HEIGHT_CHANGE_STEP).
const SCHRITT: f64 = 0.04;
const EPS: f64 = 1e-4;

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Parameter {
    /// Höhe der ersten Schicht (initial_layer_print_height)
    pub erste: f64,
    /// Normale Schichthöhe (layer_height)
    pub normal: f64,
    pub min: f64,
    pub max: f64,
}

struct Flaeche {
    z0: f32,
    z1: f32,
    n_cos: f32,
    n_sin: f32,
}

fn hoehe_aus_neigung(f: &Flaeche, abweichung: f32) -> f32 {
    // Orca: min(abweichung / 0.184, 1.44 · abweichung · √(sin/cos))
    let aus_neigung = if f.n_cos > 1e-5 { 1.44 * abweichung * (f.n_sin / f.n_cos).sqrt() } else { f32::MAX };
    (abweichung / 0.184).min(aus_neigung)
}

/// Adaptives Profil für ein Netz in seiner Lage `m` (Boden bei z = 0). `qualitaet` 0 = fein … 1 = schnell.
pub fn adaptiv(mesh: &Mesh, m: &Matrix, p: Parameter, qualitaet: f32) -> Vec<f64> {
    let pts: Vec<[f32; 3]> = mesh.vertices.iter().map(|v| m.apply(*v)).collect();
    let z_min = pts.iter().map(|v| v[2]).fold(f32::MAX, f32::min);
    let hoehe = pts.iter().map(|v| v[2]).fold(f32::MIN, f32::max) - z_min;
    let mut flaechen: Vec<Flaeche> = mesh
        .triangles
        .iter()
        .filter_map(|t| {
            let (a, b, c) = (pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]);
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if l < 1e-12 {
                return None;
            }
            Some(Flaeche {
                z0: a[2].min(b[2]).min(c[2]) - z_min,
                z1: a[2].max(b[2]).max(c[2]) - z_min,
                n_cos: (n[2] / l).abs(),
                n_sin: ((n[0] * n[0] + n[1] * n[1]).sqrt() / l),
            })
        })
        .collect();
    flaechen.sort_by(|a, b| (a.z0, a.z1).partial_cmp(&(b.z0, b.z1)).unwrap_or(std::cmp::Ordering::Equal));

    let q = qualitaet.clamp(0.0, 1.0) as f64;
    let abweichung = if q < 0.5 { p.min + (p.normal - p.min) * 2.0 * q } else { p.max + (p.normal - p.max) * 2.0 * (1.0 - q) } as f32;
    let (h_min, h_max) = (p.min as f32, p.max as f32);

    let naechste = |print_z: f32, aktuell: &mut usize| -> f32 {
        let mut h = h_max;
        let mut i = *aktuell;
        let mut erster = false;
        while i < flaechen.len() {
            let f = &flaechen[i];
            if f.z0 >= print_z {
                break;
            }
            if f.z1 > print_z {
                if !erster {
                    erster = true;
                    *aktuell = i;
                }
                if f.z1 >= print_z + EPS as f32 {
                    h = h.min(hoehe_aus_neigung(f, abweichung));
                }
            }
            i += 1;
        }
        h = h.max(h_min);
        if h > h_min {
            while i < flaechen.len() {
                let f = &flaechen[i];
                if f.z0 >= print_z + h {
                    break;
                }
                i += 1;
                if f.z1 < print_z + EPS as f32 {
                    continue;
                }
                let r = hoehe_aus_neigung(f, abweichung);
                let dz = f.z0 - print_z;
                if r < dz {
                    h = dz;
                } else if r < h {
                    h = r;
                }
            }
            h = h.max(h_min);
        }
        h
    };

    let gesamt = hoehe as f64;
    let mut profil = vec![0.0, p.erste, p.erste, p.erste];
    let mut print_z = p.erste;
    let mut aktuell = 0usize;
    while print_z + EPS < gesamt {
        let mut h = (naechste(print_z as f32, &mut aktuell) as f64).clamp(p.min, p.max);
        let letzte = profil[profil.len() - 1];
        if h > letzte + SCHRITT {
            h = letzte + SCHRITT;
        } else if h < letzte - SCHRITT {
            h = letzte - SCHRITT;
        }
        profil.push(print_z);
        profil.push(h);
        print_z += h;
    }
    let luecke = gesamt - profil[profil.len() - 2];
    if luecke > 0.0 {
        profil.push(gesamt);
        profil.push(luecke.clamp(p.min, p.max));
    }
    profil
}

/// Gauß-Glättung wie in Orca (sechs Durchgänge, die erste Schicht bleibt).
pub fn glaetten(profil: &[f64], p: Parameter, radius: u32, min_behalten: bool) -> Vec<f64> {
    let radius = radius.max(1) as usize;
    let skip = 4usize;
    if profil.len() < skip + 6 || profil.len() % 2 != 0 {
        return profil.to_vec();
    }
    let sigma = 0.3 * (radius as f64 - 1.0) + 0.8;
    let zwei_s2 = 2.0 * sigma * sigma;
    let kern: Vec<f64> = (0..2 * radius + 1)
        .map(|i| {
            let x = i as f64 - radius as f64;
            (-x * x / zwei_s2).exp() / (std::f64::consts::PI * zwei_s2).sqrt()
        })
        .collect();
    let delta = p.max - p.min;
    let inv = if delta != 0.0 { 1.0 / delta } else { 1.0 };
    let band = radius as f64 * p.normal;
    let mut ret = profil.to_vec();
    for _ in 0..6 {
        let alt = ret.clone();
        let n = alt.len();
        let mut neu = alt[..skip].to_vec();
        let mut i = skip;
        while i < n {
            let (zi, hi) = (alt[i], alt[i + 1]);
            let begin = (i as isize - 2 * radius as isize).max(skip as isize) as usize;
            let end = (i + 2 * radius).min(n - 2);
            let (mut h, mut w_sum) = (0.0, 0.0);
            let mut j = begin;
            while j <= end {
                let k = (radius as isize + (j as isize - i as isize) / 2) as usize;
                let dz = (zi - alt[j]).abs();
                if dz * p.normal <= band {
                    let dh = (p.max - alt[j + 1]).abs();
                    let w = kern[k] * (dh * inv).sqrt();
                    h += w * alt[j + 1];
                    w_sum += w;
                }
                j += 2;
            }
            let mut h = if w_sum == 0.0 { hi } else { h / w_sum }.clamp(p.min, p.max);
            if min_behalten {
                h = h.min(hi);
            }
            neu.push(zi);
            neu.push(h);
            i += 2;
        }
        ret = neu;
    }
    ret
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::grundkoerper;

    const P: Parameter = Parameter { erste: 0.2, normal: 0.2, min: 0.08, max: 0.28 };

    fn hoehe_bei(profil: &[f64], z: f64) -> f64 {
        let mut h = profil[1];
        for c in profil.chunks(2) {
            if c[0] <= z {
                h = c[1];
            }
        }
        h
    }

    #[test]
    fn wuerfel_grob_kugel_fein_am_pol() {
        let w = grundkoerper("wuerfel", 20.0).unwrap();
        let pw = adaptiv(&w, &Matrix::IDENTITY, P, 0.5);
        // Senkrechte Wände: grob (max), nur durch Schrittbegrenzung langsam ansteigend.
        assert!((hoehe_bei(&pw, 10.0) - 0.28).abs() < 1e-6, "{:?}", &pw[..12]);
        assert!((pw[pw.len() - 2] - 20.0).abs() < 1e-4);
        let k = grundkoerper("kugel", 20.0).unwrap();
        let pk = adaptiv(&k, &Matrix::IDENTITY, P, 0.5);
        // Nahe der Pole flach → fein; am Äquator senkrecht → grob.
        assert!(hoehe_bei(&pk, 19.5) < hoehe_bei(&pk, 10.0), "Pol {} Äquator {}", hoehe_bei(&pk, 19.5), hoehe_bei(&pk, 10.0));
        let raus: Vec<_> = pk.chunks(2).filter(|c| !(c[1] >= P.min - 1e-9 && c[1] <= P.max + 1e-9)).collect();
        assert!(raus.is_empty(), "{raus:?}");
        // Höchstens 0,04 mm Änderung von Schicht zu Schicht.
        assert!(pk.chunks(2).skip(2).collect::<Vec<_>>().windows(2).all(|w| (w[1][1] - w[0][1]).abs() <= SCHRITT + 1e-9));
    }

    #[test]
    fn glaetten_bleibt_in_grenzen() {
        let k = grundkoerper("kugel", 20.0).unwrap();
        let pk = adaptiv(&k, &Matrix::IDENTITY, P, 0.2);
        let g = glaetten(&pk, P, 5, false);
        assert_eq!(g.len(), pk.len());
        assert_eq!(&g[..4], &pk[..4]);
        assert!(g.chunks(2).all(|c| c[1] >= P.min - 1e-9 && c[1] <= P.max + 1e-9));
    }
}
