// 3D-Ansicht: Druckplatte, Modelle (Vorbereiten) und G-Code-Bahnen (Vorschau).
// Koordinaten wie im Drucker: X nach rechts, Y nach hinten, Z nach oben, Ursprung vorne links.

import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";

export interface Lage {
  x: number;
  y: number;
  drehung: number; // Grad um Z
  skalierung: number; // 1 = 100 %
}

/** Farben je Linientyp (Index wie TYPE_NAMES im Rust-Teil). */
export const TYP_FARBEN = [
  "#9a9a9a", "#2f4bd6", "#f5c518", "#7a4bd6", "#d63a2f", "#3bb54a", "#e8512f", "#2fb5a5",
  "#4aa8e8", "#b05cc4", "#8a8a8a", "#5a5a5a", "#c89a3a", "#ff7ab8", "#7fd0c0",
];
export const TYP_NAMEN = [
  "Sonstiges", "Außenwand", "Innenwand", "Überhangwand", "Lockeres Infill", "Massives Infill", "Oberfläche",
  "Unterseite", "Brücke", "Lückenfüllung", "Stützstruktur", "Stützschnittstelle", "Skirt/Brim", "Bügeln", "Reinigungsturm",
];

export interface Schicht {
  z: number;
  first: number;
  count: number;
}

interface ModellObjekt {
  mesh: THREE.Mesh;
  lage: Lage;
}

function cssFarbe(name: string, fallback: string): THREE.Color {
  const v = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
  try {
    return new THREE.Color(v || fallback);
  } catch {
    return new THREE.Color(fallback);
  }
}

export class Viewer {
  private renderer: THREE.WebGLRenderer;
  private scene = new THREE.Scene();
  private camera: THREE.PerspectiveCamera;
  private controls: OrbitControls;
  private bett = new THREE.Group();
  private modelle = new Map<number, ModellObjekt>();
  private vorschauGruppe = new THREE.Group();
  private bahnen: THREE.LineSegments | null = null;
  private bahnPositionen: Float32Array | null = null;
  private bahnTypen: Uint8Array | null = null;
  private schichtenDaten: Schicht[] = [];
  private ausgeblendet = new Set<number>();
  private renderGeplant = false;
  private ausgewaehlt: number | null = null;
  private ungueltig = new Set<number>();
  private bettMass = { w: 235, d: 235, h: 250 };
  private modus: "vorbereiten" | "vorschau" = "vorbereiten";
  private raycaster = new THREE.Raycaster();
  private ebene = new THREE.Plane(new THREE.Vector3(0, 0, 1), 0);
  private ziehen: { id: number; start: THREE.Vector3; lage0: Lage; bewegt: boolean } | null = null;
  private druckPunkt: { x: number; y: number } | null = null;

  /** Wird bei Auswahl (oder Abwahl mit null) aufgerufen. */
  onAuswahl: (id: number | null) => void = () => {};
  /** Während des Ziehens: neue Lage eines Modells. */
  onVerschieben: (id: number, x: number, y: number) => void = () => {};
  /** Ende des Ziehens. */
  onVerschiebenEnde: (id: number) => void = () => {};

  constructor(private canvas: HTMLCanvasElement) {
    this.renderer = new THREE.WebGLRenderer({ canvas, antialias: true, preserveDrawingBuffer: true });
    this.renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
    this.camera = new THREE.PerspectiveCamera(40, 1, 1, 10000);
    this.camera.up.set(0, 0, 1);
    this.controls = new OrbitControls(this.camera, canvas);
    this.controls.enableDamping = false;
    this.controls.screenSpacePanning = true;
    this.controls.addEventListener("change", () => this.render());

    this.scene.add(new THREE.HemisphereLight(0xffffff, 0x666666, 1.4));
    const sonne = new THREE.DirectionalLight(0xffffff, 1.6);
    sonne.position.set(-0.5, -1, 1.6);
    this.scene.add(sonne);
    this.scene.add(this.bett, this.vorschauGruppe);

    new ResizeObserver(() => this.groesse()).observe(canvas);
    canvas.addEventListener("pointerdown", (e) => this.druck(e));
    canvas.addEventListener("pointermove", (e) => this.bewegen(e));
    canvas.addEventListener("pointerup", (e) => this.loslassen(e));
    canvas.addEventListener("pointercancel", (e) => this.loslassen(e));

    this.setzeBett(235, 235, 250);
    this.ansichtZuruecksetzen();
    this.groesse();
  }

  // ------------------------------------------------------------ Grundlagen

  render(): void {
    if (this.renderGeplant) return;
    this.renderGeplant = true;
    requestAnimationFrame(() => {
      this.renderGeplant = false;
      this.renderer.render(this.scene, this.camera);
    });
  }

  private groesse(): void {
    const w = this.canvas.clientWidth;
    const h = this.canvas.clientHeight;
    if (!w || !h) return;
    this.renderer.setSize(w, h, false);
    this.camera.aspect = w / h;
    this.camera.updateProjectionMatrix();
    // Die Seitenleiste überdeckt links 350 px: Bildmitte dorthin verschieben.
    const links = w > 820 ? 350 : 0;
    this.camera.setViewOffset(w, h, -links / 2, 0, w, h);
    this.render();
  }

  /** Farben nach Hell/Dunkel neu setzen. */
  aktualisiereFarben(): void {
    this.scene.background = cssFarbe("--view", "#e0e0e0");
    this.setzeBett(this.bettMass.w, this.bettMass.d, this.bettMass.h);
    for (const [id] of this.modelle) this.faerbe(id);
    this.render();
  }

  setzeBett(w: number, d: number, h: number): void {
    this.bettMass = { w, d, h };
    this.bett.clear();
    const flaeche = new THREE.Mesh(
      new THREE.PlaneGeometry(w, d),
      new THREE.MeshBasicMaterial({ color: cssFarbe("--bed", "#ececec") }),
    );
    flaeche.position.set(w / 2, d / 2, -0.05);
    this.bett.add(flaeche);

    const linien: number[] = [];
    const grob: number[] = [];
    for (let x = 0; x <= w + 1e-6; x += 10) (x % 50 === 0 ? grob : linien).push(x, 0, 0, x, d, 0);
    for (let y = 0; y <= d + 1e-6; y += 10) (y % 50 === 0 ? grob : linien).push(0, y, 0, w, y, 0);
    const gitter = (pts: number[], farbe: THREE.Color) => {
      const g = new THREE.BufferGeometry();
      g.setAttribute("position", new THREE.Float32BufferAttribute(pts, 3));
      return new THREE.LineSegments(g, new THREE.LineBasicMaterial({ color: farbe }));
    };
    const grid = cssFarbe("--grid", "#cdcdcd");
    this.bett.add(gitter(linien, grid));
    this.bett.add(gitter(grob, grid.clone().lerp(cssFarbe("--mute", "#8a8a8a"), 0.35)));
    const rand = gitter([0, 0, 0, w, 0, 0, w, 0, 0, w, d, 0, w, d, 0, 0, d, 0, 0, d, 0, 0, 0, 0], cssFarbe("--line", "#a8a8a8"));
    this.bett.add(rand);
    // Ursprung markieren (vorne links).
    const achsen = new THREE.AxesHelper(12);
    achsen.position.set(0, 0, 0.05);
    this.bett.add(achsen);
    this.render();
  }

  ansichtZuruecksetzen(): void {
    const { w, d } = this.bettMass;
    const ziel = new THREE.Vector3(w / 2, d / 2, 0);
    const abstand = Math.max(w, d) * 2.0;
    this.camera.position.set(w / 2, d / 2 - abstand * 0.72, abstand * 0.7);
    this.controls.target.copy(ziel);
    this.controls.update();
    this.render();
  }

  bild(): string {
    this.renderer.render(this.scene, this.camera);
    return this.canvas.toDataURL("image/png");
  }

  // ------------------------------------------------------------ Modelle

  fuegeModellHinzu(id: number, positionen: Float32Array, lage: Lage): void {
    const g = new THREE.BufferGeometry();
    g.setAttribute("position", new THREE.BufferAttribute(positionen, 3));
    g.computeVertexNormals();
    g.computeBoundingBox();
    const m = new THREE.Mesh(g, new THREE.MeshStandardMaterial({ roughness: 0.7, metalness: 0.05 }));
    m.userData.id = id;
    this.scene.add(m);
    this.modelle.set(id, { mesh: m, lage: { ...lage } });
    this.setzeLage(id, lage);
  }

  entferneModell(id: number): void {
    const o = this.modelle.get(id);
    if (!o) return;
    this.scene.remove(o.mesh);
    o.mesh.geometry.dispose();
    (o.mesh.material as THREE.Material).dispose();
    this.modelle.delete(id);
    if (this.ausgewaehlt === id) this.ausgewaehlt = null;
    this.render();
  }

  setzeLage(id: number, lage: Lage): void {
    const o = this.modelle.get(id);
    if (!o) return;
    o.lage = { ...lage };
    o.mesh.position.set(lage.x, lage.y, 0);
    o.mesh.rotation.set(0, 0, THREE.MathUtils.degToRad(lage.drehung));
    o.mesh.scale.setScalar(lage.skalierung);
    o.mesh.updateMatrixWorld(true);
    this.render();
  }

  /** Grundriss (achsparallel) und Höhe eines Modells in Plattenkoordinaten. */
  umriss(id: number): { min: THREE.Vector3; max: THREE.Vector3 } | null {
    const o = this.modelle.get(id);
    if (!o) return null;
    const box = new THREE.Box3().setFromObject(o.mesh, true);
    return { min: box.min, max: box.max };
  }

  waehle(id: number | null): void {
    this.ausgewaehlt = id;
    for (const [mid] of this.modelle) this.faerbe(mid);
    this.render();
  }

  markiereUngueltig(ids: Set<number>): void {
    this.ungueltig = ids;
    for (const [mid] of this.modelle) this.faerbe(mid);
    this.render();
  }

  private faerbe(id: number): void {
    const o = this.modelle.get(id);
    if (!o) return;
    const mat = o.mesh.material as THREE.MeshStandardMaterial;
    const dunkel = cssFarbe("--card", "#f4f4f4").getHSL({ h: 0, s: 0, l: 0 }).l < 0.5;
    if (this.ungueltig.has(id)) mat.color.set("#d63a2f");
    else if (id === this.ausgewaehlt) mat.color.set("#69e84a");
    else mat.color.set(dunkel ? "#9aa0a8" : "#b4b9c1");
    mat.emissive.set(id === this.ausgewaehlt ? "#1d4a12" : "#000000");
  }

  // ------------------------------------------------------------ Maus

  private strahl(e: PointerEvent): void {
    const r = this.canvas.getBoundingClientRect();
    const p = new THREE.Vector2(((e.clientX - r.left) / r.width) * 2 - 1, -((e.clientY - r.top) / r.height) * 2 + 1);
    this.raycaster.setFromCamera(p, this.camera);
  }

  private trefferModell(e: PointerEvent): number | null {
    this.strahl(e);
    const hits = this.raycaster.intersectObjects([...this.modelle.values()].map((o) => o.mesh), false);
    return hits.length ? (hits[0].object.userData.id as number) : null;
  }

  private ebenenPunkt(e: PointerEvent): THREE.Vector3 | null {
    this.strahl(e);
    const p = new THREE.Vector3();
    return this.raycaster.ray.intersectPlane(this.ebene, p);
  }

  private druck(e: PointerEvent): void {
    this.druckPunkt = { x: e.clientX, y: e.clientY };
    if (this.modus !== "vorbereiten" || e.button !== 0) return;
    const id = this.trefferModell(e);
    if (id === null) return;
    const start = this.ebenenPunkt(e);
    const o = this.modelle.get(id);
    if (!start || !o) return;
    this.controls.enabled = false;
    this.ziehen = { id, start, lage0: { ...o.lage }, bewegt: false };
    this.canvas.setPointerCapture(e.pointerId);
    if (this.ausgewaehlt !== id) {
      this.waehle(id);
      this.onAuswahl(id);
    }
  }

  private bewegen(e: PointerEvent): void {
    if (!this.ziehen) {
      if (this.modus === "vorbereiten") this.canvas.style.cursor = this.trefferModell(e) !== null ? "move" : "grab";
      return;
    }
    const p = this.ebenenPunkt(e);
    if (!p) return;
    const z = this.ziehen;
    const x = Math.round((z.lage0.x + p.x - z.start.x) * 10) / 10;
    const y = Math.round((z.lage0.y + p.y - z.start.y) * 10) / 10;
    z.bewegt = true;
    this.setzeLage(z.id, { ...z.lage0, x, y });
    this.onVerschieben(z.id, x, y);
  }

  private loslassen(e: PointerEvent): void {
    const kurz = this.druckPunkt && Math.hypot(e.clientX - this.druckPunkt.x, e.clientY - this.druckPunkt.y) < 4;
    if (this.ziehen) {
      const z = this.ziehen;
      this.ziehen = null;
      this.controls.enabled = true;
      if (z.bewegt) this.onVerschiebenEnde(z.id);
    } else if (kurz && this.modus === "vorbereiten" && e.button === 0 && this.ausgewaehlt !== null) {
      // Klick ins Leere hebt die Auswahl auf.
      this.waehle(null);
      this.onAuswahl(null);
    }
    this.druckPunkt = null;
  }

  // ------------------------------------------------------------ Modus & Vorschau

  setzeModus(m: "vorbereiten" | "vorschau"): void {
    this.modus = m;
    // In der Vorschau zählen nur die Bahnen; Modelle ausblenden.
    for (const o of this.modelle.values()) o.mesh.visible = m === "vorbereiten";
    this.vorschauGruppe.visible = m === "vorschau";
    this.canvas.style.cursor = "grab";
    this.render();
  }

  /** Liest das Binärformat NXG1 aus dem Rust-Teil. Gibt die Schichten zurück. */
  setzeVorschau(puffer: ArrayBuffer): Schicht[] {
    const dv = new DataView(puffer);
    const magic = String.fromCharCode(dv.getUint8(0), dv.getUint8(1), dv.getUint8(2), dv.getUint8(3));
    if (magic !== "NXG1") throw new Error("Unbekanntes Vorschauformat");
    const nl = dv.getUint32(4, true);
    const ns = dv.getUint32(8, true);
    let o = 12;
    const schichten: Schicht[] = [];
    for (let i = 0; i < nl; i++, o += 12) {
      schichten.push({ z: dv.getFloat32(o, true), first: dv.getUint32(o + 4, true), count: dv.getUint32(o + 8, true) });
    }
    const pos = new Float32Array(puffer.slice(o, o + ns * 24));
    const typen = new Uint8Array(puffer.slice(o + ns * 24, o + ns * 25));

    const farben = new Float32Array(ns * 6);
    const palette = TYP_FARBEN.map((f) => new THREE.Color(f));
    for (let i = 0; i < ns; i++) {
      const c = palette[typen[i]] ?? palette[0];
      farben.set([c.r, c.g, c.b, c.r, c.g, c.b], i * 6);
    }
    if (this.bahnen) {
      this.vorschauGruppe.remove(this.bahnen);
      this.bahnen.geometry.dispose();
    }
    const g = new THREE.BufferGeometry();
    g.setAttribute("position", new THREE.BufferAttribute(pos.slice(), 3));
    g.setAttribute("color", new THREE.BufferAttribute(farben, 3));
    this.bahnen = new THREE.LineSegments(g, new THREE.LineBasicMaterial({ vertexColors: true }));
    this.bahnen.frustumCulled = false;
    this.vorschauGruppe.add(this.bahnen);
    this.bahnPositionen = pos;
    this.bahnTypen = typen;
    this.schichtenDaten = schichten;
    this.ausgeblendet.clear();
    this.render();
    return schichten;
  }

  /** Zeigt Schichten 0..schicht; von der obersten nur den Anteil `anteil` (0–1). */
  zeigeBis(schicht: number, anteil = 1): void {
    if (!this.bahnen || !this.schichtenDaten.length) return;
    const l = this.schichtenDaten[Math.max(0, Math.min(schicht, this.schichtenDaten.length - 1))];
    const ende = l.first + Math.round(l.count * Math.max(0, Math.min(1, anteil)));
    this.bahnen.geometry.setDrawRange(0, ende * 2);
    this.render();
  }

  /** Blendet einen Linientyp aus oder ein. */
  schalteTyp(typ: number, sichtbar: boolean): void {
    if (!this.bahnen || !this.bahnPositionen || !this.bahnTypen) return;
    if (sichtbar) this.ausgeblendet.delete(typ);
    else this.ausgeblendet.add(typ);
    const attr = this.bahnen.geometry.getAttribute("position") as THREE.BufferAttribute;
    const arr = attr.array as Float32Array;
    const src = this.bahnPositionen;
    for (let i = 0; i < this.bahnTypen.length; i++) {
      const o = i * 6;
      if (this.bahnTypen[i] !== typ) continue;
      if (sichtbar) arr.set(src.subarray(o, o + 6), o);
      else {
        // Ausgeblendet: Segment auf einen Punkt zusammenziehen.
        arr[o + 3] = arr[o];
        arr[o + 4] = arr[o + 1];
        arr[o + 5] = arr[o + 2];
      }
    }
    attr.needsUpdate = true;
    this.render();
  }

  vorhandeneTypen(): number[] {
    if (!this.bahnTypen) return [];
    const s = new Set<number>();
    for (const t of this.bahnTypen) s.add(t);
    return [...s].sort((a, b) => a - b);
  }

  leereVorschau(): void {
    if (this.bahnen) {
      this.vorschauGruppe.remove(this.bahnen);
      this.bahnen.geometry.dispose();
      this.bahnen = null;
    }
    this.bahnPositionen = null;
    this.bahnTypen = null;
    this.schichtenDaten = [];
    this.render();
  }
}
