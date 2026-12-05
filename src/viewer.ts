// 3D-Ansicht: Druckplatte, Modelle (Vorbereiten) und G-Code-Bahnen (Vorschau).
// Koordinaten wie im Drucker: X nach rechts, Y nach hinten, Z nach oben, Ursprung vorne links.

import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { TransformControls } from "three/examples/jsm/controls/TransformControls.js";

/** Lage eines Modells: Mitte (x, y), Drehung als Quaternion, Skalierung je Achse (negativ = gespiegelt).
 *  Die Höhe ergibt sich: Das Modell liegt immer auf dem Bett. */
export interface Lage {
  x: number;
  y: number;
  q: [number, number, number, number];
  s: [number, number, number];
}

export const neueLage = (x = 0, y = 0): Lage => ({ x, y, q: [0, 0, 0, 1], s: [1, 1, 1] });

/** Orca-Teiltypen. */
export type TeilTyp = "normal_part" | "modifier_part" | "negative_part" | "support_blocker" | "support_enforcer";

/** Lage eines Teils relativ zur Mitte seines Objekts (Objektachsen, vor der Lage des Objekts). */
export interface TeilLage {
  x: number;
  y: number;
  z: number;
  q: [number, number, number, number];
  s: [number, number, number];
}

export const TEIL_FARBEN: Record<TeilTyp, string> = {
  normal_part: "#b4b9c1",
  modifier_part: "#f5c518",
  negative_part: "#7a7a7a",
  support_blocker: "#e8512f",
  support_enforcer: "#2f8be8",
};

export type Werkzeug = "verschieben" | "drehen" | "skalieren" | "flaeche" | "schneiden" | "schichthoehe" | "stuetzen" | "naht" | null;

/** Farben der Bemalung: [nichts, erzwingen, blockieren] (wie in Orca: blau/rot). */
const MAL_FARBEN = [new THREE.Color("#b4b9c1"), new THREE.Color("#2f8be8"), new THREE.Color("#e8512f")];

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
  tfirst: number;
  tcount: number;
}

/** Wonach die Bahnen eingefärbt werden (wie Orcas Vorschau). */
export type Farbschema = "typ" | "speed" | "flow" | "width" | "height" | "fan" | "temp" | "schicht";

export const SCHEMA_NAMEN: Record<Farbschema, [string, string]> = {
  typ: ["Linientyp", ""],
  speed: ["Geschwindigkeit", "mm/s"],
  flow: ["Volumenstrom", "mm³/s"],
  width: ["Linienbreite", "mm"],
  height: ["Schichthöhe", "mm"],
  fan: ["Lüfter", "%"],
  temp: ["Temperatur", "°C"],
  schicht: ["Schichtzeit (geschätzt)", "s"],
};

/** Farbverlauf wie in Orca (blau → grün → gelb → rot). */
export const VERLAUF = ["#0b2c7a", "#135985", "#1c8891", "#04d60f", "#aaf200", "#fcf903", "#f5ce0a", "#d16830", "#c2523c", "#942616"];

export interface Vorschaudaten {
  pos: Float32Array;
  typen: Uint8Array;
  speed: Float32Array;
  width: Float32Array;
  height: Float32Array;
  flow: Float32Array;
  temp: Float32Array;
  fan: Uint8Array;
  travel: Float32Array;
}

/** Bereich und Statistik eines Farbschemas für die Legende. */
export interface Legende {
  schema: Farbschema;
  min: number;
  max: number;
  /** Je Linientyp: geschätzte Zeit (s) und Länge (mm). */
  typen: { typ: number; zeit: number; laenge: number }[];
}

const BAHN_VS = `
  attribute vec3 iA;
  attribute vec3 iB;
  attribute vec2 iWH;
  attribute vec3 iFarbe;
  attribute float iTyp;
  uniform float uVersteckt[16];
  uniform float uZmin;
  varying vec3 vFarbe;
  varying vec3 vNormale;
  void main() {
    vec3 d = iB - iA;
    float len = length(d);
    if (uVersteckt[int(iTyp + 0.5)] > 0.5 || iB.z < uZmin - 1e-4 || len < 1e-6) {
      gl_Position = vec4(0.0, 0.0, 2.0, 1.0);
      return;
    }
    vec3 x = d / len;
    vec3 y = abs(x.z) > 0.99 ? vec3(0.0, 1.0, 0.0) : normalize(cross(vec3(0.0, 0.0, 1.0), x));
    vec3 z = cross(x, y);
    // Enden um die halbe Breite verlängern, damit Ecken geschlossen wirken.
    float w = iWH.x;
    vec3 p = iA + x * ((position.x + 0.5) * (len + w) - 0.5 * w) + y * (position.y * w) + z * ((position.z - 0.5) * iWH.y);
    vNormale = normalize(x * normal.x + y * normal.y + z * normal.z);
    vFarbe = iFarbe;
    gl_Position = projectionMatrix * modelViewMatrix * vec4(p, 1.0);
  }
`;

const BAHN_FS = `
  varying vec3 vFarbe;
  varying vec3 vNormale;
  void main() {
    vec3 l = normalize(vec3(-0.35, -0.6, 0.9));
    float d = max(dot(normalize(vNormale), l), 0.0);
    gl_FragColor = vec4(vFarbe * (0.42 + 0.62 * d), 1.0);
  }
`;

interface ModellObjekt {
  mesh: THREE.Mesh;
  /** Halbe Höhe des Netzes: Die Ansicht dreht um die Mitte, Orca bekommt das Netz mit Boden bei z = 0. */
  hz: number;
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
  private bahnen: THREE.Mesh | null = null;
  private bahnGeo: THREE.InstancedBufferGeometry | null = null;
  private bahnMat: THREE.ShaderMaterial | null = null;
  private leerfahrten: THREE.LineSegments | null = null;
  private kopf: THREE.Mesh;
  private daten: Vorschaudaten | null = null;
  private schichtenDaten: Schicht[] = [];
  private ausgeblendet = new Set<number>();
  private schema: Farbschema = "typ";
  private zeigeTravel = false;
  private bereich = { von: 0, bis: 0, anteil: 1 };
  private renderGeplant = false;
  private ausgewaehlt: number | null = null;
  private ungueltig = new Set<number>();
  private bettMass = { w: 235, d: 235, h: 250 };
  private modus: "vorbereiten" | "vorschau" = "vorbereiten";
  private raycaster = new THREE.Raycaster();
  private ebene = new THREE.Plane(new THREE.Vector3(0, 0, 1), 0);
  private ziehen: { id: number; start: THREE.Vector3; x0: number; y0: number; bewegt: boolean; mit: { id: number; x0: number; y0: number }[] } | null = null;
  /** Weitere ausgewählte Objekte (Mehrfachauswahl, ohne das Hauptobjekt). */
  private mehr = new Set<number>();
  /** Nur diese Objekte zeigen (aktive Platte); null = alle. */
  private sichtbar: Set<number> | null = null;
  private druckPunkt: { x: number; y: number } | null = null;
  private gizmo: TransformControls;
  private werkzeug: Werkzeug = null;
  private flaechenMarke: THREE.Mesh;
  /** Teile (Modifier usw.) als Kinder ihres Objektnetzes, Schlüssel = eindeutige Teilnummer. */
  private teile = new Map<number, { mesh: THREE.Mesh; hz: number; obj: number; typ: TeilTyp }>();
  private ausgewaehltTeil: number | null = null;
  private schnittEbene: THREE.Mesh;
  private bereichKasten: THREE.Mesh;
  /** Bemalung des ausgewählten Objekts beim Malen (0/1/2 je Dreieck), wird direkt verändert. */
  private malDaten: Uint8Array | null = null;
  private malId: number | null = null;
  private schwerpunkte = new Map<number, Float32Array>();
  private malt = false;
  /** Pinsel: Radius in mm und Zustand beim Malen (1 erzwingen, 2 blockieren, 0 radieren). */
  pinsel = { radius: 3, zustand: 1 };
  onMalStart: () => void = () => {};
  onMalEnde: () => void = () => {};

  /** Wird bei Auswahl (oder Abwahl mit null) aufgerufen; `teil` = angeklicktes Teil, `umschalt` = Mehrfachauswahl. */
  onAuswahl: (id: number | null, teil: number | null, umschalt?: boolean) => void = () => {};
  /** Schneiden: Klick auf ein Modell setzt die Schnitthöhe. */
  onSchnittHoehe: (z: number) => void = () => {};
  /** Während ein Teil mit dem Griff bewegt wird. */
  onTeilLage: (obj: number, teil: number, lage: TeilLage) => void = () => {};
  /** Eine Bearbeitung (Ziehen, Griff, Auf Fläche legen) beginnt – Zeitpunkt für „Rückgängig“. */
  onLageStart: (id: number) => void = () => {};
  /** Während der Bearbeitung: neue Lage eines Modells. */
  onLage: (id: number, lage: Lage) => void = () => {};
  /** Ende der Bearbeitung. */
  onLageEnde: (id: number) => void = () => {};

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

    // Griffe zum Verschieben, Drehen und Skalieren (wie in Orca: M, R, S).
    this.gizmo = new TransformControls(this.camera, canvas);
    this.gizmo.setSize(0.9);
    this.gizmo.showZ = false;
    this.gizmo.addEventListener("change", () => this.render());
    this.gizmo.addEventListener("dragging-changed", (e) => {
      const an = Boolean((e as unknown as { value: boolean }).value);
      this.controls.enabled = !an;
      const id = this.ausgewaehlt;
      if (id === null) return;
      if (an) this.onLageStart(id);
      else this.onLageEnde(id);
    });
    this.gizmo.addEventListener("objectChange", () => {
      const id = this.ausgewaehlt;
      const o = id === null ? undefined : this.modelle.get(id);
      if (!o || id === null) return;
      const t = this.ausgewaehltTeil === null ? undefined : this.teile.get(this.ausgewaehltTeil);
      this.aufsBett(o);
      if (t && this.ausgewaehltTeil !== null) this.onTeilLage(id, this.ausgewaehltTeil, this.teilLageVon(t.mesh));
      this.onLage(id, this.lageVon(o));
    });
    this.scene.add(this.gizmo.getHelper());

    this.flaechenMarke = new THREE.Mesh(
      new THREE.BufferGeometry(),
      new THREE.MeshBasicMaterial({ color: "#69e84a", transparent: true, opacity: 0.55, side: THREE.DoubleSide, depthTest: false }),
    );
    this.flaechenMarke.visible = false;
    this.flaechenMarke.renderOrder = 10;
    this.scene.add(this.flaechenMarke);

    this.schnittEbene = new THREE.Mesh(
      new THREE.PlaneGeometry(1, 1),
      new THREE.MeshBasicMaterial({ color: "#69e84a", transparent: true, opacity: 0.4, side: THREE.DoubleSide, depthWrite: false }),
    );
    const rand = new THREE.LineSegments(
      new THREE.EdgesGeometry(new THREE.PlaneGeometry(1, 1)),
      new THREE.LineBasicMaterial({ color: "#2f8a1a" }),
    );
    this.schnittEbene.add(rand);
    this.schnittEbene.visible = false;
    this.schnittEbene.renderOrder = 5;
    this.scene.add(this.schnittEbene);

    this.bereichKasten = new THREE.Mesh(
      new THREE.BoxGeometry(1, 1, 1),
      new THREE.MeshBasicMaterial({ color: "#4aa8e8", transparent: true, opacity: 0.22, depthWrite: false }),
    );
    this.bereichKasten.add(new THREE.LineSegments(new THREE.EdgesGeometry(new THREE.BoxGeometry(1, 1, 1)), new THREE.LineBasicMaterial({ color: "#2f7fb8" })));
    this.bereichKasten.visible = false;
    this.bereichKasten.renderOrder = 6;
    this.scene.add(this.bereichKasten);

    // Düse: zeigt in der Vorschau die Stelle, bis zu der gedruckt ist.
    const kegel = new THREE.ConeGeometry(1.2, 4, 16);
    kegel.rotateX(-Math.PI / 2);
    kegel.translate(0, 0, 2);
    this.kopf = new THREE.Mesh(kegel, new THREE.MeshStandardMaterial({ color: "#69e84a", emissive: "#1d4a12" }));
    this.kopf.visible = false;
    this.vorschauGruppe.add(this.kopf);

    new ResizeObserver(() => this.groesse()).observe(canvas);
    canvas.addEventListener("pointerdown", (e) => this.druck(e));
    canvas.addEventListener("pointermove", (e) => this.bewegen(e));
    canvas.addEventListener("pointerup", (e) => this.loslassen(e));
    canvas.addEventListener("pointercancel", (e) => this.loslassen(e));
    canvas.addEventListener("contextmenu", (e) => {
      if (this.werkzeug === "stuetzen" || this.werkzeug === "naht") e.preventDefault();
    });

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

  /** Testhilfe: Kamera nah an die Bettmitte. */
  naheAnsicht(): void {
    const { w, d } = this.bettMass;
    this.camera.position.set(w / 2 - 40, d / 2 - 70, 75);
    this.controls.target.set(w / 2, d / 2, 8);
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
    g.computeBoundingBox();
    const hz = (g.boundingBox!.max.z + g.boundingBox!.min.z) / 2;
    g.translate(0, 0, -hz);
    g.computeVertexNormals();
    g.computeBoundingBox();
    const m = new THREE.Mesh(g, new THREE.MeshStandardMaterial({ roughness: 0.7, metalness: 0.05, side: THREE.DoubleSide }));
    m.userData.id = id;
    m.visible = this.modus === "vorbereiten" && (!this.sichtbar || this.sichtbar.has(id));
    this.scene.add(m);
    this.modelle.set(id, { mesh: m, hz });
    this.setzeLage(id, lage);
  }

  entferneModell(id: number): void {
    const o = this.modelle.get(id);
    if (!o) return;
    if (this.gizmo.object === o.mesh || (this.gizmo.object && this.gizmo.object.parent === o.mesh)) this.gizmo.detach();
    for (const [uid, t] of [...this.teile]) if (t.obj === id) this.entferneTeil(uid);
    this.scene.remove(o.mesh);
    o.mesh.geometry.dispose();
    (o.mesh.material as THREE.Material).dispose();
    this.modelle.delete(id);
    if (this.ausgewaehlt === id) this.ausgewaehlt = null;
    this.render();
  }

  /** Setzt die Lage; die Höhe wird so gewählt, dass das Modell auf dem Bett liegt. Gibt die tatsächliche Lage zurück. */
  setzeLage(id: number, lage: Lage): Lage | null {
    const o = this.modelle.get(id);
    if (!o) return null;
    o.mesh.position.set(lage.x, lage.y, 0);
    o.mesh.quaternion.set(...lage.q).normalize();
    o.mesh.scale.set(...lage.s);
    this.aufsBett(o);
    this.render();
    return this.lageVon(o);
  }

  lage(id: number): Lage | null {
    const o = this.modelle.get(id);
    return o ? this.lageVon(o) : null;
  }

  private lageVon(o: ModellObjekt): Lage {
    const m = o.mesh;
    return {
      x: Math.round(m.position.x * 1000) / 1000,
      y: Math.round(m.position.y * 1000) / 1000,
      q: [m.quaternion.x, m.quaternion.y, m.quaternion.z, m.quaternion.w],
      s: [m.scale.x, m.scale.y, m.scale.z],
    };
  }

  /** Hebt oder senkt das Modell, bis sein tiefster Punkt auf dem Bett liegt. */
  private aufsBett(o: ModellObjekt): void {
    o.mesh.updateMatrixWorld(true);
    const box = this.koerperBox(o);
    if (Number.isFinite(box.min.z) && Math.abs(box.min.z) > 1e-9) {
      const dz = -box.min.z;
      o.mesh.position.z += dz;
      o.mesh.updateMatrixWorld(true);
      // Hülle verschiebt sich mit, ohne alle Punkte neu zu rechnen.
      const netze = [o.mesh, ...o.mesh.children.filter((c) => c instanceof THREE.Mesh && c.userData.typ === "normal_part")] as THREE.Mesh[];
      const k = netze.map((m) => m.geometry.id + ":" + m.matrixWorld.elements.map((v) => v.toFixed(5)).join(",")).join("|");
      o.mesh.userData.boxCache = { k, b: box.clone().translate(new THREE.Vector3(0, 0, dz)) };
    }
  }

  /** Genaue Hülle aus Hauptnetz und normalen Teilen (Modifier, negative Körper usw. zählen nicht).
   *  Zwischengespeichert, solange sich Lage und Teile nicht ändern (große Modelle haben Millionen Punkte). */
  private koerperBox(o: ModellObjekt): THREE.Box3 {
    o.mesh.updateMatrixWorld(true);
    const netze0 = [o.mesh, ...o.mesh.children.filter((c) => c instanceof THREE.Mesh && c.userData.typ === "normal_part")] as THREE.Mesh[];
    const schluessel = netze0.map((m) => m.geometry.id + ":" + m.matrixWorld.elements.map((v) => v.toFixed(5)).join(",")).join("|");
    const c = o.mesh.userData.boxCache as { k: string; b: THREE.Box3 } | undefined;
    if (c && c.k === schluessel) return c.b.clone();
    const b = this.berechneKoerperBox(o);
    o.mesh.userData.boxCache = { k: schluessel, b: b.clone() };
    return b;
  }

  private berechneKoerperBox(o: ModellObjekt): THREE.Box3 {
    const box = new THREE.Box3();
    const v = new THREE.Vector3();
    const netze = [o.mesh, ...o.mesh.children.filter((c) => c instanceof THREE.Mesh && c.userData.typ === "normal_part")] as THREE.Mesh[];
    for (const m of netze) {
      m.updateMatrixWorld(true);
      const pos = m.geometry.getAttribute("position");
      for (let i = 0; i < pos.count; i++) box.expandByPoint(v.fromBufferAttribute(pos, i).applyMatrix4(m.matrixWorld));
    }
    return box;
  }

  // ------------------------------------------------------------ Teile

  fuegeTeilHinzu(obj: number, uid: number, positionen: Float32Array, typ: TeilTyp, lage: TeilLage): void {
    const o = this.modelle.get(obj);
    if (!o) return;
    const g = new THREE.BufferGeometry();
    g.setAttribute("position", new THREE.BufferAttribute(positionen, 3));
    g.computeBoundingBox();
    const hz = (g.boundingBox!.max.z + g.boundingBox!.min.z) / 2;
    g.translate(0, 0, -hz);
    g.computeVertexNormals();
    const normal = typ === "normal_part";
    const mat = new THREE.MeshStandardMaterial({
      roughness: 0.7,
      metalness: 0.05,
      side: THREE.DoubleSide,
      transparent: !normal,
      opacity: normal ? 1 : 0.42,
      depthWrite: normal,
    });
    const m = new THREE.Mesh(g, mat);
    m.userData = { id: obj, teil: uid, typ };
    m.renderOrder = normal ? 0 : 2;
    o.mesh.add(m);
    this.teile.set(uid, { mesh: m, hz, obj, typ });
    this.setzeTeilLage(uid, lage);
    this.faerbe(obj);
  }

  entferneTeil(uid: number): void {
    const t = this.teile.get(uid);
    if (!t) return;
    if (this.gizmo.object === t.mesh) this.gizmo.detach();
    t.mesh.parent?.remove(t.mesh);
    t.mesh.geometry.dispose();
    (t.mesh.material as THREE.Material).dispose();
    this.teile.delete(uid);
    if (this.ausgewaehltTeil === uid) this.ausgewaehltTeil = null;
    const o = this.modelle.get(t.obj);
    if (o) this.aufsBett(o);
    this.render();
  }

  /** Teile eines Objekts, die die Ansicht kennt. */
  teileVon(obj: number): number[] {
    return [...this.teile].filter(([, t]) => t.obj === obj).map(([uid]) => uid);
  }

  setzeTeilLage(uid: number, l: TeilLage): void {
    const t = this.teile.get(uid);
    if (!t) return;
    t.mesh.position.set(l.x, l.y, l.z);
    t.mesh.quaternion.set(...l.q).normalize();
    t.mesh.scale.set(...l.s);
    const o = this.modelle.get(t.obj);
    if (o) this.aufsBett(o);
    this.render();
  }

  private teilLageVon(m: THREE.Mesh): TeilLage {
    const r = (v: number) => Math.round(v * 1000) / 1000;
    return {
      x: r(m.position.x),
      y: r(m.position.y),
      z: r(m.position.z),
      q: [m.quaternion.x, m.quaternion.y, m.quaternion.z, m.quaternion.w],
      s: [m.scale.x, m.scale.y, m.scale.z],
    };
  }

  /** Lage eines Teils als 3MF-Komponente relativ zum Hauptnetz, wie es der Rust-Teil kennt (Boden bei z = 0). */
  teilMatrix3mf(uid: number): number[] | null {
    const t = this.teile.get(uid);
    const o = t && this.modelle.get(t.obj);
    if (!t || !o) return null;
    t.mesh.updateMatrix();
    const k = new THREE.Matrix4()
      .makeTranslation(0, 0, o.hz)
      .multiply(t.mesh.matrix)
      .multiply(new THREE.Matrix4().makeTranslation(0, 0, -t.hz));
    const e = k.elements;
    return [e[0], e[1], e[2], e[4], e[5], e[6], e[8], e[9], e[10], e[12], e[13], e[14]].map((v) => Math.round(v * 1e6) / 1e6);
  }

  /** Lage als 3MF-Matrix (Zeilenvektoren, 12 Werte) für das Netz, wie es der Rust-Teil kennt (Boden bei z = 0). */
  matrix3mf(id: number): number[] | null {
    const o = this.modelle.get(id);
    if (!o) return null;
    o.mesh.updateMatrixWorld(true);
    const m = new THREE.Matrix4().multiplyMatrices(o.mesh.matrixWorld, new THREE.Matrix4().makeTranslation(0, 0, -o.hz));
    const e = m.elements;
    return [e[0], e[1], e[2], e[4], e[5], e[6], e[8], e[9], e[10], e[12], e[13], e[14]].map((v) => Math.round(v * 1e6) / 1e6);
  }

  /** Grundriss (achsparallel) und Höhe eines Modells in Plattenkoordinaten (ohne Modifier usw.). */
  umriss(id: number): { min: THREE.Vector3; max: THREE.Vector3 } | null {
    const o = this.modelle.get(id);
    if (!o) return null;
    const box = this.koerperBox(o);
    return { min: box.min, max: box.max };
  }

  waehle(id: number | null, teil: number | null = null, mehr: Iterable<number> = []): void {
    this.mehr = new Set([...mehr].filter((x) => x !== id));
    this.ausgewaehlt = id;
    this.ausgewaehltTeil = id === null ? null : teil;
    for (const [mid] of this.modelle) this.faerbe(mid);
    this.aktualisiereGizmo();
    this.render();
  }

  // ------------------------------------------------------------ Werkzeuge

  // ------------------------------------------------------------ Malen

  /** Zeigt die Bemalung `daten` auf dem Objekt `id` und erlaubt das Malen darauf (null = aus). */
  zeigeBemalung(id: number | null, daten: Uint8Array | null): void {
    if (this.malId !== null && this.malId !== id) {
      const alt = this.modelle.get(this.malId);
      if (alt) {
        alt.mesh.geometry.deleteAttribute("color");
        (alt.mesh.material as THREE.MeshStandardMaterial).vertexColors = false;
        (alt.mesh.material as THREE.MeshStandardMaterial).needsUpdate = true;
        this.faerbe(this.malId);
      }
    }
    this.malId = id;
    this.malDaten = daten;
    const o = id === null ? undefined : this.modelle.get(id);
    if (!o || !daten) {
      this.malId = null;
      this.render();
      return;
    }
    const g = o.mesh.geometry;
    const n = g.getAttribute("position").count;
    const farben = new Float32Array(n * 3);
    g.setAttribute("color", new THREE.BufferAttribute(farben, 3));
    const mat = o.mesh.material as THREE.MeshStandardMaterial;
    mat.vertexColors = true;
    mat.needsUpdate = true;
    this.faerbe(id!);
    this.aktualisiereMalFarben(0, n / 3);
  }

  private aktualisiereMalFarben(von: number, bis: number): void {
    const o = this.malId === null ? undefined : this.modelle.get(this.malId);
    if (!o || !this.malDaten) return;
    const attr = o.mesh.geometry.getAttribute("color") as THREE.BufferAttribute;
    const a = attr.array as Float32Array;
    for (let t = von; t < bis; t++) {
      const c = MAL_FARBEN[this.malDaten[t]] ?? MAL_FARBEN[0];
      for (let k = 0; k < 3; k++) a.set([c.r, c.g, c.b], (t * 3 + k) * 3);
    }
    attr.needsUpdate = true;
    this.render();
  }

  private schwerpunkteVon(id: number, g: THREE.BufferGeometry): Float32Array {
    let s = this.schwerpunkte.get(id);
    const pos = g.getAttribute("position");
    if (!s || s.length !== pos.count) {
      s = new Float32Array(pos.count);
      const p = pos.array as Float32Array;
      for (let t = 0; t < pos.count / 3; t++) {
        for (let k = 0; k < 3; k++) s[t * 3 + k] = (p[t * 9 + k] + p[t * 9 + 3 + k] + p[t * 9 + 6 + k]) / 3;
      }
      this.schwerpunkte.set(id, s);
    }
    return s;
  }

  /** Ein Pinselstrich an der Mausposition. Gibt false zurück, wenn das Objekt nicht getroffen wurde. */
  private male(e: PointerEvent): boolean {
    const o = this.malId === null ? undefined : this.modelle.get(this.malId);
    if (!o || !this.malDaten) return false;
    this.strahl(e);
    const hit = this.raycaster.intersectObject(o.mesh, false)[0];
    if (!hit) return false;
    const zustand = e.shiftKey ? 0 : e.button === 2 || (e.buttons & 2) ? 2 : this.pinsel.zustand;
    const lokal = o.mesh.worldToLocal(hit.point.clone());
    const sk = (Math.abs(o.mesh.scale.x) + Math.abs(o.mesh.scale.y) + Math.abs(o.mesh.scale.z)) / 3 || 1;
    const r2 = (this.pinsel.radius / sk) ** 2;
    const s = this.schwerpunkteVon(this.malId!, o.mesh.geometry);
    let von = Infinity, bis = -1;
    const n = s.length / 3;
    for (let t = 0; t < n; t++) {
      const dx = s[t * 3] - lokal.x, dy = s[t * 3 + 1] - lokal.y, dz = s[t * 3 + 2] - lokal.z;
      if (dx * dx + dy * dy + dz * dz <= r2 || t === hit.faceIndex) {
        if (this.malDaten[t] !== zustand) {
          this.malDaten[t] = zustand;
          von = Math.min(von, t);
          bis = Math.max(bis, t);
        }
      }
    }
    if (bis >= 0) this.aktualisiereMalFarben(von, bis + 1);
    return true;
  }

  /** Markiert Überhänge (Neigung zur Waagrechten unter `grad`) als „erzwingen“. Gibt die Anzahl zurück. */
  markiereUeberhaenge(grad: number): number {
    const o = this.malId === null ? undefined : this.modelle.get(this.malId);
    if (!o || !this.malDaten) return 0;
    o.mesh.updateMatrixWorld(true);
    const pos = o.mesh.geometry.getAttribute("position");
    const a = new THREE.Vector3(), b = new THREE.Vector3(), c = new THREE.Vector3(), n = new THREE.Vector3();
    const grenze = Math.cos(THREE.MathUtils.degToRad(grad));
    const boden = this.koerperBox(o).min.z + 0.2;
    let anzahl = 0;
    for (let t = 0; t < pos.count / 3; t++) {
      a.fromBufferAttribute(pos, t * 3).applyMatrix4(o.mesh.matrixWorld);
      b.fromBufferAttribute(pos, t * 3 + 1).applyMatrix4(o.mesh.matrixWorld);
      c.fromBufferAttribute(pos, t * 3 + 2).applyMatrix4(o.mesh.matrixWorld);
      n.subVectors(b, a).cross(c.clone().sub(a));
      if (n.lengthSq() < 1e-12) continue;
      n.normalize();
      // Nach unten zeigend und flacher als die Grenze; nicht auf dem Bett.
      if (-n.z >= grenze && Math.min(a.z, b.z, c.z) > boden && this.malDaten[t] !== 2) {
        if (this.malDaten[t] !== 1) anzahl++;
        this.malDaten[t] = 1;
      }
    }
    this.aktualisiereMalFarben(0, pos.count / 3);
    return anzahl;
  }

  /** Ersetzt die Geometrie eines Modells (z. B. nach dem Unterteilen); Lage und Teile bleiben. */
  ersetzeGeometrie(id: number, positionen: Float32Array): void {
    const o = this.modelle.get(id);
    if (!o) return;
    const g = new THREE.BufferGeometry();
    g.setAttribute("position", new THREE.BufferAttribute(positionen, 3));
    g.translate(0, 0, -o.hz);
    g.computeVertexNormals();
    g.computeBoundingBox();
    o.mesh.geometry.dispose();
    o.mesh.geometry = g;
    this.schwerpunkte.delete(id);
    this.render();
  }

  /** Zeigt einen Höhenbereich (von–bis über dem Bett) um das Modell `id` (null = ausblenden). */
  zeigeBereich(id: number | null, von = 0, bis = 0): void {
    const u = id === null ? null : this.umriss(id);
    if (!u || bis <= von) {
      this.bereichKasten.visible = false;
      this.render();
      return;
    }
    const rand = 4;
    this.bereichKasten.scale.set(u.max.x - u.min.x + 2 * rand, u.max.y - u.min.y + 2 * rand, bis - von);
    this.bereichKasten.position.set((u.min.x + u.max.x) / 2, (u.min.y + u.max.y) / 2, (von + bis) / 2);
    this.bereichKasten.visible = this.modus === "vorbereiten";
    this.render();
  }

  /** Zeigt die Schnittebene in Höhe `z` um das Modell `id` (null = ausblenden). */
  zeigeSchnitt(id: number | null, z = 0): void {
    const u = id === null ? null : this.umriss(id);
    if (!u) {
      this.schnittEbene.visible = false;
      this.render();
      return;
    }
    const rand = 8;
    this.schnittEbene.scale.set(u.max.x - u.min.x + 2 * rand, u.max.y - u.min.y + 2 * rand, 1);
    this.schnittEbene.position.set((u.min.x + u.max.x) / 2, (u.min.y + u.max.y) / 2, z);
    this.schnittEbene.visible = this.modus === "vorbereiten";
    this.render();
  }

  setzeWerkzeug(w: Werkzeug): void {
    this.werkzeug = w;
    this.flaechenMarke.visible = false;
    this.aktualisiereGizmo();
    this.canvas.style.cursor = w === "flaeche" || w === "schneiden" || w === "stuetzen" || w === "naht" ? "crosshair" : "grab";
    if (w !== "schneiden") this.schnittEbene.visible = false;
    this.render();
  }

  private aktualisiereGizmo(): void {
    const o = this.ausgewaehlt === null ? undefined : this.modelle.get(this.ausgewaehlt);
    const w = this.werkzeug;
    if (!o || this.modus !== "vorbereiten" || (w !== "verschieben" && w !== "drehen" && w !== "skalieren")) {
      this.gizmo.detach();
      return;
    }
    const t = this.ausgewaehltTeil === null ? undefined : this.teile.get(this.ausgewaehltTeil);
    this.gizmo.setMode(w === "verschieben" ? "translate" : w === "drehen" ? "rotate" : "scale");
    // Drehen um die Achsen des Druckers, Skalieren entlang der Achsen des Modells.
    this.gizmo.setSpace(w === "skalieren" ? "local" : "world");
    this.gizmo.showZ = w !== "verschieben" || !!t;
    this.gizmo.attach(t ? t.mesh : o.mesh);
  }

  /** Dreht das Modell so, dass die Fläche mit der Normalen `n` (Weltkoordinaten) unten liegt. */
  private legeAuf(id: number, n: THREE.Vector3): void {
    const o = this.modelle.get(id);
    if (!o) return;
    this.onLageStart(id);
    const dq = new THREE.Quaternion().setFromUnitVectors(n.clone().normalize(), new THREE.Vector3(0, 0, -1));
    o.mesh.quaternion.premultiply(dq).normalize();
    this.aufsBett(o);
    this.render();
    this.onLage(id, this.lageVon(o));
    this.onLageEnde(id);
  }

  /** Weltnormale und Eckpunkte des getroffenen Dreiecks. */
  private trefferFlaeche(e: PointerEvent): { id: number; n: THREE.Vector3; ecken: THREE.Vector3[] } | null {
    this.strahl(e);
    const hits = this.raycaster.intersectObjects([...this.modelle.values()].map((o) => o.mesh), false);
    const h = hits[0];
    if (!h?.face) return null;
    const mesh = h.object as THREE.Mesh;
    const pos = mesh.geometry.getAttribute("position");
    const ecken = [h.face.a, h.face.b, h.face.c].map((i) => new THREE.Vector3().fromBufferAttribute(pos, i).applyMatrix4(mesh.matrixWorld));
    const n = new THREE.Vector3().subVectors(ecken[1], ecken[0]).cross(new THREE.Vector3().subVectors(ecken[2], ecken[0])).normalize();
    return { id: mesh.userData.id as number, n, ecken };
  }

  /** Alle Dreiecke markieren, die mit dem getroffenen in einer Ebene liegen (zusammenhängende ebene Fläche). */
  private zeigeFlaeche(t: { id: number; n: THREE.Vector3; ecken: THREE.Vector3[] } | null): void {
    if (!t) {
      if (this.flaechenMarke.visible) {
        this.flaechenMarke.visible = false;
        this.render();
      }
      return;
    }
    const o = this.modelle.get(t.id)!;
    const pos = o.mesh.geometry.getAttribute("position");
    const d = t.n.dot(t.ecken[0]);
    const pts: number[] = [];
    const a = new THREE.Vector3(), b = new THREE.Vector3(), c = new THREE.Vector3();
    const n = new THREE.Vector3();
    for (let i = 0; i < pos.count; i += 3) {
      a.fromBufferAttribute(pos, i).applyMatrix4(o.mesh.matrixWorld);
      b.fromBufferAttribute(pos, i + 1).applyMatrix4(o.mesh.matrixWorld);
      c.fromBufferAttribute(pos, i + 2).applyMatrix4(o.mesh.matrixWorld);
      n.subVectors(b, a).cross(c.clone().sub(a));
      const len = n.length();
      if (!len) continue;
      n.divideScalar(len);
      if (n.dot(t.n) > 0.9995 && Math.abs(t.n.dot(a) - d) < 0.05) pts.push(a.x, a.y, a.z, b.x, b.y, b.z, c.x, c.y, c.z);
    }
    const g = new THREE.BufferGeometry();
    g.setAttribute("position", new THREE.Float32BufferAttribute(pts, 3));
    this.flaechenMarke.geometry.dispose();
    this.flaechenMarke.geometry = g;
    this.flaechenMarke.visible = true;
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
    const gewaehlt = (id === this.ausgewaehlt && this.ausgewaehltTeil === null) || this.mehr.has(id);
    const grau = dunkel ? "#9aa0a8" : "#b4b9c1";
    if (this.ungueltig.has(id)) mat.color.set("#d63a2f");
    else if (gewaehlt) mat.color.set("#69e84a");
    else if (id === this.ausgewaehlt) mat.color.set(new THREE.Color(grau).lerp(new THREE.Color("#69e84a"), 0.35));
    else mat.color.set(grau);
    mat.emissive.set(gewaehlt ? "#1d4a12" : "#000000");
    if (id === this.malId) {
      mat.color.set("#ffffff");
      mat.emissive.set("#000000");
    }
    // Ist ein Teil ausgewählt, wird das Objekt durchsichtig, damit innenliegende Teile zu sehen sind (wie in Orca).
    const durchsichtig = id === this.ausgewaehlt && this.ausgewaehltTeil !== null;
    mat.transparent = durchsichtig;
    mat.opacity = durchsichtig ? 0.3 : 1;
    mat.depthWrite = !durchsichtig;
    mat.needsUpdate = true;
    for (const [uid, t] of this.teile) {
      if (t.obj !== id) continue;
      const tm = t.mesh.material as THREE.MeshStandardMaterial;
      const sel = uid === this.ausgewaehltTeil;
      tm.color.set(t.typ === "normal_part" ? (sel ? "#69e84a" : mat.color) : TEIL_FARBEN[t.typ]);
      tm.emissive.set(sel ? "#2a6a1a" : "#000000");
      if (t.typ !== "normal_part") tm.opacity = sel ? 0.62 : 0.38;
    }
  }

  // ------------------------------------------------------------ Maus

  private strahl(e: PointerEvent): void {
    const r = this.canvas.getBoundingClientRect();
    const p = new THREE.Vector2(((e.clientX - r.left) / r.width) * 2 - 1, -((e.clientY - r.top) / r.height) * 2 + 1);
    this.raycaster.setFromCamera(p, this.camera);
  }

  private trefferModell(e: PointerEvent): number | null {
    return this.treffer(e)?.id ?? null;
  }

  /** Zeigt nur diese Objekte (z. B. die der aktiven Platte); null = alle. */
  setzeSichtbar(ids: Set<number> | null): void {
    this.sichtbar = ids;
    for (const [id, o] of this.modelle) o.mesh.visible = this.modus === "vorbereiten" && (!ids || ids.has(id));
    this.render();
  }

  /** Getroffenes Objekt und ggf. Teil. Teile haben Vorrang, auch wenn sie im Objekt liegen. */
  private treffer(e: PointerEvent): { id: number; teil: number | null } | null {
    this.strahl(e);
    const hits = this.raycaster.intersectObjects([...this.modelle.values()].filter((o) => o.mesh.visible).map((o) => o.mesh), true);
    if (!hits.length) return null;
    const t = hits.find((h) => h.object.userData.teil !== undefined && h.object.visible);
    const h = t ?? hits[0];
    return { id: h.object.userData.id as number, teil: (h.object.userData.teil as number | undefined) ?? null };
  }

  private ebenenPunkt(e: PointerEvent): THREE.Vector3 | null {
    this.strahl(e);
    const p = new THREE.Vector3();
    return this.raycaster.ray.intersectPlane(this.ebene, p);
  }

  private druck(e: PointerEvent): void {
    this.druckPunkt = { x: e.clientX, y: e.clientY };
    if (this.modus !== "vorbereiten" || e.button !== 0) return;
    // Ein Griff wurde getroffen: Das übernimmt TransformControls.
    if (this.gizmo.object && this.gizmo.axis !== null) return;
    if ((this.werkzeug === "stuetzen" || this.werkzeug === "naht") && (e.button === 0 || e.button === 2)) {
      this.strahl(e);
      const mo = this.malId === null ? undefined : this.modelle.get(this.malId);
      if (mo && this.raycaster.intersectObject(mo.mesh, false).length) {
        this.onMalStart();
        this.male(e);
        this.malt = true;
        this.controls.enabled = false;
        this.canvas.setPointerCapture(e.pointerId);
        this.druckPunkt = null;
        return;
      }
    }
    if (this.werkzeug === "schneiden") {
      this.strahl(e);
      const o = this.ausgewaehlt === null ? undefined : this.modelle.get(this.ausgewaehlt);
      const hit = o && this.raycaster.intersectObject(o.mesh, false)[0];
      if (hit) {
        this.onSchnittHoehe(Math.round(hit.point.z * 10) / 10);
        this.druckPunkt = null;
        return;
      }
    }
    if (this.werkzeug === "flaeche") {
      const t = this.trefferFlaeche(e);
      if (t) {
        if (this.ausgewaehlt !== t.id) {
          this.waehle(t.id);
          this.onAuswahl(t.id, null);
        }
        this.legeAuf(t.id, t.n);
        this.zeigeFlaeche(null);
        this.druckPunkt = null;
      }
      return;
    }
    const tr = this.treffer(e);
    if (!tr) return;
    const id = tr.id;
    const start = this.ebenenPunkt(e);
    const o = this.modelle.get(id);
    if (!start || !o) return;
    // Umschalt/Strg/⌘: Objekt zur Auswahl hinzufügen oder entfernen.
    if (e.shiftKey || e.ctrlKey || e.metaKey) {
      this.onAuswahl(id, null, true);
      this.druckPunkt = null;
      return;
    }
    const inAuswahl = (this.ausgewaehlt === id && this.ausgewaehltTeil === tr.teil) || (this.mehr.has(id) && tr.teil === null);
    if (!inAuswahl) {
      this.waehle(id, tr.teil);
      this.onAuswahl(id, tr.teil);
    }
    // Teile werden mit den Griffen oder im Lagefenster bewegt; Ziehen verschiebt das Objekt (bei Mehrfachauswahl alle).
    const mit = [this.ausgewaehlt, ...this.mehr]
      .filter((x): x is number => x !== null && x !== id)
      .map((x) => this.modelle.get(x) && { id: x, x0: this.modelle.get(x)!.mesh.position.x, y0: this.modelle.get(x)!.mesh.position.y })
      .filter((x): x is { id: number; x0: number; y0: number } => !!x);
    this.controls.enabled = false;
    this.ziehen = { id, start, x0: o.mesh.position.x, y0: o.mesh.position.y, bewegt: false, mit };
    this.canvas.setPointerCapture(e.pointerId);
  }

  private bewegen(e: PointerEvent): void {
    if (this.malt) {
      this.male(e);
      return;
    }
    if (!this.ziehen) {
      if (this.modus !== "vorbereiten" || e.buttons) return;
      if (this.werkzeug === "flaeche") return this.zeigeFlaeche(this.trefferFlaeche(e));
      if (this.gizmo.dragging || (this.gizmo.object && this.gizmo.axis !== null)) return;
      this.canvas.style.cursor = this.trefferModell(e) !== null ? "move" : "grab";
      return;
    }
    const p = this.ebenenPunkt(e);
    if (!p) return;
    const z = this.ziehen;
    const o = this.modelle.get(z.id);
    if (!o) return;
    if (!z.bewegt) this.onLageStart(z.id);
    z.bewegt = true;
    const dx = Math.round((p.x - z.start.x) * 10) / 10;
    const dy = Math.round((p.y - z.start.y) * 10) / 10;
    for (const m of [{ id: z.id, x0: z.x0, y0: z.y0 }, ...z.mit]) {
      const mo = this.modelle.get(m.id);
      if (!mo) continue;
      mo.mesh.position.x = Math.round((m.x0 + dx) * 10) / 10;
      mo.mesh.position.y = Math.round((m.y0 + dy) * 10) / 10;
      mo.mesh.updateMatrixWorld(true);
      this.onLage(m.id, this.lageVon(mo));
    }
    this.render();
  }

  private loslassen(e: PointerEvent): void {
    if (this.malt) {
      this.malt = false;
      this.controls.enabled = true;
      this.onMalEnde();
      this.druckPunkt = null;
      return;
    }
    const kurz = this.druckPunkt && Math.hypot(e.clientX - this.druckPunkt.x, e.clientY - this.druckPunkt.y) < 4;
    if (this.ziehen) {
      const z = this.ziehen;
      this.ziehen = null;
      this.controls.enabled = true;
      if (z.bewegt) this.onLageEnde(z.id);
    } else if (kurz && this.modus === "vorbereiten" && e.button === 0 && this.ausgewaehlt !== null && !this.gizmo.dragging && this.werkzeug !== "flaeche") {
      // Klick ins Leere hebt die Auswahl auf.
      this.waehle(null);
      this.onAuswahl(null, null);
    }
    this.druckPunkt = null;
  }

  // ------------------------------------------------------------ Modus & Vorschau

  setzeModus(m: "vorbereiten" | "vorschau"): void {
    this.modus = m;
    // In der Vorschau zählen nur die Bahnen; Modelle ausblenden.
    for (const [id, o] of this.modelle) o.mesh.visible = m === "vorbereiten" && (!this.sichtbar || this.sichtbar.has(id));
    this.vorschauGruppe.visible = m === "vorschau";
    this.flaechenMarke.visible = false;
    if (m !== "vorbereiten") this.schnittEbene.visible = this.bereichKasten.visible = false;
    this.aktualisiereGizmo();
    this.canvas.style.cursor = "grab";
    this.render();
  }

  /** Liest das Binärformat NXG2 aus dem Rust-Teil. Gibt die Schichten zurück. */
  setzeVorschau(puffer: ArrayBuffer): Schicht[] {
    const dv = new DataView(puffer);
    const magic = String.fromCharCode(dv.getUint8(0), dv.getUint8(1), dv.getUint8(2), dv.getUint8(3));
    if (magic !== "NXG2") throw new Error("Unbekanntes Vorschauformat");
    const nl = dv.getUint32(4, true);
    const ns = dv.getUint32(8, true);
    const nt = dv.getUint32(12, true);
    let o = 16;
    const schichten: Schicht[] = [];
    for (let i = 0; i < nl; i++, o += 20) {
      schichten.push({
        z: dv.getFloat32(o, true),
        first: dv.getUint32(o + 4, true),
        count: dv.getUint32(o + 8, true),
        tfirst: dv.getUint32(o + 12, true),
        tcount: dv.getUint32(o + 16, true),
      });
    }
    const pos = new Float32Array(puffer.slice(o, o + ns * 24));
    o += ns * 24;
    const typen = new Uint8Array(puffer.slice(o, o + ns));
    o = Math.ceil((o + ns) / 4) * 4;
    const f32 = () => {
      const a = new Float32Array(puffer.slice(o, o + ns * 4));
      o += ns * 4;
      return a;
    };
    const speed = f32(), width = f32(), height = f32(), flow = f32(), temp = f32();
    const fan = new Uint8Array(puffer.slice(o, o + ns));
    o = Math.ceil((o + ns) / 4) * 4;
    const travel = new Float32Array(puffer.slice(o, o + nt * 24));
    this.daten = { pos, typen, speed, width, height, flow, temp, fan, travel };
    this.schichtenDaten = schichten;
    this.ausgeblendet.clear();
    this.baueBahnen();
    this.bereich = { von: 0, bis: Math.max(0, schichten.length - 1), anteil: 1 };
    this.aktualisiereBereich();
    return schichten;
  }

  private baueBahnen(): void {
    this.entferneBahnen();
    const d = this.daten;
    if (!d) return;
    const ns = d.typen.length;
    const box = new THREE.BoxGeometry(1, 1, 1);
    const g = new THREE.InstancedBufferGeometry();
    g.index = box.index;
    g.setAttribute("position", box.getAttribute("position"));
    g.setAttribute("normal", box.getAttribute("normal"));
    const a = new Float32Array(ns * 3), b = new Float32Array(ns * 3), wh = new Float32Array(ns * 2), typ = new Float32Array(ns);
    for (let i = 0; i < ns; i++) {
      a.set(d.pos.subarray(i * 6, i * 6 + 3), i * 3);
      b.set(d.pos.subarray(i * 6 + 3, i * 6 + 6), i * 3);
      wh[i * 2] = d.width[i] > 0 ? d.width[i] : 0.4;
      wh[i * 2 + 1] = d.height[i] > 0 ? d.height[i] : 0.2;
      typ[i] = d.typen[i];
    }
    g.setAttribute("iA", new THREE.InstancedBufferAttribute(a, 3));
    g.setAttribute("iB", new THREE.InstancedBufferAttribute(b, 3));
    g.setAttribute("iWH", new THREE.InstancedBufferAttribute(wh, 2));
    g.setAttribute("iTyp", new THREE.InstancedBufferAttribute(typ, 1));
    g.setAttribute("iFarbe", new THREE.InstancedBufferAttribute(new Float32Array(ns * 3), 3));
    g.instanceCount = ns;
    this.bahnMat = new THREE.ShaderMaterial({
      vertexShader: BAHN_VS,
      fragmentShader: BAHN_FS,
      uniforms: { uVersteckt: { value: new Array(16).fill(0) }, uZmin: { value: -1 } },
    });
    this.bahnGeo = g;
    this.bahnen = new THREE.Mesh(g, this.bahnMat);
    this.bahnen.frustumCulled = false;
    this.vorschauGruppe.add(this.bahnen);
    this.faerbeBahnen();
    // Leerfahrten als dünne Linien
    const tg = new THREE.BufferGeometry();
    tg.setAttribute("position", new THREE.BufferAttribute(d.travel, 3));
    this.leerfahrten = new THREE.LineSegments(tg, new THREE.LineBasicMaterial({ color: "#3b6fd6", transparent: true, opacity: 0.55 }));
    this.leerfahrten.frustumCulled = false;
    this.leerfahrten.visible = this.zeigeTravel;
    this.vorschauGruppe.add(this.leerfahrten);
  }

  private entferneBahnen(): void {
    if (this.bahnen) {
      this.vorschauGruppe.remove(this.bahnen);
      this.bahnGeo?.dispose();
      this.bahnMat?.dispose();
      this.bahnen = null;
      this.bahnGeo = null;
      this.bahnMat = null;
    }
    if (this.leerfahrten) {
      this.vorschauGruppe.remove(this.leerfahrten);
      this.leerfahrten.geometry.dispose();
      this.leerfahrten = null;
    }
  }

  /** Werte des aktuellen Schemas je Bahn (null beim Linientyp). */
  private werte(schema: Farbschema): Float32Array | Uint8Array | null {
    const d = this.daten;
    if (!d) return null;
    switch (schema) {
      case "speed": return d.speed;
      case "flow": return d.flow;
      case "width": return d.width;
      case "height": return d.height;
      case "fan": return d.fan;
      case "temp": return d.temp;
      case "schicht": {
        // Geschätzte Schichtzeit (Summe Länge/Geschwindigkeit) für alle Bahnen der Schicht.
        const r = new Float32Array(d.typen.length);
        for (const l of this.schichtenDaten) {
          let t = 0;
          for (let i = l.first; i < l.first + l.count; i++) t += this.laenge(i) / Math.max(d.speed[i], 1);
          r.fill(t, l.first, l.first + l.count);
        }
        return r;
      }
      default: return null;
    }
  }

  private laenge(i: number): number {
    const p = this.daten!.pos;
    const o = i * 6;
    return Math.hypot(p[o + 3] - p[o], p[o + 4] - p[o + 1], p[o + 5] - p[o + 2]);
  }

  /** Bereich der Werte für Farbverlauf und Legende: 2.–98. Perzentil der sichtbaren Bahnen
   *  (nach Länge gewichtet), damit einzelne Ausreißer wie Spüllinien den Verlauf nicht flach machen. */
  private spanne(w: Float32Array | Uint8Array): [number, number] {
    const typen = this.daten!.typen;
    const werte: [number, number][] = [];
    let summe = 0;
    for (let i = 0; i < w.length; i++) {
      if (this.ausgeblendet.has(typen[i]) || typen[i] === 12 || typen[i] === 14) continue;
      const v = w[i];
      if (!(v > 0) && this.schema !== "fan") continue;
      const l = this.laenge(i);
      werte.push([v, l]);
      summe += l;
    }
    if (!werte.length) return [0, 0];
    werte.sort((a, b) => a[0] - b[0]);
    const bei = (q: number) => {
      let acc = 0;
      for (const [v, l] of werte) {
        acc += l;
        if (acc >= q * summe) return v;
      }
      return werte[werte.length - 1][0];
    };
    return [bei(0.02), bei(0.98)];
  }

  private faerbeBahnen(): void {
    const d = this.daten;
    const g = this.bahnGeo;
    if (!d || !g) return;
    const attr = g.getAttribute("iFarbe") as THREE.InstancedBufferAttribute;
    const f = attr.array as Float32Array;
    const ns = d.typen.length;
    const w = this.werte(this.schema);
    if (!w) {
      const palette = TYP_FARBEN.map((c) => new THREE.Color(c));
      for (let i = 0; i < ns; i++) {
        const c = palette[d.typen[i]] ?? palette[0];
        f[i * 3] = c.r;
        f[i * 3 + 1] = c.g;
        f[i * 3 + 2] = c.b;
      }
    } else {
      const [min, max] = this.spanne(w);
      const stufen = VERLAUF.map((c) => new THREE.Color(c));
      const c = new THREE.Color();
      for (let i = 0; i < ns; i++) {
        const t = max > min ? Math.min(1, Math.max(0, (w[i] - min) / (max - min))) : 0.5;
        const x = t * (stufen.length - 1);
        const k = Math.min(stufen.length - 2, Math.floor(x));
        c.copy(stufen[k]).lerp(stufen[k + 1], x - k);
        f[i * 3] = c.r;
        f[i * 3 + 1] = c.g;
        f[i * 3 + 2] = c.b;
      }
    }
    attr.needsUpdate = true;
    this.render();
  }

  setzeFarbschema(s: Farbschema): void {
    this.schema = s;
    this.faerbeBahnen();
  }

  /** Daten für die Legende: Wertebereich und Zeit/Länge je Linientyp. */
  legende(): Legende | null {
    const d = this.daten;
    if (!d) return null;
    const w = this.werte(this.schema);
    const [min, max] = w ? this.spanne(w) : [0, 0];
    const je = new Map<number, { zeit: number; laenge: number }>();
    for (let i = 0; i < d.typen.length; i++) {
      const l = this.laenge(i);
      const e = je.get(d.typen[i]) ?? { zeit: 0, laenge: 0 };
      e.laenge += l;
      e.zeit += l / Math.max(d.speed[i], 1);
      je.set(d.typen[i], e);
    }
    return {
      schema: this.schema,
      min,
      max,
      typen: [...je].sort((a, b) => a[0] - b[0]).map(([typ, e]) => ({ typ, ...e })),
    };
  }

  /** Zeigt Schichten `von`..`bis`; von der obersten nur den Anteil `anteil` (0–1). */
  zeigeBereich3(von: number, bis: number, anteil = 1): void {
    this.bereich = { von, bis, anteil };
    this.aktualisiereBereich();
  }

  /** Zeigt Schichten 0..schicht; von der obersten nur den Anteil `anteil` (0–1). */
  zeigeBis(schicht: number, anteil = 1): void {
    this.bereich = { ...this.bereich, bis: schicht, anteil };
    this.aktualisiereBereich();
  }

  private aktualisiereBereich(): void {
    if (!this.bahnGeo || !this.bahnMat || !this.schichtenDaten.length) return;
    const n = this.schichtenDaten.length;
    const bis = Math.max(0, Math.min(this.bereich.bis, n - 1));
    const von = Math.max(0, Math.min(this.bereich.von, bis));
    const l = this.schichtenDaten[bis];
    const ende = l.first + Math.round(l.count * Math.max(0, Math.min(1, this.bereich.anteil)));
    this.bahnGeo.instanceCount = ende;
    // Untere Grenze: alles unterhalb der Oberkante der Schicht „von“ ausblenden.
    this.bahnMat.uniforms.uZmin.value = von > 0 ? this.schichtenDaten[von].z : -1;
    if (this.leerfahrten) {
      const tl = this.schichtenDaten[bis];
      const tvon = this.schichtenDaten[von].tfirst;
      const tende = this.bereich.anteil >= 1 ? tl.tfirst + tl.tcount : tl.tfirst;
      this.leerfahrten.geometry.setDrawRange(tvon * 2, Math.max(0, tende - tvon) * 2);
    }
    // Düse am Ende der zuletzt gezeigten Bahn
    const d = this.daten;
    if (d && ende > 0) {
      const o = (ende - 1) * 6;
      this.kopf.position.set(d.pos[o + 3], d.pos[o + 4], d.pos[o + 5]);
      this.kopf.visible = this.bereich.anteil < 1;
    } else this.kopf.visible = false;
    this.render();
  }

  zeigeLeerfahrten(an: boolean): void {
    this.zeigeTravel = an;
    if (this.leerfahrten) this.leerfahrten.visible = an;
    this.render();
  }

  /** Blendet einen Linientyp aus oder ein. */
  schalteTyp(typ: number, sichtbar: boolean): void {
    if (sichtbar) this.ausgeblendet.delete(typ);
    else this.ausgeblendet.add(typ);
    if (this.bahnMat) {
      const v = this.bahnMat.uniforms.uVersteckt.value as number[];
      for (let i = 0; i < 16; i++) v[i] = this.ausgeblendet.has(i) ? 1 : 0;
    }
    // Der Farbverlauf richtet sich nach den sichtbaren Bahnen.
    if (this.schema !== "typ") this.faerbeBahnen();
    this.render();
  }

  vorhandeneTypen(): number[] {
    if (!this.daten) return [];
    const s = new Set<number>();
    for (const t of this.daten.typen) s.add(t);
    return [...s].sort((a, b) => a - b);
  }

  leereVorschau(): void {
    this.entferneBahnen();
    this.daten = null;
    this.kopf.visible = false;
    this.schichtenDaten = [];
    this.render();
  }
}
