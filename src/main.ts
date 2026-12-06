// Nexus Slicer – Oberfläche: Profile, Modelle auf der Platte, Slicen, Vorschau.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open, save } from "@tauri-apps/plugin-dialog";
import * as THREE from "three";
import { Kalibrierfenster, TestBlock } from "./kalibrieren";
import { Farbschema, Lage, SCHEMA_NAMEN, Schicht, TEIL_FARBEN, TYP_FARBEN, TYP_NAMEN, TeilLage, TeilTyp, VERLAUF, Viewer, Werkzeug, neueLage } from "./viewer";
import {
  Art, Basis, Einstellungsfenster, Katalog, KatalogEintrag, ObjektQuelle, ProfilQuelle, Profilstand, alsText, katalog, orcaText, passende, schema,
  verbindeZeilen, zeileHtml,
} from "./einstellungen";

// ------------------------------------------------------------------ Typen

interface EngineStatus {
  gefunden: boolean;
  pfad: string | null;
  meldung: string;
}

interface ProfilEintrag {
  name: string;
  pfad: string;
  basis: Basis | null;
  fehler: string | null;
}

interface ModellInfo {
  id: number;
  name: string;
  groesse: [number, number, number];
  dreiecke: number;
}

interface PlattenObjekt extends ModellInfo {
  lage: Lage;
  /** Eigene Orca-Einstellungen nur für dieses Objekt. */
  einstellungen: Record<string, unknown>;
  teile: Teil[];
  /** Höhenbereiche mit eigenen Einstellungen (mm über dem Objektboden). */
  bereiche: Bereich[];
  /** Variable Schichthöhe: Paare (z, Höhe) wie in Orca, oder null. */
  schichtprofil: number[] | null;
  /** Gemalte Stützen und Naht je Dreieck des Hauptnetzes (0 / 1 erzwingen / 2 blockieren). */
  stuetzen: Uint8Array | null;
  naht: Uint8Array | null;
  /** Nummer der Platte (0 = erste). */
  platte: number;
}

interface Bereich {
  uid: number;
  von: number;
  bis: number;
  einstellungen: Record<string, unknown>;
}

/** Modifier, negativer Körper, Stützen-Blocker/-Erzwinger oder weiteres Teil eines Objekts. */
interface Teil {
  /** Eindeutige Nummer in der Oberfläche. */
  uid: number;
  /** Netz im Rust-Teil. */
  id: number;
  name: string;
  typ: TeilTyp;
  groesse: [number, number, number];
  lage: TeilLage;
  einstellungen: Record<string, unknown>;
}

const TEIL_NAMEN: Record<TeilTyp, string> = {
  normal_part: "Teil",
  modifier_part: "Modifier",
  negative_part: "Negativer Körper",
  support_blocker: "Stützen-Blocker",
  support_enforcer: "Stützen-Erzwinger",
};
let naechsteTeilNr = 1;

interface GcodeInfo {
  druckzeit: string | null;
  druckzeit_s: number | null;
  filament_m: number | null;
  filament_g: number | null;
  schichten: number;
}

interface SliceAntwort {
  gcode: string;
  info: GcodeInfo;
  log: string;
}

interface Fortschritt {
  prozent: number;
  meldung: string;
  warnung: boolean;
}

// ------------------------------------------------------------------ Zustand

const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
const imTauri = "__TAURI_INTERNALS__" in window;

const viewer = new Viewer($<HTMLCanvasElement>("cv"));
let profile: ProfilEintrag[] = [];
let stand: Profilstand | null = null;
let fenster: Einstellungsfenster | null = null;
let kalibrierung: Kalibrierfenster | null = null;
let engine: EngineStatus | null = null;
let objekte: PlattenObjekt[] = [];
let auswahl: number | null = null;
let auswahlTeil: number | null = null;
let auswahlBereich: number | null = null;
/** Weitere ausgewählte Objekte (Mehrfachauswahl). */
let mehrAuswahl = new Set<number>();
let aktivePlatte = 0;
let plattenAnzahl = 1;
/** Objekte der aktiven Platte. */
const auf = () => objekte.filter((o) => o.platte === aktivePlatte);
let ergebnis: SliceAntwort | null = null;
let schichten: Schicht[] = [];
let beschaeftigt = false;
let modus: "vorbereiten" | "vorschau" = "vorbereiten";

const zahl = (v: number, stellen = 1) => v.toLocaleString("de-DE", { maximumFractionDigits: stellen, minimumFractionDigits: 0 });
/** Druckbett des aktiven Profils (bis Orca geantwortet hat: Standardwerte). */
const bettMass = () => (stand?.aktiv?.basisWerte ? stand.bett() : { w: 235, d: 235, h: 250, x0: 0, y0: 0 });

let statusTimer = 0;
/** Meldung über der Werkzeugleiste. Hinweise verschwinden nach einer Weile, Fehler bleiben bis zum Klick. */
function status(text: string, art: "fehler" | "info" = "fehler"): void {
  const s = $("status");
  s.textContent = text;
  s.className = art === "info" ? "info" : "";
  s.title = text ? "Klicken zum Schließen" : "";
  clearTimeout(statusTimer);
  // Laufende Vorgänge („… “) bleiben stehen, bis die nächste Meldung kommt.
  if (text && art === "info" && !text.trimEnd().endsWith("…")) statusTimer = window.setTimeout(() => (s.textContent = ""), 20000);
}
$("status").addEventListener("click", () => status(""));

function dauer(s: number): string {
  const h = Math.floor(s / 3600);
  const m = Math.round((s % 3600) / 60);
  return h ? `${h} h ${m} min` : `${m} min`;
}

// ------------------------------------------------------------------ Karten

for (const k of document.querySelectorAll<HTMLElement>(".card")) {
  const hd = k.querySelector<HTMLButtonElement>(".hd");
  hd?.addEventListener("click", () => {
    const offen = k.classList.toggle("open");
    hd.setAttribute("aria-expanded", String(offen));
  });
}

function oeffneKarte(id: string, offen = true): void {
  const k = $(id);
  k.classList.toggle("open", offen);
  k.querySelector(".hd")?.setAttribute("aria-expanded", String(offen));
}

const ICON_DRUCKER = `<svg viewBox="0 0 34 30" width="34" height="30" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"><rect x="5" y="2" width="24" height="26" rx="2.5"/><path d="M5 8h24M14 8v4h6V8M17 12v2M9 24h16M12 24v-3h10v3"/></svg>`;
const ICON_MODELL = `<svg viewBox="0 0 24 24" width="26" height="26" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"><path d="M12 3l8 4.6v8.8L12 21l-8-4.6V7.6z"/><path d="M4 7.6l8 4.6 8-4.6M12 12.2V21"/></svg>`;
const ICON_PLUS = `<svg viewBox="0 0 20 20" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M10 4v12M4 10h12"/></svg>`;

function kachel(html: string, gedrueckt: boolean, klick: (e: MouseEvent) => void, extraKlasse = ""): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = `tile ${extraKlasse}`.trim();
  b.setAttribute("aria-pressed", String(gedrueckt));
  b.innerHTML = html;
  b.addEventListener("click", klick);
  return b;
}

const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);

// ------------------------------------------------------------------ 1 Drucker, 2 Filament, 4 Druckeinstellungen

const ICON_ZAHNRAD = `<svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/></svg>`;
const ICON_SPULE = `<svg viewBox="0 0 24 24" width="26" height="26" fill="none" stroke="currentColor" stroke-width="1.6"><circle cx="10.5" cy="10" r="7"/><circle cx="10.5" cy="10" r="2.2"/><path d="M10.5 17h6.5a3 3 0 0 1 3 3v1"/></svg>`;
const ICON_REGLER = `<svg viewBox="0 0 24 24" width="26" height="26" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M4 7h8M16 7h4M4 12h3M11 12h9M4 17h10M18 17h2"/><circle cx="14" cy="7" r="2"/><circle cx="9" cy="12" r="2"/><circle cx="16" cy="17" r="2"/></svg>`;

/** Zahnrad-Knopf in einer Kachel, der das Einstellungsfenster öffnet. */
function zahnrad(art: Art, titel: string): HTMLButtonElement {
  const g = document.createElement("button");
  g.type = "button";
  g.className = "gear";
  g.title = titel;
  g.innerHTML = ICON_ZAHNRAD;
  g.addEventListener("click", (e) => {
    e.stopPropagation();
    fenster?.oeffne(art);
  });
  return g;
}

async function ladeProfile(waehlen?: string): Promise<void> {
  profile = await invoke<ProfilEintrag[]>("profile_liste");
  const gemerkt = waehlen ?? localStorage.getItem("nexus.profil");
  const p = profile.find((x) => x.pfad === gemerkt && !x.fehler) ?? profile.find((x) => !x.fehler);
  zeigeProfile();
  if (p) await waehleProfil(p.pfad);
}

async function waehleProfil(pfad: string): Promise<void> {
  if (!stand) return;
  await stand.speichern();
  localStorage.setItem("nexus.profil", pfad);
  try {
    await stand.lade(pfad);
  } catch (e) {
    status(`Profil konnte nicht geladen werden: ${e}`);
  }
}

function zeigeProfile(): void {
  const box = $("profile");
  box.replaceChildren();
  const aktiv = stand?.aktiv?.pfad;
  for (const p of profile) {
    const istAktiv = p.pfad === aktiv;
    let klein = p.fehler ? "Fehler" : "";
    if (istAktiv && stand?.aktiv?.basisWerte) {
      const b = bettMass();
      klein = `${zahl(b.w, 0)}×${zahl(b.d, 0)}`;
    }
    const t = kachel(`${ICON_DRUCKER}<b>${esc(p.name)}</b><small>${klein}</small>`, istAktiv, () => {
      if (!istAktiv && !p.fehler) waehleProfil(p.pfad);
    }, p.fehler ? "bad" : "");
    t.title = p.fehler ?? p.basis?.maschine ?? "";
    if (istAktiv) t.append(zahnrad("maschine", "Druckereinstellungen"));
    box.append(t);
  }
  box.append(kachel(`${ICON_PLUS}<b>Drucker hinzufügen …</b>`, false, () => druckerWahl.oeffne(), "add"));
  box.append(kachel(`${ICON_PLUS}<b>Profil importieren …</b>`, false, importiereProfil, "add"));
  const a = stand?.aktiv;
  $("k1t").textContent = a ? a.name : "Drucker";
  $("k1").classList.toggle("done", !!a?.basisWerte);
}

async function importiereProfil(): Promise<void> {
  const datei = await open({ multiple: false, filters: [{ name: "Nexus-Profil", extensions: ["toml"] }] });
  if (!datei || Array.isArray(datei)) return;
  try {
    const ziel = await invoke<string>("profil_importieren", { pfad: datei });
    await ladeProfile(ziel);
    status("");
  } catch (e) {
    status(`Profil konnte nicht importiert werden: ${e}`);
  }
}

let filterFilament = "";

async function zeigeFilament(): Promise<void> {
  const a = stand?.aktiv;
  const box = $("filamente");
  box.replaceChildren();
  $("k2ft").textContent = a ? a.basis.filament.replace(/ @.*$/, "") : "Filament";
  $("k2f").classList.toggle("done", !!a?.basisWerte);
  if (!a) return;
  const k = await katalog();
  const liste = passende(k, k.filamente, a.basis.maschine);
  const q = filterFilament.toLowerCase();
  const treffer = liste.filter((f) => f.name !== a.basis.filament && (!q || f.name.toLowerCase().includes(q) || (f.typ ?? "").toLowerCase().includes(q)));
  const aktuell = liste.find((f) => f.name === a.basis.filament) ?? { name: a.basis.filament, hersteller: "", drucker: [] };
  const zeig = (f: KatalogEintrag, aktiv: boolean) => {
    const t = kachel(`${ICON_SPULE}<b>${esc(f.name.replace(/ @.*$/, ""))}</b><small>${esc(f.typ ?? "")}</small>`, aktiv, () => {
      if (!aktiv) stand?.setzeBasis("filament", f.name);
    });
    t.title = f.name;
    if (aktiv) {
      const n = stand?.anzahlAenderungen("filament") ?? 0;
      if (n) t.classList.add("chg");
      t.append(zahnrad("filament", "Filamenteinstellungen"));
    }
    box.append(t);
  };
  zeig(aktuell, true);
  const max = q ? 40 : 6;
  treffer.slice(0, max).forEach((f) => zeig(f, false));
  const mehr = document.createElement("div");
  mehr.className = "hint";
  mehr.textContent = treffer.length > max ? `${treffer.length - max} weitere – Suche eingrenzen` : treffer.length ? "" : q ? "Kein passendes Filament gefunden." : "";
  box.append(mehr);
}

$<HTMLInputElement>("filamentSuche").addEventListener("input", (e) => {
  filterFilament = (e.target as HTMLInputElement).value.trim();
  zeigeFilament();
});

async function zeigeProzess(): Promise<void> {
  const a = stand?.aktiv;
  const box = $("prozesse");
  box.replaceChildren();
  if (!a) return;
  const k = await katalog();
  const liste = passende(k, k.prozesse, a.basis.maschine)
    .filter((p) => p.name === a.basis.prozess || p.drucker.length || !k.prozesse.some((x) => x.drucker.length))
    .sort((x, y) => (parseFloat(x.schicht ?? "0") - parseFloat(y.schicht ?? "0")) || x.name.localeCompare(y.name));
  if (!liste.some((p) => p.name === a.basis.prozess)) liste.unshift({ name: a.basis.prozess, hersteller: "", drucker: [] });
  for (const p of liste) {
    const aktiv = p.name === a.basis.prozess;
    const t = kachel(`${ICON_REGLER}<b>${esc(p.name.replace(/ @.*$/, ""))}</b>`, aktiv, () => {
      if (!aktiv) stand?.setzeBasis("prozess", p.name);
    });
    t.title = p.name;
    if (aktiv && (stand?.anzahlAenderungen("prozess") ?? 0) > 0) t.classList.add("chg");
    box.append(t);
  }
  $("k3").classList.toggle("done", !!a.basisWerte);
  zeigeWerte();
}

/** Wichtigste Werte als Kacheln zum direkten Bearbeiten („Einfach“); alles Weitere unter „Experte“. */
const EINFACH_PROZESS = [
  "layer_height", "wall_loops", "top_shell_layers", "bottom_shell_layers",
  "sparse_infill_density", "sparse_infill_pattern", "enable_support", "support_type",
  "brim_type", "seam_position", "ironing_type",
];
const KURZ: Record<string, string> = {
  wall_loops: "Wände", top_shell_layers: "Schichten oben", bottom_shell_layers: "Schichten unten",
  sparse_infill_density: "Infill", sparse_infill_pattern: "Füllmuster", enable_support: "Stützen", support_type: "Stützenart",
  brim_type: "Rand (Brim)", seam_position: "Naht", ironing_type: "Bügeln",
  nozzle_temperature: "Düse", nozzle_temperature_initial_layer: "Düse 1. Schicht", filament_flow_ratio: "Fluss",
  filament_max_volumetric_speed: "Max. Volumenstrom",
};
const EINFACH_FILAMENT = ["nozzle_temperature", "nozzle_temperature_initial_layer", "filament_flow_ratio", "filament_max_volumetric_speed"];

function zeigeWertKacheln(boxId: string, keys: string[], art: Art): void {
  const box = $(boxId);
  if (!stand?.aktiv?.basisWerte) {
    box.innerHTML = `<p class="empty">Werte werden geladen …</p>`;
    return;
  }
  const s = stand.schema;
  const q = new ProfilQuelle(stand, art);
  box.innerHTML = keys
    .filter((k) => s.optionen[k])
    .filter((k) => k !== "support_type" || alsText(stand!.wert("enable_support")) === "1")
    .map((k) => zeileHtml(s, q, k, KURZ[k]).replace('class="r', 'class="r wk'))
    .join("");
  // Kurze Beschriftungen in den Kacheln, ausführlicher Text bleibt im Tooltip.
  verbindeZeilen(box, s, q, undefined, () => zeigeWerte());
}

function zeigeWerte(): void {
  zeigeWertKacheln("werte", EINFACH_PROZESS, "prozess");
  zeigeWertKacheln("filamentWerte", EINFACH_FILAMENT, "filament");
  const n = stand?.aktiv?.basisWerte ? stand.anzahlAenderungen("prozess") : 0;
  $("werteHinweis").textContent = n ? `${n} eigene ${n === 1 ? "Änderung" : "Änderungen"} gegenüber „${stand!.aktiv!.basis.prozess}“` : "";
}

$("filamentExperte").addEventListener("click", () => {
  kalibrierung?.schliessen();
  fenster?.oeffne("filament");
});
$("alleEinstellungen").addEventListener("click", () => fenster?.oeffne("prozess"));
$("kalibrieren").addEventListener("click", () => {
  fenster?.schliessen();
  kalibrierung?.oeffne();
});

/** Kalibrier-Testplatte: Blöcke 20 × 20 × 3 mm im 3×3-Raster (Index 0 vorne links) plus Punkt-Marker links von Block 0. */
async function legeTestplatteAn(bloecke: TestBlock[], titel: string): Promise<void> {
  if (beschaeftigt) return;
  if (bibOffen) schliesseBibliothek();
  merke();
  if (auf().length) neuePlatte();
  status(`${titel}: Testplatte wird angelegt …`, "info");
  const { w: bw, d: bd } = bettMass();
  const abstand = 28;
  const mitte = (i: number) => ({ x: bw / 2 + ((i % 3) - 1) * abstand, y: bd / 2 + (Math.floor(i / 3) - 1) * abstand });
  const lege = async (art: string, groesse: number, name: string, hoehe: number, x: number, y: number, einstellungen: Record<string, unknown>) => {
    const info = await invoke<ModellInfo>("grundkoerper", { art, groesse, name });
    await setzeAufPlatte(info);
    const o = objekte[objekte.length - 1];
    o.lage.s = [1, 1, hoehe / groesse];
    o.lage = viewer.setzeLage(o.id, o.lage) ?? o.lage;
    o.einstellungen = einstellungen;
    setzeXY(o, x, y);
  };
  try {
    for (const [i, b] of bloecke.entries()) {
      const m = mitte(i);
      await lege("wuerfel", 20, b.name, 3, m.x, m.y, b.einstellungen);
    }
    const m0 = mitte(0);
    await lege("zylinder", 5, "Markierung", 2, m0.x - 15, m0.y, {});
    waehle(null);
    nachAenderung();
    status(`${titel}: Testplatte angelegt. Jetzt „Platte slicen“ und drucken.`, "info");
  } catch (e) {
    status(`Testplatte konnte nicht angelegt werden: ${e}`);
  }
}

// ------------------------------------------------------------------ Drucker hinzufügen (Katalog)

class DruckerWahl {
  private el = document.createElement("div");
  private q = "";
  constructor() {
    this.el.className = "fpan card";
    this.el.hidden = true;
    document.body.append(this.el);
  }
  async oeffne(): Promise<void> {
    fenster?.schliessen();
    this.q = "";
    this.el.hidden = false;
    await this.zeichne();
    this.el.querySelector<HTMLInputElement>(".fsuche")?.focus();
  }
  private async zeichne(): Promise<void> {
    const k: Katalog = await katalog();
    const q = this.q.toLowerCase();
    const treffer = k.drucker
      .map((d, i) => ({ d, i }))
      .filter(({ d }) => !q || `${d.hersteller} ${d.name}`.toLowerCase().includes(q))
      .sort((a, b) => a.d.hersteller.localeCompare(b.d.hersteller) || a.d.name.localeCompare(b.d.name));
    const gruppen = new Map<string, typeof treffer>();
    for (const t of treffer.slice(0, 300)) {
      const g = gruppen.get(t.d.hersteller) ?? [];
      g.push(t);
      gruppen.set(t.d.hersteller, g);
    }
    let html = `<div class="fph"><b>Drucker hinzufügen</b><button type="button" class="fpx" data-x aria-label="Schließen">✕</button></div>`;
    html += `<div class="ftool"><input type="search" class="fsuche" placeholder="Drucker suchen, z. B. A1 mini" value="${esc(this.q)}"></div>`;
    html += `<div class="fbody">`;
    if (!treffer.length) html += `<p class="empty">Kein Drucker gefunden.</p>`;
    for (const [h, liste] of gruppen) {
      html += `<fieldset class="grp"><legend>${esc(h === "BBL" ? "Bambu Lab" : h)}</legend>`;
      html += liste.map(({ d, i }) => `<button type="button" class="dw" data-i="${i}">${esc(d.name)}</button>`).join("");
      html += `</fieldset>`;
    }
    if (treffer.length > 300) html += `<p class="empty">${treffer.length - 300} weitere – Suche eingrenzen.</p>`;
    html += `</div><div class="fpf"><span class="fpn">${k.drucker.length} Drucker aus OrcaSlicer</span></div>`;
    this.el.innerHTML = html;
    this.el.querySelector("[data-x]")?.addEventListener("click", () => (this.el.hidden = true));
    const s = this.el.querySelector<HTMLInputElement>(".fsuche")!;
    s.addEventListener("input", async () => {
      this.q = s.value.trim();
      await this.zeichne();
      const n = this.el.querySelector<HTMLInputElement>(".fsuche")!;
      n.focus();
      n.setSelectionRange(n.value.length, n.value.length);
    });
    for (const b of this.el.querySelectorAll<HTMLButtonElement>(".dw")) b.addEventListener("click", () => this.anlegen(k, Number(b.dataset.i)));
  }
  private async anlegen(k: Katalog, i: number): Promise<void> {
    const d = k.drucker[i];
    const prozesse = passende(k, k.prozesse, d.name);
    const filamente = passende(k, k.filamente, d.name);
    const basis: Basis = {
      maschine: d.name,
      prozess: prozesse.find((p) => p.name === d.standard_prozess)?.name ?? prozesse[0]?.name ?? d.standard_prozess,
      filament: filamente.find((f) => f.name === d.standard_filament)?.name ?? filamente[0]?.name ?? d.standard_filament,
    };
    const name = `${d.modell || d.name.replace(/ \d\.\d+ nozzle$/, "")}${d.duese ? ` (${d.duese.replace(".", ",")} mm)` : ""}`;
    try {
      const pfad = await invoke<string>("profil_speichern", { pfad: null, name, basis, aenderungen: { maschine: {}, prozess: {}, filament: {} } });
      this.el.hidden = true;
      await ladeProfile(pfad);
    } catch (e) {
      status(`Drucker konnte nicht angelegt werden: ${e}`);
    }
  }
}
const druckerWahl = new DruckerWahl();

async function zeigeEngine(): Promise<void> {
  const box = $("engine");
  try {
    engine = await invoke<EngineStatus>("engine_status");
    box.className = `engine ${engine.gefunden ? "ok" : "fehlt"}`;
    box.querySelector("span")!.textContent = engine.gefunden ? "OrcaSlicer bereit" : "OrcaSlicer nicht gefunden";
    box.title = engine.gefunden ? engine.pfad ?? "" : engine.meldung;
  } catch {
    box.querySelector("span")!.textContent = "OrcaSlicer: Status unbekannt";
  }
}

// ------------------------------------------------------------------ 3 Modell

/** Werkzeuge am ausgewählten Objekt als Kacheln; sie lösen dieselben Knöpfe aus wie die Werkzeugleiste. */
const WERKZEUG_KACHELN: [string, string][] = [
  ["bMov", "Verschieben"], ["bRot", "Drehen"], ["bSkal", "Skalieren"], ["bFl", "Auf Fläche"],
  ["bCut", "Schneiden"], ["bVar", "Schichthöhe"], ["bMal", "Malen"], ["+teil", "Teil +"],
  ["+einst", "Einstellungen"], ["bDup", "Kopie"], ["bDel", "Entfernen"],
];
function werkzeugKacheln(o: PlattenObjekt): HTMLElement {
  const box = document.createElement("div");
  box.className = "wzk";
  box.setAttribute("role", "group");
  box.setAttribute("aria-label", `Werkzeuge für ${o.name}`);
  for (const [id, name] of WERKZEUG_KACHELN) {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "wz";
    b.dataset.q = id;
    const quelle = id.startsWith("+") ? null : document.getElementById(id);
    const icon = id === "+teil" ? ICON_PLUS : id === "+einst" ? ICON_ZAHNRAD : (quelle?.querySelector("svg")?.outerHTML ?? "");
    b.innerHTML = `${icon}<span>${name}</span>`;
    b.title = quelle?.title ?? name;
    if (quelle?.getAttribute("aria-pressed") === "true") b.setAttribute("aria-pressed", "true");
    if (quelle instanceof HTMLButtonElement && quelle.disabled) b.disabled = true;
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      if (id === "+teil") teilMenue.oeffne(o, b);
      else if (id === "+einst") oeffneObjektEinstellungen(o);
      else quelle?.click();
    });
    box.append(b);
  }
  return box;
}

// Zustand der Werkzeugleiste (gedrückt/gesperrt) auf die Kacheln spiegeln.
new MutationObserver(() => {
  for (const b of document.querySelectorAll<HTMLButtonElement>(".wz[data-q]")) {
    const q = document.getElementById(b.dataset.q!);
    if (!(q instanceof HTMLButtonElement)) continue;
    const an = q.getAttribute("aria-pressed") === "true";
    if (an !== (b.getAttribute("aria-pressed") === "true")) an ? b.setAttribute("aria-pressed", "true") : b.removeAttribute("aria-pressed");
    if (b.disabled !== q.disabled) b.disabled = q.disabled;
  }
}).observe(document.body, { subtree: true, attributes: true, attributeFilter: ["aria-pressed", "disabled"] });

function zeigeModelle(): void {
  const box = $("modelle");
  box.replaceChildren();
  const liste = auf();
  if (!liste.length) {
    const p = document.createElement("div");
    p.className = "empty";
    p.textContent = "Noch kein Modell auf der Platte.";
    box.append(p);
  }
  for (const o of liste) {
    const g = groesse(o);
    const n = Object.keys(o.einstellungen).length;
    const klein = `${zahl(g[0], 0)}×${zahl(g[1], 0)}×${zahl(g[2], 0)}`;
    const marke = n ? `<em class="obz" title="${n} eigene Einstellung${n === 1 ? "" : "en"}">${n}</em>` : "";
    const t = kachel(
      `${ICON_MODELL}<b>${esc(o.name)}</b>${marke}<small>${klein}</small>`,
      (o.id === auswahl && auswahlTeil === null && auswahlBereich === null) || mehrAuswahl.has(o.id),
      (e) => (e.shiftKey || e.metaKey || e.ctrlKey ? umschalteAuswahl(o.id) : waehle(o.id)),
      n ? "chg" : "",
    );
    if (o.id === auswahl) {
      const plus = knopf("gear", "Teil hinzufügen: Modifier, negativer Körper, Stützen-Blocker …", ICON_PLUS, (e) => {
        e.stopPropagation();
        teilMenue.oeffne(o, e.currentTarget as HTMLElement);
      });
      t.append(plus);
    }
    t.append(knopf("gear", "Einstellungen nur für dieses Objekt", ICON_ZAHNRAD, (e) => {
      e.stopPropagation();
      waehle(o.id);
      oeffneObjektEinstellungen(o);
    }));
    box.append(t);
    if (o.id === auswahl && auswahlTeil === null && auswahlBereich === null) box.append(werkzeugKacheln(o));
    // Teile, Bereiche und Bemalung nur am ausgewählten Objekt aufklappen (wie Orcas Objektliste).
    const offen = o.id === auswahl || mehrAuswahl.has(o.id);
    if (!offen) {
      const n = o.teile.length + o.bereiche.length;
      if (n) {
        const z = document.createElement("small");
        z.className = "tzahl";
        z.textContent = `+${n}`;
        z.title = `${n} Teile/Bereiche – Objekt auswählen zum Aufklappen`;
        t.querySelector("b")?.after(z);
      }
      continue;
    }
    for (const teil of o.teile) {
      const tn = Object.keys(teil.einstellungen).length;
      const tg = [0, 1, 2].map((i) => teil.groesse[i] * Math.abs(teil.lage.s[i]));
      const farbe = `<i class="tfarbe" style="background:${TEIL_FARBEN[teil.typ]}"></i>`;
      const tk = kachel(
        `${farbe}<b title="${esc(TEIL_NAMEN[teil.typ])}">${esc(teil.name)}</b>${tn ? `<em class="obz">${tn}</em>` : ""}<small>${zahl(tg[0], 0)}×${zahl(tg[1], 0)}×${zahl(tg[2], 0)}</small>`,
        o.id === auswahl && auswahlTeil === teil.uid,
        () => waehle(o.id, teil.uid),
        "teil" + (tn ? " chg" : ""),
      );
      if (teil.typ === "modifier_part" || teil.typ === "normal_part") {
        tk.append(knopf("gear", "Einstellungen für diesen Bereich", ICON_ZAHNRAD, (e) => {
          e.stopPropagation();
          waehle(o.id, teil.uid);
          oeffneTeilEinstellungen(o, teil);
        }));
      }
      box.append(tk);
    }
    for (const b of o.bereiche) {
      const bn = Object.keys(b.einstellungen).length;
      const bk = kachel(
        `<i class="tfarbe"></i><b>Höhenbereich ${zahl(b.von, 1)}–${zahl(b.bis, 1)} mm</b>${bn ? `<em class="obz">${bn}</em>` : ""}`,
        o.id === auswahl && auswahlBereich === b.uid,
        () => waehleBereich(o, b),
        "teil bereich" + (bn ? " chg" : ""),
      );
      bk.append(knopf("gear", "Einstellungen für diesen Höhenbereich", ICON_ZAHNRAD, (e) => {
        e.stopPropagation();
        waehleBereich(o, b);
        oeffneBereichEinstellungen(o, b);
      }));
      box.append(bk);
    }
    for (const [art, name] of [["stuetzen", "Gemalte Stützen"], ["naht", "Gemalte Naht"]] as const) {
      if (!o[art]?.some((v) => v)) continue;
      box.append(kachel(`<i class="tfarbe" style="background:#2f8be8"></i><b>${name}</b>`, false, () => {
        waehle(o.id);
        setzeWerkzeug(art);
      }, "teil"));
    }
    if (o.schichtprofil) {
      box.append(kachel(`<i class="tfarbe" style="background:#9a5cc4"></i><b>Variable Schichthöhe</b>`, false, () => {
        waehle(o.id);
        setzeWerkzeug("schichthoehe");
      }, "teil"));
    }
  }
  box.append(kachel(`${ICON_PLUS}<b>Modell hinzufügen …</b>`, false, waehleDateien, "add"));
  $("k2n").textContent = liste.length > 1 ? `${liste.length} Modelle` : "";
  $("k2t").textContent = liste.length === 1 ? liste[0].name : "Modell";
  $("k2").classList.toggle("done", liste.length > 0);
  $("leer").hidden = liste.length > 0;
  zeigePlatten();
}

function knopf(klasse: string, titel: string, icon: string, klick: (e: MouseEvent) => void): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = klasse;
  b.title = titel;
  b.innerHTML = icon;
  b.addEventListener("click", klick);
  return b;
}

/** Größe des Modells in mm entlang seiner eigenen Achsen (wie Orcas Feld „Größe“). */
function groesse(o: PlattenObjekt): [number, number, number] {
  return [0, 1, 2].map((i) => o.groesse[i] * Math.abs(o.lage.s[i])) as [number, number, number];
}

function oeffneObjektEinstellungen(o: PlattenObjekt): void {
  if (!stand || !fenster) return;
  let merkeTimer = 0;
  let gemerkt = false;
  fenster.oeffneQuelle(
    new ObjektQuelle(
      stand,
      () => o.name,
      () => o.einstellungen,
      (vorher) => {
        // Eine zusammenhängende Bearbeitung ergibt einen Schritt für „Rückgängig“.
        if (!gemerkt) {
          const jetzt = o.einstellungen;
          o.einstellungen = vorher;
          merke();
          o.einstellungen = jetzt;
          gemerkt = true;
        }
        clearTimeout(merkeTimer);
        merkeTimer = window.setTimeout(() => (gemerkt = false), 1500);
        zeigeModelle();
        verwerfeErgebnis();
      },
    ),
  );
}

function oeffneTeilEinstellungen(o: PlattenObjekt, t: Teil): void {
  if (!stand || !fenster) return;
  const st = stand;
  let gemerkt = false;
  let timer = 0;
  fenster.oeffneQuelle(
    new ObjektQuelle(
      st,
      () => `${t.name} (${o.name})`,
      () => t.einstellungen,
      (vorher) => {
        if (!gemerkt) {
          const jetzt = t.einstellungen;
          t.einstellungen = vorher;
          merke();
          t.einstellungen = jetzt;
          gemerkt = true;
        }
        clearTimeout(timer);
        timer = window.setTimeout(() => (gemerkt = false), 1500);
        zeigeModelle();
        verwerfeErgebnis();
      },
      (k) => (k in o.einstellungen ? o.einstellungen[k] : st.wert(k)),
      TEIL_NAMEN[t.typ],
    ),
  );
}

// ------------------------------------------------------------------ Teile

const ICON_KOERPER: Record<string, string> = {
  wuerfel: `<svg viewBox="0 0 20 20" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"><path d="M10 2.5 17 6v8l-7 3.5L3 14V6z"/><path d="M3 6l7 3.5L17 6M10 9.5v8"/></svg>`,
  zylinder: `<svg viewBox="0 0 20 20" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.5"><ellipse cx="10" cy="5" rx="6" ry="2.5"/><path d="M4 5v10c0 1.4 2.7 2.5 6 2.5s6-1.1 6-2.5V5"/></svg>`,
  kugel: `<svg viewBox="0 0 20 20" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.5"><circle cx="10" cy="10" r="7"/><ellipse cx="10" cy="10" rx="7" ry="2.6"/></svg>`,
  datei: `<svg viewBox="0 0 20 20" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"><path d="M5 2.5h6.5L15 6v11.5H5z"/><path d="M11.5 2.5V6H15"/></svg>`,
};

/** Kleines Menü wie Orcas Rechtsklick „Teil/Modifier/Negativen Körper hinzufügen“. */
class TeilMenue {
  private el = document.createElement("div");
  private objekt: PlattenObjekt | null = null;

  constructor() {
    this.el.className = "tmenu";
    this.el.hidden = true;
    this.el.setAttribute("role", "menu");
    document.body.append(this.el);
    document.addEventListener("click", (e) => {
      if (!this.el.hidden && !this.el.contains(e.target as Node)) this.schliessen();
    });
    window.addEventListener("keydown", (e) => {
      if (e.key === "Escape") this.schliessen();
    });
  }

  oeffne(o: PlattenObjekt, anker: HTMLElement): void {
    this.objekt = o;
    const typen: TeilTyp[] = ["modifier_part", "negative_part", "support_blocker", "support_enforcer", "normal_part"];
    const formen: [string, string][] = [["wuerfel", "Würfel"], ["zylinder", "Zylinder"], ["kugel", "Kugel"], ["datei", "Aus Datei …"]];
    this.el.innerHTML =
      `<div class="tmh">Zu „${esc(o.name)}“ hinzufügen</div>` +
      typen
        .map(
          (t) =>
            `<div class="tmr"><span><i class="tfarbe" style="background:${TEIL_FARBEN[t]}"></i>${TEIL_NAMEN[t]}</span>` +
            formen.map(([f, n]) => `<button type="button" data-t="${t}" data-f="${f}" title="${TEIL_NAMEN[t]}: ${n}">${ICON_KOERPER[f]}</button>`).join("") +
            `</div>`,
        )
        .join("") +
      `<div class="tmr"><span><i class="tfarbe" style="background:#4aa8e8"></i>Höhenbereich</span><button type="button" data-b="1" title="Höhenbereich mit eigenen Einstellungen">${ICON_PLUS}</button></div>` +
      `<div class="tmr"><span><i class="tfarbe" style="background:#9a5cc4"></i>Variable Schichthöhe</span><button type="button" data-v="1" title="Variable Schichthöhe bearbeiten">${ICON_PLUS}</button></div>`;
    for (const b of this.el.querySelectorAll<HTMLButtonElement>("button")) {
      b.addEventListener("click", () => {
        const obj = this.objekt;
        this.schliessen();
        if (!obj) return;
        if (b.dataset.b) fuegeBereichHinzu(obj);
        else if (b.dataset.v) {
          waehle(obj.id);
          setzeWerkzeug("schichthoehe");
        } else fuegeTeilHinzu(obj, b.dataset.t as TeilTyp, b.dataset.f!);
      });
    }
    const r = anker.getBoundingClientRect();
    this.el.style.left = `${Math.round(r.right + 8)}px`;
    this.el.style.top = `${Math.round(Math.max(8, Math.min(r.top - 10, window.innerHeight - 260)))}px`;
    this.el.hidden = false;
  }

  schliessen(): void {
    this.el.hidden = true;
    this.objekt = null;
  }
}
const teilMenue = new TeilMenue();

async function fuegeTeilHinzu(o: PlattenObjekt, typ: TeilTyp, form: string): Promise<void> {
  if (beschaeftigt) return;
  let info: ModellInfo;
  try {
    if (form === "datei") {
      const datei = await open({ multiple: false, filters: [{ name: "3D-Modelle", extensions: ["stl", "3mf", "STL", "3MF"] }] });
      if (!datei || Array.isArray(datei)) return;
      info = await invoke<ModellInfo>("modell_laden", { pfad: datei });
    } else {
      // Etwa halb so groß wie das Objekt, mindestens 5 mm (wie Orca: Form passend zum Objekt).
      const g = groesse(o);
      const mass = Math.max(5, Math.round(Math.min(...g) * 0.5));
      const name = { wuerfel: "Würfel", zylinder: "Zylinder", kugel: "Kugel" }[form] ?? form;
      info = await invoke<ModellInfo>("grundkoerper", { art: form, groesse: mass, name: `${TEIL_NAMEN[typ]} ${name}` });
    }
  } catch (e) {
    status(`Teil konnte nicht angelegt werden: ${e}`);
    return;
  }
  merke();
  const teil: Teil = {
    uid: naechsteTeilNr++,
    id: info.id,
    name: info.name,
    typ,
    groesse: info.groesse,
    // In der Mitte des Objekts; Stützen-Blocker/-Erzwinger und negative Körper unten am Objekt beginnen lassen.
    lage: { x: 0, y: 0, z: 0, q: [0, 0, 0, 1], s: [1, 1, 1] },
    einstellungen: {},
  };
  o.teile.push(teil);
  viewer.fuegeTeilHinzu(o.id, teil.uid, await geometrie(info.id), typ, teil.lage);
  o.lage = viewer.lage(o.id) ?? o.lage;
  waehle(o.id, teil.uid);
  if (!werkzeug) setzeWerkzeug("verschieben");
  nachAenderung();
}

async function waehleDateien(): Promise<void> {
  const dateien = await open({ multiple: true, filters: [{ name: "3D-Modelle", extensions: ["stl", "3mf", "STL", "3MF"] }] });
  if (!dateien) return;
  await ladeDateien(Array.isArray(dateien) ? dateien : [dateien]);
}

async function ladeDateien(pfade: string[]): Promise<void> {
  const modelle = pfade.filter((p) => /\.(stl|3mf)$/i.test(p));
  const profilDateien = pfade.filter((p) => /\.toml$/i.test(p));
  for (const p of profilDateien) {
    try {
      const ziel = await invoke<string>("profil_importieren", { pfad: p });
      await ladeProfile(ziel);
    } catch (e) {
      status(`Profil konnte nicht importiert werden: ${e}`);
    }
  }
  if (!modelle.length) {
    if (!profilDateien.length) status("Nur STL- und 3MF-Dateien können geladen werden.");
    return;
  }
  status(`Lade ${modelle.length === 1 ? "Modell" : `${modelle.length} Modelle`} …`, "info");
  merke();
  for (const pfad of modelle) {
    try {
      // Nexus-Projekte mit Lage, Teilen und Einstellungen übernehmen.
      if (/\.3mf$/i.test(pfad) && (await oeffneProjekt(pfad, false))) continue;
      // Projekte aus Bambu Studio / OrcaSlicer (z. B. MakerWorld) mit Teilen und Platten übernehmen.
      if (/\.3mf$/i.test(pfad) && (await importiereProjekt(pfad))) continue;
      const info = await invoke<ModellInfo>("modell_laden", { pfad });
      await setzeAufPlatte(info);
    } catch (e) {
      status(`${pfad.split(/[\\/]/).pop()}: ${e}`);
      return;
    }
  }
  status("");
  oeffneKarte("k2");
}

/** Geometrie je Modell (für Kopien und „Rückgängig“ nach dem Entfernen). */
const geometrien = new Map<number, Float32Array>();

async function geometrie(id: number): Promise<Float32Array> {
  let g = geometrien.get(id);
  if (!g) {
    g = new Float32Array(await invoke<ArrayBuffer>("modell_geometrie", { id }));
    geometrien.set(id, g);
  }
  return g;
}

async function setzeAufPlatte(info: ModellInfo, vorlage?: PlattenObjekt): Promise<void> {
  const daten = await geometrie(info.id);
  const lage: Lage = vorlage ? structuredClone(vorlage.lage) : neueLage();
  const teile: Teil[] = vorlage ? structuredClone(vorlage.teile).map((t) => ({ ...t, uid: naechsteTeilNr++ })) : [];
  const obj: PlattenObjekt = {
    ...info,
    lage,
    einstellungen: vorlage ? structuredClone(vorlage.einstellungen) : {},
    teile,
    bereiche: vorlage ? structuredClone(vorlage.bereiche).map((b) => ({ ...b, uid: naechsteTeilNr++ })) : [],
    schichtprofil: vorlage?.schichtprofil ? [...vorlage.schichtprofil] : null,
    stuetzen: vorlage?.stuetzen ? vorlage.stuetzen.slice() : null,
    naht: vorlage?.naht ? vorlage.naht.slice() : null,
    platte: aktivePlatte,
  };
  objekte.push(obj);
  viewer.fuegeModellHinzu(info.id, daten, lage);
  for (const t of teile) viewer.fuegeTeilHinzu(info.id, t.uid, await geometrie(t.id), t.typ, t.lage);
  obj.lage = viewer.lage(info.id) ?? lage;
  freiePosition(obj);
  waehle(info.id);
  nachAenderung();
}

/** Grundriss eines Modells relativ zu seiner Mitte (x, y): links, rechts, vorne, hinten. */
function grundriss(o: PlattenObjekt): { l: number; r: number; v: number; h: number } {
  const u = viewer.umriss(o.id);
  if (!u) return { l: o.groesse[0] / 2, r: o.groesse[0] / 2, v: o.groesse[1] / 2, h: o.groesse[1] / 2 };
  return { l: o.lage.x - u.min.x, r: u.max.x - o.lage.x, v: o.lage.y - u.min.y, h: u.max.y - o.lage.y };
}

function setzeXY(o: PlattenObjekt, x: number, y: number): void {
  o.lage.x = Math.round(x * 10) / 10;
  o.lage.y = Math.round(y * 10) / 10;
  o.lage = viewer.setzeLage(o.id, o.lage) ?? o.lage;
}

/** Sucht spiralförmig um die Bettmitte einen freien Platz (5 mm Abstand). */
function freiePosition(o: PlattenObjekt): void {
  const { w: bw, d: bd } = bettMass();
  const g = grundriss(o);
  const andere = auf().filter((x) => x !== o).map((q) => viewer.umriss(q.id));
  const abstand = 5;
  const frei = (cx: number, cy: number) =>
    cx - g.l >= 0 && cy - g.v >= 0 && cx + g.r <= bw && cy + g.h <= bd &&
    andere.every((u) => !u || cx + g.r + abstand <= u.min.x || cx - g.l - abstand >= u.max.x || cy + g.h + abstand <= u.min.y || cy - g.v - abstand >= u.max.y);
  for (let r = 0; r < Math.max(bw, bd); r += 5) {
    const n = Math.max(1, Math.round((2 * Math.PI * r) / 5));
    for (let i = 0; i < n; i++) {
      const a = (i / n) * 2 * Math.PI;
      const cx = bw / 2 + (g.l - g.r) / 2 + r * Math.cos(a);
      const cy = bd / 2 + (g.v - g.h) / 2 + r * Math.sin(a);
      if (frei(cx, cy)) return setzeXY(o, cx, cy);
    }
  }
  setzeXY(o, bw / 2, bd / 2);
}

/** Reihenweise anordnen und als Block auf dem Bett zentrieren. */
function anordnen(): void {
  const liste = auf();
  if (!liste.length) return;
  merke();
  const { w: bw, d: bd } = bettMass();
  const abstand = 5;
  const mass = new Map(liste.map((o) => [o, grundriss(o)]));
  const tiefe = (o: PlattenObjekt) => mass.get(o)!.v + mass.get(o)!.h;
  const breite = (o: PlattenObjekt) => mass.get(o)!.l + mass.get(o)!.r;
  const sortiert = [...liste].sort((a, b) => tiefe(b) - tiefe(a));
  const reihen: { teile: PlattenObjekt[]; breite: number; tiefe: number }[] = [];
  let reihe = { teile: [] as PlattenObjekt[], breite: 0, tiefe: 0 };
  for (const o of sortiert) {
    const w = breite(o);
    if (reihe.teile.length && reihe.breite + abstand + w > bw) {
      reihen.push(reihe);
      reihe = { teile: [], breite: 0, tiefe: 0 };
    }
    reihe.breite += (reihe.teile.length ? abstand : 0) + w;
    reihe.tiefe = Math.max(reihe.tiefe, tiefe(o));
    reihe.teile.push(o);
  }
  reihen.push(reihe);
  const gesamtTiefe = reihen.reduce((s, r) => s + r.tiefe, 0) + abstand * (reihen.length - 1);
  let y = bd / 2 + gesamtTiefe / 2;
  for (const r of reihen) {
    let x = bw / 2 - r.breite / 2;
    for (const o of r.teile) {
      const g = mass.get(o)!;
      setzeXY(o, x + g.l, y - r.tiefe / 2 + (g.v - g.h) / 2);
      x += breite(o) + abstand;
    }
    y -= r.tiefe + abstand;
  }
  nachAenderung();
}

/** Prüft, ob alle Modelle in den Bauraum passen; markiert Ausreißer rot. */
function pruefePlatte(): boolean {
  const { w: bw, d: bd, h } = bettMass();
  const schlecht = new Set<number>();
  for (const o of auf()) {
    const u = viewer.umriss(o.id);
    if (!u) continue;
    if (u.min.x < -0.01 || u.min.y < -0.01 || u.max.x > bw + 0.01 || u.max.y > bd + 0.01 || u.max.z > h + 0.01) schlecht.add(o.id);
  }
  viewer.markiereUngueltig(schlecht);
  const o = objekte.find((x) => x.id === auswahl);
  $("eWarn").textContent = o && schlecht.has(o.id) ? "außerhalb des Bauraums" : "";
  return schlecht.size === 0;
}

function waehle(id: number | null, teil: number | null = null, bereich: number | null = null, mehr: Iterable<number> = []): void {
  auswahl = id;
  auswahlTeil = id === null ? null : teil;
  auswahlBereich = id === null || teil !== null ? null : bereich;
  mehrAuswahl = new Set([...mehr].filter((x) => x !== id));
  viewer.waehle(id, auswahlTeil, mehrAuswahl);
  zeigeAuswahl();
  zeigeModelle();
  // Ein offenes Objektfenster folgt der Auswahl.
  if (fenster?.zeigt((q) => q instanceof ObjektQuelle)) {
    const o = objekte.find((x) => x.id === id);
    const t = o?.teile.find((x) => x.uid === auswahlTeil);
    if (o && t && (t.typ === "modifier_part" || t.typ === "normal_part")) oeffneTeilEinstellungen(o, t);
    else if (o && !t) oeffneObjektEinstellungen(o);
    else fenster.schliessen();
  }
}

/** Was das Lagefenster und die Werkzeuge gerade bearbeiten: das Objekt oder ein Teil davon. */
function ziel(): { o: PlattenObjekt; t: Teil | null; lage: Lage | TeilLage; groesse: [number, number, number]; name: string } | null {
  const o = objekte.find((x) => x.id === auswahl);
  if (!o) return null;
  const t = o.teile.find((x) => x.uid === auswahlTeil) ?? null;
  return t ? { o, t, lage: t.lage, groesse: t.groesse, name: `${t.name} · ${TEIL_NAMEN[t.typ]}` } : { o, t, lage: o.lage, groesse: o.groesse, name: o.name };
}

/** Drehung als Winkel um X, Y, Z (Grad, Reihenfolge XYZ). */
function winkel(l: Lage): [number, number, number] {
  const e = new THREE.Euler().setFromQuaternion(new THREE.Quaternion(...l.q), "XYZ");
  const r = (v: number) => {
    const g = Math.round(THREE.MathUtils.radToDeg(v) * 100) / 100;
    return Math.abs(g) < 0.005 ? 0 : g;
  };
  return [r(e.x), r(e.y), r(e.z)];
}

let gleichmaessig = true;

function zeigeAuswahl(): void {
  const z = ziel();
  const o = z?.o;
  zeigeSchnittPanel();
  zeigeBereichPanel();
  zeigeSchichtPanel();
  zeigeMalPanel();
  $("epop").hidden = !o || modus !== "vorbereiten" || werkzeug === "schneiden" || werkzeug === "schichthoehe" || werkzeug === "stuetzen" || werkzeug === "naht" || auswahlBereich !== null;
  for (const b of ["bRotL", "bRotR", "bDup", "bDel"]) $<HTMLButtonElement>(b).disabled = !o;
  $<HTMLButtonElement>("bArr").disabled = !objekte.length;
  $<HTMLButtonElement>("bUndo").disabled = !rueck.length;
  $<HTMLButtonElement>("bRedo").disabled = !vor.length;
  if (!z) return;
  $("eName").textContent = mehrAuswahl.size ? `${z.name} + ${mehrAuswahl.size} weitere` : z.name;
  const pl = $<HTMLSelectElement>("ePl");
  $("ePlz").hidden = plattenAnzahl < 2 || !!z.t;
  if (document.activeElement !== pl) {
    pl.innerHTML = Array.from({ length: plattenAnzahl }, (_, i) => `<option value="${i}"${i === z.o.platte ? " selected" : ""}>Platte ${i + 1}</option>`).join("");
  }
  const setze = (id: string, v: number | string) => {
    const el = $<HTMLInputElement>(id);
    if (document.activeElement !== el) el.value = typeof v === "number" ? String(Math.round(v * 100) / 100) : v;
  };
  setze("eX", z.lage.x);
  setze("eY", z.lage.y);
  // Teile: Lage relativ zur Objektmitte, auch in der Höhe.
  $("eZl").hidden = !z.t;
  if (z.t) setze("eZ", z.t.lage.z);
  $("ePosT").textContent = z.t ? "Versatz" : "Position";
  const w = winkel(z.lage);
  setze("eRx", w[0]);
  setze("eRy", w[1]);
  setze("eRz", w[2]);
  const g = [0, 1, 2].map((i) => z.groesse[i] * Math.abs(z.lage.s[i]));
  setze("eSx", g[0]);
  setze("eSy", g[1]);
  setze("eSz", g[2]);
  const s = z.lage.s.map(Math.abs);
  setze("eS", Math.abs(s[0] - s[1]) < 1e-6 && Math.abs(s[0] - s[2]) < 1e-6 ? s[0] * 100 : "");
  $("eLock").setAttribute("aria-pressed", String(gleichmaessig));
  pruefePlatte();
}

function nachAenderung(): void {
  pruefeSchichtprofile();
  zeigeAuswahl();
  zeigeModelle();
  pruefePlatte();
  verwerfeErgebnis();
}

/** Ändert die Lage des ausgewählten Objekts oder Teils (mit Schritt für „Rückgängig“). */
function aendereAuswahl(f: (l: Lage | TeilLage, groesse: [number, number, number]) => void): void {
  const z = ziel();
  if (!z || beschaeftigt) return;
  merke();
  f(z.lage, z.groesse);
  if (z.t) viewer.setzeTeilLage(z.t.uid, z.t.lage);
  else z.o.lage = viewer.setzeLage(z.o.id, z.o.lage) ?? z.o.lage;
  z.o.lage = viewer.lage(z.o.id) ?? z.o.lage;
  nachAenderung();
}

/** Dreht um eine Achse des Druckers (bei Teilen: des Objekts). */
function dreheUm(achse: "x" | "y" | "z", grad: number): void {
  aendereAuswahl((l) => {
    const v = new THREE.Vector3(achse === "x" ? 1 : 0, achse === "y" ? 1 : 0, achse === "z" ? 1 : 0);
    const q = new THREE.Quaternion(...l.q).premultiply(new THREE.Quaternion().setFromAxisAngle(v, THREE.MathUtils.degToRad(grad)));
    l.q = [q.x, q.y, q.z, q.w];
  });
}

function entferneAuswahl(): void {
  const o = objekte.find((x) => x.id === auswahl);
  if (!o || beschaeftigt) return;
  if (mehrAuswahl.size) {
    merke();
    const weg = new Set(ausgewaehlte());
    objekte = objekte.filter((x) => !weg.has(x));
    for (const x of weg) viewer.entferneModell(x.id);
    waehle(null);
    nachAenderung();
    return;
  }
  const b = o.bereiche.find((x) => x.uid === auswahlBereich);
  if (b) {
    merke();
    o.bereiche = o.bereiche.filter((x) => x !== b);
    waehle(o.id);
    nachAenderung();
    return;
  }
  const t = o.teile.find((x) => x.uid === auswahlTeil);
  if (t) {
    merke();
    o.teile = o.teile.filter((x) => x !== t);
    viewer.entferneTeil(t.uid);
    o.lage = viewer.lage(o.id) ?? o.lage;
    waehle(o.id);
    nachAenderung();
    return;
  }
  merke();
  objekte = objekte.filter((x) => x !== o);
  viewer.entferneModell(o.id);
  waehle(objekte.length ? objekte[objekte.length - 1].id : null);
  nachAenderung();
}

async function kopiereAuswahl(): Promise<void> {
  const quellen = ausgewaehlte();
  if (!quellen.length || beschaeftigt) return;
  merke();
  const neu: number[] = [];
  for (const o of quellen) {
    const info = await invoke<ModellInfo>("modell_kopieren", { id: o.id });
    geometrien.set(info.id, await geometrie(o.id));
    await setzeAufPlatte(info, o);
    neu.push(info.id);
  }
  if (neu.length > 1) waehle(neu[neu.length - 1], null, null, neu);
}

// ------------------------------------------------------------------ Rückgängig / Wiederholen

const rueck: PlattenObjekt[][] = [];
const vor: PlattenObjekt[][] = [];
const kopie = (): PlattenObjekt[] => structuredClone(objekte);

/** Merkt den Zustand vor einer Änderung. */
function merke(): void {
  rueck.push(kopie());
  if (rueck.length > 100) rueck.shift();
  vor.length = 0;
  $<HTMLButtonElement>("bUndo").disabled = false;
  $<HTMLButtonElement>("bRedo").disabled = true;
}

async function stelleHer(z: PlattenObjekt[]): Promise<void> {
  const ids = new Set(z.map((o) => o.id));
  for (const o of objekte) if (!ids.has(o.id)) viewer.entferneModell(o.id);
  const vorhanden = new Set(objekte.map((o) => o.id));
  for (const o of z) {
    if (!vorhanden.has(o.id)) viewer.fuegeModellHinzu(o.id, await geometrie(o.id), o.lage);
    const soll = new Set(o.teile.map((t) => t.uid));
    const da = new Set(viewer.teileVon(o.id));
    for (const uid of da) if (!soll.has(uid)) viewer.entferneTeil(uid);
    for (const t of o.teile) {
      if (!da.has(t.uid)) viewer.fuegeTeilHinzu(o.id, t.uid, await geometrie(t.id), t.typ, t.lage);
      else viewer.setzeTeilLage(t.uid, t.lage);
    }
    viewer.setzeLage(o.id, o.lage);
  }
  objekte = z;
  plattenAnzahl = Math.max(plattenAnzahl, ...objekte.map((x) => x.platte + 1));
  viewer.setzeSichtbar(new Set(auf().map((x) => x.id)));
  const o = auf().find((x) => x.id === auswahl);
  waehle(o ? o.id : null, o?.teile.some((t) => t.uid === auswahlTeil) ? auswahlTeil : null);
  nachAenderung();
  fenster?.aktualisiere();
}

async function rueckgaengig(): Promise<void> {
  const z = rueck.pop();
  if (!z || beschaeftigt) return;
  vor.push(kopie());
  await stelleHer(z);
}

async function wiederholen(): Promise<void> {
  const z = vor.pop();
  if (!z || beschaeftigt) return;
  rueck.push(kopie());
  await stelleHer(z);
}

// ------------------------------------------------------------------ Werkzeuge & Felder

let werkzeug: Werkzeug = null;

function setzeWerkzeug(w: Werkzeug): void {
  werkzeug = werkzeug === w ? null : w;
  viewer.setzeWerkzeug(werkzeug);
  for (const [id, x] of [["bMov", "verschieben"], ["bRot", "drehen"], ["bSkal", "skalieren"], ["bFl", "flaeche"], ["bCut", "schneiden"], ["bVar", "schichthoehe"]] as const) {
    $(id).setAttribute("aria-pressed", String(werkzeug === x));
  }
  $("bMal").setAttribute("aria-pressed", String(werkzeug === "stuetzen" || werkzeug === "naht"));
  if (werkzeug && werkzeug !== "verschieben" && werkzeug !== "drehen" && werkzeug !== "skalieren" && (auswahlTeil !== null || auswahlBereich !== null)) waehle(auswahl);
  zeigeAuswahl();
  if (werkzeug === "flaeche") status("Auf Fläche legen: die Fläche anklicken, die unten liegen soll.", "info");
  else if ($("status").textContent?.startsWith("Auf Fläche")) status("", "info");
}

viewer.onAuswahl = (id, teil, umschalt) => (umschalt && id !== null ? umschalteAuswahl(id) : waehle(id, teil));

/** Umschalt-/⌘-Klick: Objekt zur Auswahl hinzufügen oder herausnehmen. */
function umschalteAuswahl(id: number): void {
  const alle = new Set(auswahl === null ? [] : [auswahl, ...mehrAuswahl]);
  if (alle.has(id)) alle.delete(id);
  else alle.add(id);
  const liste = [...alle];
  const haupt = alle.has(id) ? id : liste[liste.length - 1] ?? null;
  waehle(haupt, null, null, liste);
}

/** Alle ausgewählten Objekte (Haupt- und Mehrfachauswahl). */
function ausgewaehlte(): PlattenObjekt[] {
  const ids = new Set([auswahl, ...mehrAuswahl]);
  return objekte.filter((o) => ids.has(o.id));
}
viewer.onTeilLage = (id, uid, lage) => {
  const t = objekte.find((q) => q.id === id)?.teile.find((x) => x.uid === uid);
  if (t) t.lage = lage;
};
viewer.onLageStart = () => merke();
viewer.onLage = (id, lage) => {
  const o = objekte.find((q) => q.id === id);
  if (!o) return;
  o.lage = lage;
  zeigeAuswahl();
};
viewer.onLageEnde = () => {
  nachAenderung();
  if (werkzeug === "flaeche") setzeWerkzeug(null);
};

const zahlAus = (el: HTMLInputElement) => parseFloat(el.value.replace(",", "."));

for (const [id, feld] of [["eX", "x"], ["eY", "y"], ["eZ", "z"]] as const) {
  $<HTMLInputElement>(id).addEventListener("change", (e) => {
    const v = zahlAus(e.target as HTMLInputElement);
    if (Number.isFinite(v)) aendereAuswahl((l) => ((l as TeilLage)[feld] = v));
  });
}
for (const id of ["eRx", "eRy", "eRz"]) {
  $<HTMLInputElement>(id).addEventListener("change", () => {
    const w = ["eRx", "eRy", "eRz"].map((i) => zahlAus($<HTMLInputElement>(i)));
    if (!w.every(Number.isFinite)) return;
    aendereAuswahl((l) => {
      const [a, b, c] = w.map((g) => THREE.MathUtils.degToRad(g));
      const q = new THREE.Quaternion().setFromEuler(new THREE.Euler(a, b, c, "XYZ"));
      l.q = [q.x, q.y, q.z, q.w];
    });
  });
}
["eSx", "eSy", "eSz"].forEach((id, i) => {
  $<HTMLInputElement>(id).addEventListener("change", (e) => {
    const v = zahlAus(e.target as HTMLInputElement);
    if (!Number.isFinite(v) || v <= 0) return;
    aendereAuswahl((l, g) => {
      const alt = g[i] * Math.abs(l.s[i]);
      if (!alt) return;
      const f = v / alt;
      l.s = l.s.map((s, k) => (gleichmaessig || k === i ? s * f : s)) as Lage["s"];
    });
  });
});
$<HTMLInputElement>("eS").addEventListener("change", (e) => {
  const v = zahlAus(e.target as HTMLInputElement);
  if (Number.isFinite(v) && v > 0) aendereAuswahl((l) => (l.s = l.s.map((s) => (s < 0 ? -1 : 1) * (v / 100)) as Lage["s"]));
});
$("eLock").addEventListener("click", () => {
  gleichmaessig = !gleichmaessig;
  zeigeAuswahl();
});
for (const [id, i] of [["eMx", 0], ["eMy", 1], ["eMz", 2]] as const) {
  $(id).addEventListener("click", () => aendereAuswahl((l) => (l.s[i] = -l.s[i])));
}
$("eReset").addEventListener("click", () =>
  aendereAuswahl((l) => {
    l.q = [0, 0, 0, 1];
    l.s = [1, 1, 1];
  }),
);

$("bAdd").addEventListener("click", waehleDateien);
$("bMov").addEventListener("click", () => setzeWerkzeug("verschieben"));
$("bRot").addEventListener("click", () => setzeWerkzeug("drehen"));
$("bSkal").addEventListener("click", () => setzeWerkzeug("skalieren"));
$("bFl").addEventListener("click", () => setzeWerkzeug("flaeche"));
$("bCut").addEventListener("click", () => setzeWerkzeug("schneiden"));
$("bVar").addEventListener("click", () => setzeWerkzeug("schichthoehe"));
$("bMal").addEventListener("click", () => setzeWerkzeug(werkzeug === "naht" ? "naht" : "stuetzen"));
$("bRotL").addEventListener("click", () => dreheUm("z", 90));
$("bRotR").addEventListener("click", () => dreheUm("z", -90));
$("bDup").addEventListener("click", kopiereAuswahl);
$("bArr").addEventListener("click", () => !beschaeftigt && anordnen());
$("bDel").addEventListener("click", entferneAuswahl);
$("bUndo").addEventListener("click", rueckgaengig);
$("bRedo").addEventListener("click", wiederholen);

window.addEventListener("keydown", (e) => {
  const ziel = e.target as HTMLElement;
  if (["INPUT", "TEXTAREA", "SELECT"].includes(ziel.tagName) || (ziel instanceof Node && fenster?.el.contains(ziel))) return;
  const strg = e.ctrlKey || e.metaKey;
  const k = e.key.toLowerCase();
  if (strg && k === "z" && !e.shiftKey) rueckgaengig();
  else if (strg && ((k === "z" && e.shiftKey) || k === "y")) wiederholen();
  else if (strg && (k === "d" || k === "v")) kopiereAuswahl();
  else if (strg && k === "a" && modus === "vorbereiten") {
    const liste = auf();
    if (liste.length) waehle(liste[liste.length - 1].id, null, null, liste.map((o) => o.id));
  }
  else if (strg || modus !== "vorbereiten") return;
  else if (e.key === "Delete" || e.key === "Backspace") entferneAuswahl();
  else if (e.key === "Escape") {
    if (werkzeug) setzeWerkzeug(null);
    else waehle(null);
  } else if (k === "m") setzeWerkzeug("verschieben");
  else if (k === "r") setzeWerkzeug("drehen");
  else if (k === "s") setzeWerkzeug("skalieren");
  else if (k === "f") setzeWerkzeug("flaeche");
  else if (k === "c") setzeWerkzeug("schneiden");
  else if (k === "l") setzeWerkzeug("stuetzen");
  else if (k === "p") setzeWerkzeug("naht");
  else if (k === "a") {
    if (!beschaeftigt) anordnen();
  } else return;
  e.preventDefault();
});

// ------------------------------------------------------------------ Höhenbereiche

function waehleBereich(o: PlattenObjekt, b: Bereich): void {
  if (werkzeug) setzeWerkzeug(null);
  waehle(o.id, null, b.uid);
}

function objektHoehe(o: PlattenObjekt): number {
  return viewer.umriss(o.id)?.max.z ?? o.groesse[2];
}

function fuegeBereichHinzu(o: PlattenObjekt): void {
  merke();
  const h = objektHoehe(o);
  // Vorschlag: oberes Drittel mit halber Schichthöhe (typisch für feine Details oben).
  const von = Math.round(h * 0.66 * 10) / 10;
  const b: Bereich = { uid: naechsteTeilNr++, von, bis: Math.round(h * 10) / 10, einstellungen: {} };
  const sh = parseFloat(alsText(stand?.wert("layer_height")));
  if (Number.isFinite(sh)) b.einstellungen.layer_height = String(Math.round((sh / 2) * 100) / 100);
  o.bereiche.push(b);
  o.bereiche.sort((x, y) => x.von - y.von);
  waehleBereich(o, b);
  nachAenderung();
}

function oeffneBereichEinstellungen(o: PlattenObjekt, b: Bereich): void {
  if (!stand || !fenster) return;
  const st = stand;
  let gemerkt = false;
  let timer = 0;
  fenster.oeffneQuelle(
    new ObjektQuelle(
      st,
      () => `${zahl(b.von, 1)}–${zahl(b.bis, 1)} mm (${o.name})`,
      () => b.einstellungen,
      (vorher) => {
        if (!gemerkt) {
          const jetzt = b.einstellungen;
          b.einstellungen = vorher;
          merke();
          b.einstellungen = jetzt;
          gemerkt = true;
        }
        clearTimeout(timer);
        timer = window.setTimeout(() => (gemerkt = false), 1500);
        nachAenderung();
      },
      (k) => (k in o.einstellungen ? o.einstellungen[k] : st.wert(k)),
      "Höhenbereich",
    ),
  );
}

function zeigeBereichPanel(): void {
  const o = objekte.find((x) => x.id === auswahl);
  const b = o?.bereiche.find((x) => x.uid === auswahlBereich);
  const an = !!b && modus === "vorbereiten" && !werkzeug;
  $("bpop").hidden = !an;
  if (!an || !o || !b) {
    viewer.zeigeBereich(null);
    return;
  }
  $("bName").textContent = `Höhenbereich · ${o.name}`;
  const setze = (id: string, v: string) => {
    const el = $<HTMLInputElement>(id);
    if (document.activeElement !== el) el.value = v;
  };
  setze("bVon", String(b.von));
  setze("bBis", String(b.bis));
  setze("bSh", alsText(b.einstellungen.layer_height ?? o.einstellungen.layer_height ?? stand?.wert("layer_height")));
  const u = viewer.umriss(o.id);
  viewer.zeigeBereich(o.id, (u?.min.z ?? 0) + b.von, (u?.min.z ?? 0) + Math.min(b.bis, objektHoehe(o)));
}

function aendereBereich(f: (b: Bereich, o: PlattenObjekt) => void): void {
  const o = objekte.find((x) => x.id === auswahl);
  const b = o?.bereiche.find((x) => x.uid === auswahlBereich);
  if (!o || !b) return;
  merke();
  f(b, o);
  if (b.bis < b.von) [b.von, b.bis] = [b.bis, b.von];
  o.bereiche.sort((x, y) => x.von - y.von);
  nachAenderung();
  fenster?.aktualisiere();
}
$("bVon").addEventListener("change", (e) => {
  const v = zahlAus(e.target as HTMLInputElement);
  if (Number.isFinite(v) && v >= 0) aendereBereich((b) => (b.von = v));
});
$("bBis").addEventListener("change", (e) => {
  const v = zahlAus(e.target as HTMLInputElement);
  if (Number.isFinite(v) && v > 0) aendereBereich((b) => (b.bis = v));
});
$("bSh").addEventListener("change", (e) => {
  const v = zahlAus(e.target as HTMLInputElement);
  if (Number.isFinite(v) && v > 0) aendereBereich((b) => (b.einstellungen.layer_height = String(v)));
});
$("bEntf").addEventListener("click", entferneAuswahl);

// ------------------------------------------------------------------ Variable Schichthöhe

interface SchichtParameter {
  erste: number;
  normal: number;
  min: number;
  max: number;
}

function schichtParameter(o?: PlattenObjekt): SchichtParameter {
  const wert = (k: string) => parseFloat(alsText(o && k in o.einstellungen ? o.einstellungen[k] : stand?.wert(k)));
  const normal = wert("layer_height") || 0.2;
  const erste = wert("initial_layer_print_height") || normal;
  const duese = wert("nozzle_diameter") || 0.4;
  const min = wert("min_layer_height") || 0.07;
  const max = wert("max_layer_height") || 0.75 * duese;
  return { erste, normal, min: Math.min(min, normal), max: Math.max(max, normal) };
}

/** Gleichmäßiges Profil zum Bearbeiten: alle 0,5 mm ein Punkt. */
function gleichmaessigesProfil(o: PlattenObjekt): number[] {
  const p = schichtParameter(o);
  const h = objektHoehe(o);
  const r = [0, p.erste, p.erste, p.erste];
  for (let z = p.erste; z < h - 1e-6; z += 0.5) r.push(Math.round(z * 1000) / 1000, p.normal);
  r.push(h, p.normal);
  return r;
}

/** Profile passen nur zur Höhe, für die sie berechnet wurden (wie in Orca: nach Skalieren/Drehen verworfen). */
function pruefeSchichtprofile(): void {
  for (const o of objekte) {
    const p = o.schichtprofil;
    if (!p) continue;
    if (Math.abs(p[p.length - 2] - objektHoehe(o)) > 0.05) {
      o.schichtprofil = null;
      status(`Variable Schichthöhe von „${o.name}“ zurückgesetzt, weil sich die Höhe geändert hat.`, "info");
    }
  }
}

let vZiehen = false;

function zeigeSchichtPanel(): void {
  const o = objekte.find((x) => x.id === auswahl);
  const an = werkzeug === "schichthoehe" && !!o && modus === "vorbereiten";
  $("vpop").hidden = !an;
  if (!an || !o) return;
  $("vName").textContent = `Variable Schichthöhe · ${o.name}`;
  const q = Number($<HTMLInputElement>("vQ").value);
  $("vQt").textContent = q < 0.34 ? "fein" : q > 0.66 ? "schnell" : "mittel";
  zeichneProfil(o);
}

function zeichneProfil(o: PlattenObjekt): void {
  const cv = $<HTMLCanvasElement>("vCv");
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  if (cv.width !== 276 * dpr) {
    cv.width = 276 * dpr;
    cv.height = 250 * dpr;
  }
  const g = cv.getContext("2d")!;
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  const W = 276, H = 250, L = 46, R = 10, T = 10, B = 22;
  const css = getComputedStyle(document.documentElement);
  const farbe = (n: string, f: string) => css.getPropertyValue(n).trim() || f;
  g.clearRect(0, 0, W, H);
  const p = schichtParameter(o);
  const hoehe = objektHoehe(o);
  const profil = o.schichtprofil ?? gleichmaessigesProfil(o);
  const x = (h: number) => L + ((h - p.min) / (p.max - p.min || 1)) * (W - L - R);
  const y = (z: number) => H - B - (z / (hoehe || 1)) * (H - T - B);
  g.font = "10px system-ui, sans-serif";
  g.fillStyle = farbe("--mute", "#888");
  g.strokeStyle = farbe("--line", "#ccc");
  g.lineWidth = 1;
  g.strokeRect(L, T, W - L - R, H - T - B);
  for (const h of [p.min, p.normal, p.max]) {
    g.fillText(h.toFixed(2).replace(".", ","), x(h) - 10, H - 7);
  }
  g.fillText(`${zahl(hoehe, 1)} mm`, 2, T + 8);
  g.fillText("0", 2, H - B);
  g.setLineDash([3, 3]);
  g.beginPath();
  g.moveTo(x(p.normal), T);
  g.lineTo(x(p.normal), H - B);
  g.stroke();
  g.setLineDash([]);
  g.strokeStyle = o.schichtprofil ? "#9a5cc4" : farbe("--mute", "#888");
  g.lineWidth = 2;
  g.beginPath();
  for (let i = 0; i < profil.length; i += 2) {
    const z = profil[i], h = profil[i + 1];
    const zn = i + 2 < profil.length ? profil[i + 2] : hoehe;
    if (i === 0) g.moveTo(x(h), y(z));
    else g.lineTo(x(h), y(z));
    g.lineTo(x(h), y(zn));
  }
  g.stroke();
  const n = schichtAnzahl(profil, hoehe);
  $("vInfo").textContent = o.schichtprofil ? `Eigenes Profil · etwa ${n} Schichten` : `Gleichmäßig ${zahl(p.normal, 2)} mm · ${n} Schichten`;
}

/** Ungefähre Schichtanzahl: Schichthöhe wird aus dem Profil an der jeweiligen Höhe gelesen. */
function schichtAnzahl(profil: number[], hoehe: number): number {
  const hBei = (z: number) => {
    let h = profil[1];
    for (let i = 0; i < profil.length; i += 2) if (profil[i] <= z + 1e-9) h = profil[i + 1];
    return h;
  };
  let z = 0, n = 0;
  while (z < hoehe - 1e-6 && n < 100000) {
    z += Math.max(0.01, hBei(z));
    n++;
  }
  return n;
}

function profilZiehen(e: PointerEvent): void {
  const o = objekte.find((x) => x.id === auswahl);
  if (!o) return;
  const cv = $<HTMLCanvasElement>("vCv");
  const r = cv.getBoundingClientRect();
  const W = 276, H = 250, L = 46, R = 10, T = 10, B = 22;
  const px = ((e.clientX - r.left) / r.width) * W;
  const py = ((e.clientY - r.top) / r.height) * H;
  const p = schichtParameter(o);
  const hoehe = objektHoehe(o);
  const ziel = Math.min(p.max, Math.max(p.min, p.min + ((px - L) / (W - L - R)) * (p.max - p.min)));
  const z0 = ((H - B - py) / (H - T - B)) * hoehe;
  if (!o.schichtprofil) o.schichtprofil = gleichmaessigesProfil(o);
  const band = (e.shiftKey ? 0.25 : 0.08) * hoehe + 0.5;
  const prof = o.schichtprofil;
  // Die erste Schicht bleibt fest (Einträge 0–3).
  for (let i = 4; i < prof.length; i += 2) {
    const d = Math.abs(prof[i] - z0);
    if (d >= band) continue;
    const w = Math.cos((d / band) * (Math.PI / 2));
    prof[i + 1] = Math.round((prof[i + 1] + (ziel - prof[i + 1]) * w * 0.35) * 1000) / 1000;
  }
  zeichneProfil(o);
}

const vCv = $<HTMLCanvasElement>("vCv");
vCv.addEventListener("pointerdown", (e) => {
  if (!objekte.find((x) => x.id === auswahl)) return;
  merke();
  vZiehen = true;
  vCv.setPointerCapture(e.pointerId);
  profilZiehen(e);
});
vCv.addEventListener("pointermove", (e) => vZiehen && profilZiehen(e));
const vEnde = () => {
  if (!vZiehen) return;
  vZiehen = false;
  nachAenderung();
};
vCv.addEventListener("pointerup", vEnde);
vCv.addEventListener("pointercancel", vEnde);

$("vQ").addEventListener("input", () => zeigeSchichtPanel());
$("vAdapt").addEventListener("click", async () => {
  const o = objekte.find((x) => x.id === auswahl);
  if (!o) return;
  try {
    const profil = await invoke<number[]>("schichthoehe_adaptiv", {
      id: o.id,
      matrix: viewer.matrix3mf(o.id),
      parameter: schichtParameter(o),
      qualitaet: Number($<HTMLInputElement>("vQ").value),
    });
    merke();
    o.schichtprofil = profil;
    nachAenderung();
  } catch (e) {
    status(`Adaptive Schichthöhe fehlgeschlagen: ${e}`);
  }
});
$("vGlatt").addEventListener("click", async () => {
  const o = objekte.find((x) => x.id === auswahl);
  if (!o?.schichtprofil) return;
  const profil = await invoke<number[]>("schichthoehe_glaetten", { profil: o.schichtprofil, parameter: schichtParameter(o), radius: 5, minBehalten: false });
  merke();
  o.schichtprofil = profil;
  nachAenderung();
});
$("vReset").addEventListener("click", () => {
  const o = objekte.find((x) => x.id === auswahl);
  if (!o?.schichtprofil) return;
  merke();
  o.schichtprofil = null;
  nachAenderung();
});

// ------------------------------------------------------------------ Stützen und Naht malen

function alsListe(d: Uint8Array | null): [number, number][] {
  const r: [number, number][] = [];
  if (d) for (let i = 0; i < d.length; i++) if (d[i]) r.push([i, d[i]]);
  return r;
}

function ausListe(l: [number, number][] | undefined, n: number | undefined): Uint8Array | null {
  if (!l?.length || !n) return null;
  const d = new Uint8Array(n);
  for (const [i, z] of l) if (i < n) d[i] = z;
  return d;
}

let malZustand = 1;
let malAnzeige: { id: number; art: string; daten: Uint8Array } | null = null;

function zeigeMalPanel(): void {
  const o = objekte.find((x) => x.id === auswahl);
  const art = werkzeug === "stuetzen" || werkzeug === "naht" ? werkzeug : null;
  const an = !!art && !!o && modus === "vorbereiten";
  $("mpop").hidden = !an;
  if (!an || !o || !art) {
    if (malAnzeige) viewer.zeigeBemalung(null, null);
    malAnzeige = null;
    return;
  }
  if (!o[art] || o[art]!.length !== o.dreiecke) o[art] = new Uint8Array(o.dreiecke);
  const daten = o[art]!;
  if (!malAnzeige || malAnzeige.id !== o.id || malAnzeige.art !== art || malAnzeige.daten !== daten) {
    viewer.zeigeBemalung(o.id, daten);
    malAnzeige = { id: o.id, art, daten };
  }
  $("mName").textContent = `${art === "stuetzen" ? "Stützen" : "Naht"} malen · ${o.name}`;
  for (const b of document.querySelectorAll<HTMLElement>("[data-ma]")) b.setAttribute("aria-checked", String(b.dataset.ma === art));
  for (const b of document.querySelectorAll<HTMLElement>("[data-mz]")) b.setAttribute("aria-checked", String(Number(b.dataset.mz) === malZustand));
  $("mRt").textContent = `${zahl(viewer.pinsel.radius, 1)} mm`;
  $("mUeber").hidden = art !== "stuetzen";
  // Gemalte Stützen wirken in Orca nur mit eingeschalteten Stützen.
  const wert = (k: string) => alsText(k in o.einstellungen ? o.einstellungen[k] : stand?.wert(k));
  const hinweis = $("mHinweis");
  if (art === "stuetzen" && wert("enable_support") !== "1" && daten.some((v) => v === 1)) {
    hinweis.innerHTML = `Stützen sind aus – erzwungene Stützen wirken erst mit eingeschalteten Stützen. <button type="button" id="mAn">Für dieses Objekt einschalten (nur gemalte)</button>`;
    $("mAn").addEventListener("click", () => {
      merke();
      o.einstellungen.enable_support = "1";
      const typ = wert("support_type");
      o.einstellungen.support_type = typ.startsWith("tree") ? "tree(manual)" : "normal(manual)";
      nachAenderung();
    });
  } else hinweis.textContent = "";
  const n = daten.reduce((a, v) => a + (v ? 1 : 0), 0);
  if (!hinweis.textContent) hinweis.textContent = n ? `${n} von ${o.dreiecke} Dreiecken bemalt.` : "";
}

viewer.onMalStart = () => merke();
viewer.onMalEnde = () => nachAenderung();

for (const b of document.querySelectorAll<HTMLElement>("[data-ma]")) b.addEventListener("click", () => setzeWerkzeug(b.dataset.ma as Werkzeug));
for (const b of document.querySelectorAll<HTMLElement>("[data-mz]")) {
  b.addEventListener("click", () => {
    malZustand = Number(b.dataset.mz);
    viewer.pinsel.zustand = malZustand;
    zeigeMalPanel();
  });
}
$("mR").addEventListener("input", (e) => {
  viewer.pinsel.radius = Number((e.target as HTMLInputElement).value);
  zeigeMalPanel();
});
$("mUeber").addEventListener("click", () => {
  const o = objekte.find((x) => x.id === auswahl);
  if (!o) return;
  merke();
  const grad = parseFloat(alsText(o.einstellungen.support_threshold_angle ?? stand?.wert("support_threshold_angle"))) || 30;
  const n = viewer.markiereUeberhaenge(grad);
  status(`${n} Dreiecke als Überhang markiert (flacher als ${grad}° zur Waagrechten).`, "info");
  nachAenderung();
});
$("mLeer").addEventListener("click", () => {
  const o = objekte.find((x) => x.id === auswahl);
  const art = werkzeug === "stuetzen" || werkzeug === "naht" ? werkzeug : null;
  if (!o || !art || !o[art]) return;
  merke();
  o[art] = new Uint8Array(o.dreiecke);
  nachAenderung();
});
$("mFein").addEventListener("click", async () => {
  const o = objekte.find((x) => x.id === auswahl);
  if (!o || beschaeftigt) return;
  // Kantenlänge: etwa der halbe Pinsel, mindestens 0,5 mm.
  const kante = Math.max(0.5, viewer.pinsel.radius / 2);
  status("Netz wird unterteilt …", "info");
  try {
    const r = await invoke<{ info: ModellInfo; herkunft: number[] }>("unterteilen", { id: o.id, maxKante: kante });
    const umrechnen = (d: Uint8Array | null) => {
      if (!d) return null;
      const n = new Uint8Array(r.herkunft.length);
      for (let i = 0; i < n.length; i++) n[i] = d[r.herkunft[i]] ?? 0;
      return n;
    };
    o.stuetzen = umrechnen(o.stuetzen);
    o.naht = umrechnen(o.naht);
    o.dreiecke = r.info.dreiecke;
    geometrien.delete(o.id);
    viewer.ersetzeGeometrie(o.id, await geometrie(o.id));
    malAnzeige = null;
    // Ältere Schritte passen nicht mehr zum feineren Netz.
    rueck.length = 0;
    vor.length = 0;
    nachAenderung();
    status(`Netz unterteilt: ${r.info.dreiecke.toLocaleString("de-DE")} Dreiecke (Kanten höchstens ${zahl(kante, 1)} mm).`, "info");
  } catch (e) {
    status(`Unterteilen fehlgeschlagen: ${e}`);
  }
});

// ------------------------------------------------------------------ Schneiden

let schnittZ = 0;
let schnittVon: number | null = null;

function zeigeSchnittPanel(): void {
  const o = objekte.find((x) => x.id === auswahl);
  const an = werkzeug === "schneiden" && !!o && modus === "vorbereiten";
  $("cpop").hidden = !an;
  if (!an || !o) {
    viewer.zeigeSchnitt(null);
    return;
  }
  const u = viewer.umriss(o.id);
  if (!u) return;
  const hoehe = Math.round(u.max.z * 10) / 10;
  if (schnittVon !== o.id || schnittZ <= 0 || schnittZ >= hoehe) schnittZ = Math.round((hoehe / 2) * 10) / 10;
  schnittVon = o.id;
  const r = $<HTMLInputElement>("cR");
  r.max = String(hoehe);
  r.value = String(schnittZ);
  const f = $<HTMLInputElement>("cZ");
  if (document.activeElement !== f) f.value = String(schnittZ);
  $("cName").textContent = `Schneiden · ${o.name}`;
  viewer.zeigeSchnitt(o.id, schnittZ);
}

function setzeSchnittZ(z: number): void {
  if (!Number.isFinite(z)) return;
  schnittZ = Math.round(z * 10) / 10;
  zeigeSchnittPanel();
}

$("cR").addEventListener("input", (e) => setzeSchnittZ(Number((e.target as HTMLInputElement).value)));
$("cZ").addEventListener("change", (e) => setzeSchnittZ(zahlAus(e.target as HTMLInputElement)));
viewer.onSchnittHoehe = (z) => setzeSchnittZ(z);

interface SchnittAntwort {
  teile: { info: ModellInfo; x: number; y: number; oben: boolean }[];
  dicht: boolean;
}

async function schneide(): Promise<void> {
  const o = objekte.find((x) => x.id === auswahl);
  if (!o || beschaeftigt) return;
  const behalten = { unten: $<HTMLInputElement>("cUnten").checked, oben: $<HTMLInputElement>("cOben").checked };
  if (!behalten.unten && !behalten.oben) return status("Mindestens eine Hälfte behalten.");
  let a: SchnittAntwort;
  try {
    a = await invoke<SchnittAntwort>("schneiden", { id: o.id, matrix: viewer.matrix3mf(o.id), z: schnittZ });
  } catch (e) {
    return status(`Schneiden fehlgeschlagen: ${e}`);
  }
  merke();
  objekte = objekte.filter((x) => x !== o);
  viewer.entferneModell(o.id);
  const neu: PlattenObjekt[] = [];
  for (const t of a.teile) {
    if (t.oben ? !behalten.oben : !behalten.unten) continue;
    const lage = neueLage(t.x, t.y);
    if ($<HTMLInputElement>(t.oben ? "cDrehO" : "cDrehU").checked) lage.q = [1, 0, 0, 0]; // 180° um X
    const obj: PlattenObjekt = { ...t.info, lage, einstellungen: structuredClone(o.einstellungen), teile: [], bereiche: [], schichtprofil: null, stuetzen: null, naht: null, platte: o.platte };
    objekte.push(obj);
    viewer.fuegeModellHinzu(obj.id, await geometrie(obj.id), lage);
    obj.lage = viewer.lage(obj.id) ?? lage;
    neu.push(obj);
  }
  // Die obere Hälfte bekommt einen freien Platz, wenn sie sich mit etwas überschneidet.
  for (const n of neu.filter((_, i) => i > 0 || neu.length === 1)) {
    const u = viewer.umriss(n.id)!;
    const stoesst = objekte.some((q) => {
      if (q === n) return false;
      const v = viewer.umriss(q.id)!;
      return u.min.x < v.max.x + 2 && u.max.x > v.min.x - 2 && u.min.y < v.max.y + 2 && u.max.y > v.min.y - 2;
    });
    if (stoesst) freiePosition(n);
  }
  setzeWerkzeug(null);
  waehle(neu.length ? neu[neu.length - 1].id : null);
  nachAenderung();
  const hinweise = [];
  if (o.teile.length) hinweise.push("Teile/Modifier des Objekts wurden beim Schneiden entfernt");
  if (!a.dicht) hinweise.push("das Modell war an der Schnittstelle nicht geschlossen, manche Schnittflächen fehlen");
  status(hinweise.length ? `Geschnitten – ${hinweise.join("; ")}.` : "", hinweise.length ? "fehler" : "info");
}
$("cGo").addEventListener("click", schneide);

// ------------------------------------------------------------------ Import aus Bambu Studio / OrcaSlicer

interface ImportAntwort {
  objekte: {
    info: ModellInfo;
    platte: number;
    einstellungen: Record<string, string>;
    x: number;
    y: number;
    stuetzen: [number, number][];
    naht: [number, number][];
    teile: { info: ModellInfo; name: string; typ: TeilTyp; einstellungen: Record<string, string>; x: number; y: number; z: number }[];
  }[];
  platten: number;
  mehrfarbig: boolean;
  bemalung_vereinfacht: boolean;
}

/** Übernimmt eine Projekt-3MF fremder Slicer. Die Druckereinstellungen der Datei gelten nicht – nur
 *  Geometrie, Teile, Modifier, Objekteinstellungen und Platten. Gibt false zurück, wenn es kein Projekt ist. */
async function importiereProjekt(pfad: string): Promise<boolean> {
  let a: ImportAntwort | null;
  try {
    a = await invoke<ImportAntwort | null>("modell_importieren", { pfad });
  } catch (e) {
    status(`${pfad.split(/[\\/]/).pop()}: ${e}`);
    return true;
  }
  if (!a || !a.objekte.length) return false;
  const erlaubt = new Set((await schema()).arten.objekt ?? []);
  let verworfen = 0;
  const filtern = (e: Record<string, string>) => {
    const r: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(e)) {
      if (erlaubt.has(k)) r[k] = v;
      else verworfen++;
    }
    return r;
  };
  // Platte 1 der Datei landet auf der aktiven Platte, weitere auf neuen Platten.
  const zuordnung = new Map<number, number>();
  for (const o of a.objekte) {
    if (zuordnung.has(o.platte)) continue;
    zuordnung.set(o.platte, zuordnung.size === 0 ? aktivePlatte : plattenAnzahl++);
  }
  const { w: bw, d: bd } = bettMass();
  const neu: PlattenObjekt[] = [];
  for (const [quelle, ziel] of zuordnung) {
    const gruppe = a.objekte.filter((o) => o.platte === quelle);
    // Gruppe als Ganzes auf dem eigenen Bett zentrieren (die Bettgröße der Datei ist oft unbekannt).
    const minX = Math.min(...gruppe.map((o) => o.x - o.info.groesse[0] / 2));
    const maxX = Math.max(...gruppe.map((o) => o.x + o.info.groesse[0] / 2));
    const minY = Math.min(...gruppe.map((o) => o.y - o.info.groesse[1] / 2));
    const maxY = Math.max(...gruppe.map((o) => o.y + o.info.groesse[1] / 2));
    const dx = bw / 2 - (minX + maxX) / 2;
    const dy = bd / 2 - (minY + maxY) / 2;
    for (const o of gruppe) {
      const obj: PlattenObjekt = {
        ...o.info,
        lage: neueLage(Math.round((o.x + dx) * 10) / 10, Math.round((o.y + dy) * 10) / 10),
        einstellungen: filtern(o.einstellungen),
        teile: o.teile.map((t) => ({
          uid: naechsteTeilNr++,
          id: t.info.id,
          name: t.name,
          typ: t.typ,
          groesse: t.info.groesse,
          lage: { x: t.x, y: t.y, z: t.z, q: [0, 0, 0, 1], s: [1, 1, 1] },
          einstellungen: filtern(t.einstellungen),
        })),
        bereiche: [],
        schichtprofil: null,
        stuetzen: ausListe(o.stuetzen, o.info.dreiecke),
        naht: ausListe(o.naht, o.info.dreiecke),
        platte: ziel,
      };
      neu.push(obj);
    }
  }
  merke();
  for (const obj of neu) {
    objekte.push(obj);
    viewer.fuegeModellHinzu(obj.id, await geometrie(obj.id), obj.lage);
    for (const t of obj.teile) viewer.fuegeTeilHinzu(obj.id, t.uid, await geometrie(t.id), t.typ, t.lage);
    obj.lage = viewer.setzeLage(obj.id, obj.lage) ?? obj.lage;
  }
  viewer.setzeSichtbar(new Set(auf().map((o) => o.id)));
  // Passt eine Platte nicht aufs Bett, wird sie neu angeordnet.
  const vorher = aktivePlatte;
  for (const ziel of new Set(zuordnung.values())) {
    const raus = neu.filter((o) => o.platte === ziel).some((o) => {
      const u = viewer.umriss(o.id);
      return !u || u.min.x < 0 || u.min.y < 0 || u.max.x > bw || u.max.y > bd;
    });
    if (!raus) continue;
    aktivePlatte = ziel;
    viewer.setzeSichtbar(new Set(auf().map((o) => o.id)));
    anordnen();
    rueck.pop(); // anordnen() merkt sich einen eigenen Schritt; Import und Anordnen sind einer
  }
  aktivePlatte = vorher;
  viewer.setzeSichtbar(new Set(auf().map((o) => o.id)));
  const hier = auf().filter((o) => neu.includes(o));
  waehle(hier.length ? hier[hier.length - 1].id : null);
  nachAenderung();
  const teile = neu.reduce((n, o) => n + o.teile.length, 0);
  const hinweise = [`${neu.length} ${neu.length === 1 ? "Objekt" : "Objekte"}${teile ? ` mit ${teile} Teilen/Modifiern` : ""}`];
  if (zuordnung.size > 1) hinweise.push(`auf ${zuordnung.size} Platten`);
  const extra: string[] = [];
  if (a.mehrfarbig) extra.push("mehrfarbig – Nexus druckt noch einfarbig mit dem gewählten Filament");
  if (a.bemalung_vereinfacht) extra.push("fein gemalte Stützen/Naht vereinfacht übernommen");
  if (verworfen) extra.push(`${verworfen} Einstellungen der Datei gelten nicht pro Objekt und wurden durch dein Profil ersetzt`);
  status(`Übernommen: ${hinweise.join(" ")}. Druckereinstellungen aus deinem Profil.${extra.length ? " Hinweis: " + extra.join("; ") + "." : ""}`, "info");
  return true;
}

// ------------------------------------------------------------------ Bibliothek

const SEITEN: Record<string, string> = {
  makerworld: "https://makerworld.com/",
  printables: "https://www.printables.com/",
  thingiverse: "https://www.thingiverse.com/",
};
let bibOffen = false;
let bibGeladen = false;

let bibDiagGezeigt = false;
async function bibLage(aktion: string, url?: string): Promise<void> {
  const r = $("bibFlaeche").getBoundingClientRect();
  try {
    const diag = await invoke<string>("bibliothek", { aktion, url: url ?? null, x: r.left, y: r.top, w: r.width, h: r.height });
    // Vorübergehend: Lagewerte einmal anzeigen (Fehlersuche Bibliothek auf macOS).
    if (aktion === "zeigen" && !bibDiagGezeigt) { bibDiagGezeigt = true; status(diag, "info"); }
  } catch (e) {
    bibMeldung(`Bibliothek: ${e}`, true);
  }
}

async function zeigeBibliothek(seite?: string): Promise<void> {
  bibOffen = true;
  document.body.classList.add("bib");
  for (const [id, an] of [["tVor", false], ["tVorschau", false], ["tBib", true]] as const) {
    $(id).classList.toggle("on", an);
    $(id).setAttribute("aria-selected", String(an));
  }
  await new Promise((r) => requestAnimationFrame(r));
  const url = seite ? SEITEN[seite] : bibGeladen ? undefined : SEITEN[localStorage.getItem("nexus.bibseite") ?? "makerworld"] ?? SEITEN.makerworld;
  if (seite) localStorage.setItem("nexus.bibseite", seite);
  bibGeladen = true;
  await bibLage("zeigen", url);
}

function schliesseBibliothek(): void {
  if (!bibOffen) return;
  bibOffen = false;
  document.body.classList.remove("bib");
  $("tBib").classList.remove("on");
  $("tBib").setAttribute("aria-selected", "false");
  invoke("bibliothek", { aktion: "verbergen", url: null, x: 0, y: 0, w: 0, h: 0 }).catch(() => {});
}

function bibMeldung(text: string, fehler = false): void {
  const m = $("bMeld");
  m.textContent = text;
  m.classList.toggle("fehler", fehler);
}

$("tBib").addEventListener("click", () => zeigeBibliothek());
for (const b of document.querySelectorAll<HTMLButtonElement>("[data-site]")) {
  b.addEventListener("click", () => zeigeBibliothek(b.dataset.site));
}
$("bZur").addEventListener("click", () => bibLage("zurueck"));
$("bVw").addEventListener("click", () => bibLage("vor"));
$("bNeu").addEventListener("click", () => bibLage("neu"));
new ResizeObserver(() => bibOffen && bibLage("zeigen")).observe($("bibFlaeche"));
window.addEventListener("resize", () => bibOffen && bibLage("zeigen"));

listen<{ url: string }>("bibliothek-seite", (e) => {
  try {
    const u = new URL(e.payload.url);
    $("bUrl").textContent = u.host + u.pathname;
    for (const b of document.querySelectorAll<HTMLButtonElement>("[data-site]")) {
      b.classList.toggle("on", u.host.includes(b.dataset.site!));
    }
  } catch {
    $("bUrl").textContent = e.payload.url;
  }
});
listen<{ text: string; fehler: boolean }>("bibliothek-meldung", (e) => {
  // Vorübergehende Diagnose der Fensterlage (macOS) unten einblenden, weil die Leiste verdeckt sein kann.
  if (e.payload.text.startsWith("Lage:")) return status(e.payload.text, "info");
  bibMeldung(e.payload.text, e.payload.fehler);
});

const mb = (b: number) => `${zahl(b / 1048576, b < 10 * 1048576 ? 1 : 0)} MB`;
let downloadDauer = 0;
listen<{ name: string; geladen: number; gesamt: number | null; sekunden: number; fertig: boolean }>("bibliothek-fortschritt", (e) => {
  const f = e.payload;
  const bar = $("bProg");
  bar.hidden = false;
  const prozent = f.gesamt ? Math.min(100, (f.geladen / f.gesamt) * 100) : null;
  bar.classList.toggle("unbestimmt", prozent === null && !f.fertig);
  $("bProgB").style.width = `${f.fertig ? 100 : prozent ?? 0}%`;
  const s = `${Math.round(f.sekunden)} s`;
  if (f.fertig) {
    downloadDauer = f.sekunden;
    bibMeldung(`✓ ${mb(f.geladen)} geladen (${s}) – wird auf die Platte gelegt …`);
  } else if (prozent !== null) bibMeldung(`⬇ Download ${mb(f.geladen)} von ${mb(f.gesamt!)} · ${Math.round(prozent)} % · ${s}`);
  else bibMeldung(`⬇ Download läuft${f.geladen ? ` · ${mb(f.geladen)}` : ""} · ${s}`);
});
listen<{ pfad: string }>("bibliothek-datei", async (e) => {
  let pfade = [e.payload.pfad];
  if (/\.zip$/i.test(e.payload.pfad)) {
    try {
      pfade = await invoke<string[]>("zip_entpacken", { pfad: e.payload.pfad });
    } catch (err) {
      return bibMeldung(`Zip konnte nicht entpackt werden: ${err}`, true);
    }
    if (!pfade.length) return bibMeldung("Im Zip ist keine STL- oder 3MF-Datei.", true);
  }
  // Zur Platte wechseln, damit man sieht, wo das Modell gelandet ist.
  schliesseBibliothek();
  setzeModus("vorbereiten");
  status("Modell wird auf die Platte gelegt …", "info");
  const t0 = performance.now();
  const vorher = objekte.length;
  await ladeDateien(pfade);
  const dauer = (performance.now() - t0) / 1000;
  $("bProg").hidden = true;
  bibMeldung("");
  const neu = objekte.length - vorher;
  if (neu > 0) {
    const zeiten = `Download ${zahl(downloadDauer, 1)} s, Übernehmen ${zahl(dauer, 1)} s`;
    const s = $("status").textContent ?? "";
    status(`${s && !s.startsWith("Modell wird") ? s + " " : `${neu} ${neu === 1 ? "Modell" : "Modelle"} aus der Bibliothek auf der Platte. `}(${zeiten})`, "info");
  }
  downloadDauer = 0;
});

// ------------------------------------------------------------------ Platten

function zeigePlatten(): void {
  const box = $("ptabs");
  box.replaceChildren();
  for (let i = 0; i < plattenAnzahl; i++) {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "ptab";
    b.setAttribute("aria-pressed", String(i === aktivePlatte));
    const n = objekte.filter((o) => o.platte === i).length;
    b.innerHTML = `Platte ${i + 1}<small>${n}</small>${ergebnisse.has(i) ? `<i title="geslicet">✓</i>` : ""}`;
    b.title = `Platte ${i + 1}: ${n} ${n === 1 ? "Modell" : "Modelle"}`;
    b.addEventListener("click", () => wechslePlatte(i));
    box.append(b);
  }
  const plus = document.createElement("button");
  plus.type = "button";
  plus.className = "ptab neu";
  plus.title = "Neue Platte";
  plus.textContent = "+";
  plus.addEventListener("click", neuePlatte);
  box.append(plus);
  if (plattenAnzahl > 1) {
    const weg = document.createElement("button");
    weg.type = "button";
    weg.className = "ptab neu";
    weg.title = `Platte ${aktivePlatte + 1} mit ihren Modellen entfernen`;
    weg.textContent = "×";
    weg.addEventListener("click", entfernePlatte);
    box.append(weg);
    const alle = document.createElement("button");
    alle.type = "button";
    alle.className = "ptab alle";
    alle.textContent = "Alle slicen";
    alle.title = "Alle Platten nacheinander slicen";
    alle.addEventListener("click", alleSlicen);
    box.append(alle);
  }
  $("alleSpeichern").hidden = ergebnisse.size < 2;
}

async function wechslePlatte(i: number): Promise<void> {
  if (beschaeftigt || i === aktivePlatte || i < 0 || i >= plattenAnzahl) return;
  if (werkzeug) setzeWerkzeug(null);
  aktivePlatte = i;
  waehle(null);
  viewer.setzeSichtbar(new Set(auf().map((o) => o.id)));
  // Ergebnis dieser Platte zeigen, falls vorhanden.
  ergebnis = null;
  schichten = [];
  viewer.leereVorschau();
  $("ergebnis").hidden = true;
  $("speichern").hidden = true;
  $<HTMLButtonElement>("tVorschau").disabled = true;
  setzeModus("vorbereiten");
  const e = ergebnisse.get(i);
  if (e) {
    try {
      ausgeblendeteTypen.clear();
    schichten = viewer.setzeVorschau(await invoke<ArrayBuffer>("gcode_vorschau", { pfad: e.gcode }));
      ergebnis = e;
      zeigeErgebnis();
      $<HTMLButtonElement>("tVorschau").disabled = false;
    } catch {
      ergebnisse.delete(i);
    }
  }
  zeigeModelle();
  pruefePlatte();
  aktualisiereKnopf();
}

function neuePlatte(): void {
  plattenAnzahl++;
  wechslePlatte(plattenAnzahl - 1);
  zeigePlatten();
}

function entfernePlatte(): void {
  if (plattenAnzahl < 2 || beschaeftigt) return;
  merke();
  const weg = aktivePlatte;
  for (const o of objekte.filter((x) => x.platte === weg)) viewer.entferneModell(o.id);
  objekte = objekte.filter((x) => x.platte !== weg);
  for (const o of objekte) if (o.platte > weg) o.platte--;
  const neu = new Map<number, SliceAntwort>();
  for (const [k, v] of ergebnisse) if (k !== weg) neu.set(k > weg ? k - 1 : k, v);
  ergebnisse.clear();
  for (const [k, v] of neu) ergebnisse.set(k, v);
  plattenAnzahl--;
  aktivePlatte = -1;
  wechslePlatte(Math.min(weg, plattenAnzahl - 1));
}

async function alleSlicen(): Promise<void> {
  if (beschaeftigt) return;
  for (let i = 0; i < plattenAnzahl; i++) {
    if (!objekte.some((o) => o.platte === i)) continue;
    await wechslePlatte(i);
    if (ergebnisse.has(i)) continue;
    await slicen();
    if (!ergebnisse.has(i)) return; // Fehler: dort stehen bleiben
  }
}

$<HTMLSelectElement>("ePl").addEventListener("change", (e) => {
  const ziel = Number((e.target as HTMLSelectElement).value);
  const liste = ausgewaehlte();
  if (!liste.length || ziel === aktivePlatte) return;
  merke();
  for (const o of liste) o.platte = ziel;
  waehle(null);
  viewer.setzeSichtbar(new Set(auf().map((o) => o.id)));
  ergebnisse.delete(ziel);
  nachAenderung();
  status(`${liste.length === 1 ? "Modell" : `${liste.length} Modelle`} auf Platte ${ziel + 1} verschoben.`, "info");
});

$("alleSpeichern").addEventListener("click", async () => {
  const ordner = await open({ directory: true, multiple: false });
  if (!ordner || Array.isArray(ordner)) return;
  const name = (projektPfad?.split(/[\\/]/).pop()?.replace(/\.3mf$/i, "") ?? "platte").replace(/[^\p{L}\p{N}_-]+/gu, "_");
  let n = 0;
  for (const [i, e] of [...ergebnisse].sort((a, b) => a[0] - b[0])) {
    try {
      await invoke("gcode_speichern", { quelle: e.gcode, ziel: `${ordner}/${name}_platte${i + 1}.gcode` });
      n++;
    } catch (err) {
      return status(`Speichern fehlgeschlagen: ${err}`);
    }
  }
  status(`${n} G-Code-Dateien gespeichert in ${ordner}`, "info");
});

// ------------------------------------------------------------------ Projekt speichern / öffnen

/** Gespeicherter Zustand der Platte (Metadata/nexus_projekt.json im 3MF). */
interface ProjektDaten {
  version: number;
  programm: string;
  profil?: { pfad: string; name: string; basis: Basis };
  objekte: {
    name: string;
    id?: number;
    groesse?: [number, number, number];
    lage: Lage;
    einstellungen: Record<string, unknown>;
    teile: { name: string; id?: number; groesse?: [number, number, number]; typ: TeilTyp; lage: TeilLage; einstellungen: Record<string, unknown> }[];
    bereiche?: { von: number; bis: number; einstellungen: Record<string, unknown> }[];
    schichtprofil?: number[] | null;
    stuetzen?: [number, number][];
    naht?: [number, number][];
    dreiecke?: number;
    platte?: number;
  }[];
}

let projektPfad: string | null = null;

function projektDaten(): ProjektDaten {
  const a = stand?.aktiv;
  return {
    version: 1,
    programm: "Nexus Slicer",
    profil: a ? { pfad: a.pfad, name: a.name, basis: a.basis } : undefined,
    objekte: objekte.map((o) => ({
      name: o.name,
      lage: o.lage,
      einstellungen: o.einstellungen,
      teile: o.teile.map((t) => ({ name: t.name, typ: t.typ, lage: t.lage, einstellungen: t.einstellungen })),
      bereiche: o.bereiche.map((b) => ({ von: b.von, bis: b.bis, einstellungen: b.einstellungen })),
      schichtprofil: o.schichtprofil,
      stuetzen: alsListe(o.stuetzen),
      naht: alsListe(o.naht),
      platte: o.platte,
    })),
  };
}

/** Objekte für den Rust-Teil: Lage als Matrix, Einstellungen als Orca-Text. */
function plattenDaten(liste: PlattenObjekt[] = auf(), versetzt = false) {
  const text = (e: Record<string, unknown>) => Object.fromEntries(Object.entries(e).map(([k, v]) => [k, orcaText(v)]));
  // Beim Speichern als Projekt liegen weitere Platten in Orca rechts daneben (nicht übereinander).
  const versatz = (o: PlattenObjekt) => (versetzt ? o.platte * bettMass().w * 1.2 : 0);
  const matrix = (o: PlattenObjekt) => {
    const m = viewer.matrix3mf(o.id);
    if (m) m[9] += versatz(o);
    return m;
  };
  return liste.map((o) => ({
    id: o.id,
    platzierung: { x: o.lage.x + versatz(o), y: o.lage.y, matrix: matrix(o) },
    einstellungen: text(o.einstellungen),
    teile: o.teile.map((t) => ({ id: t.id, typ: t.typ, matrix: viewer.teilMatrix3mf(t.uid), einstellungen: text(t.einstellungen) })),
    bereiche: o.bereiche.map((b) => ({ von: b.von, bis: b.bis, einstellungen: text(b.einstellungen) })),
    schichtprofil: o.schichtprofil,
    stuetzen: alsListe(o.stuetzen),
    naht: alsListe(o.naht),
  }));
}

async function speichereProjekt(unter = false): Promise<void> {
  if (!objekte.length) return status("Die Platte ist leer – nichts zu speichern.");
  let pfad = projektPfad;
  if (!pfad || unter) {
    const name = (objekte.length === 1 ? objekte[0].name : "platte").replace(/[^\p{L}\p{N}_-]+/gu, "_");
    const ziel = await save({ defaultPath: pfad ?? `${name}.3mf`, filters: [{ name: "Projekt (3MF)", extensions: ["3mf"] }] });
    if (!ziel) return;
    pfad = /\.3mf$/i.test(ziel) ? ziel : `${ziel}.3mf`;
  }
  try {
    await invoke("projekt_speichern", { pfad, objekte: plattenDaten(objekte, true), zustand: projektDaten() });
    projektPfad = pfad;
    status(`Projekt gespeichert: ${pfad}`, "info");
  } catch (e) {
    status(`Projekt konnte nicht gespeichert werden: ${e}`);
  }
}

async function waehleProjekt(): Promise<void> {
  const datei = await open({ multiple: false, filters: [{ name: "Projekt (3MF)", extensions: ["3mf", "3MF"] }] });
  if (!datei || Array.isArray(datei)) return;
  await oeffneProjekt(datei, true);
}

/** Lädt ein Projekt. `ersetzen`: die Platte vorher leeren. Gibt false zurück, wenn die Datei kein Nexus-Projekt ist. */
async function oeffneProjekt(pfad: string, ersetzen: boolean): Promise<boolean> {
  let d: ProjektDaten | null;
  try {
    d = await invoke<ProjektDaten | null>("projekt_oeffnen", { pfad });
  } catch (e) {
    status(`Projekt konnte nicht geöffnet werden: ${e}`);
    return true;
  }
  if (!d) {
    if (ersetzen) {
      // Fremde 3MF (z. B. aus Orca oder von MakerWorld): als Modell laden.
      merke();
      for (const o of objekte) viewer.entferneModell(o.id);
      objekte = [];
      await ladeDateien([pfad]);
    }
    return false;
  }
  merke();
  if (ersetzen) {
    for (const o of objekte) viewer.entferneModell(o.id);
    objekte = [];
    projektPfad = pfad;
    plattenAnzahl = 1;
    aktivePlatte = 0;
    verwerfeErgebnis(true);
  }
  // Druckerprofil des Projekts wählen, falls es hier vorhanden ist.
  const p = d.profil;
  if (p && profile.some((x) => x.pfad === p.pfad) && stand?.aktiv?.pfad !== p.pfad) await waehleProfil(p.pfad);
  else if (p && !profile.some((x) => x.pfad === p.pfad)) status(`Das Projekt wurde mit dem Profil „${p.name}“ gespeichert, das hier fehlt. Es gilt das aktive Profil.`, "info");
  for (const od of d.objekte) {
    if (od.id === undefined) continue;
    const obj: PlattenObjekt = {
      id: od.id,
      name: od.name,
      groesse: od.groesse ?? [0, 0, 0],
      dreiecke: od.dreiecke ?? 0,
      lage: od.lage,
      einstellungen: od.einstellungen ?? {},
      teile: (od.teile ?? []).filter((t) => t.id !== undefined).map((t) => ({
        uid: naechsteTeilNr++,
        id: t.id!,
        name: t.name,
        typ: t.typ,
        groesse: t.groesse ?? [0, 0, 0],
        lage: t.lage,
        einstellungen: t.einstellungen ?? {},
      })),
      bereiche: (od.bereiche ?? []).map((b) => ({ uid: naechsteTeilNr++, von: b.von, bis: b.bis, einstellungen: b.einstellungen ?? {} })),
      schichtprofil: od.schichtprofil ?? null,
      stuetzen: ausListe(od.stuetzen, od.dreiecke),
      naht: ausListe(od.naht, od.dreiecke),
      platte: ersetzen ? od.platte ?? 0 : aktivePlatte,
    };
    plattenAnzahl = Math.max(plattenAnzahl, obj.platte + 1);
    objekte.push(obj);
    viewer.fuegeModellHinzu(obj.id, await geometrie(obj.id), obj.lage);
    for (const t of obj.teile) viewer.fuegeTeilHinzu(obj.id, t.uid, await geometrie(t.id), t.typ, t.lage);
    viewer.setzeLage(obj.id, obj.lage);
    obj.lage = viewer.lage(obj.id) ?? obj.lage;
  }
  viewer.setzeSichtbar(new Set(auf().map((o) => o.id)));
  const sichtbare = auf();
  waehle(sichtbare.length ? sichtbare[sichtbare.length - 1].id : null);
  nachAenderung();
  oeffneKarte("k2");
  if (ersetzen && !status_ist_info_profil()) status(`Projekt geöffnet: ${pfad.split(/[\\/]/).pop()}`, "info");
  return true;
}

function status_ist_info_profil(): boolean {
  return $("status").textContent?.startsWith("Das Projekt wurde mit dem Profil") ?? false;
}

$("bOpen").addEventListener("click", waehleProjekt);
$("bSave").addEventListener("click", () => speichereProjekt());
window.addEventListener("keydown", (e) => {
  if (!(e.ctrlKey || e.metaKey)) return;
  const k = e.key.toLowerCase();
  if (k === "s") {
    e.preventDefault();
    speichereProjekt(e.shiftKey);
  } else if (k === "o") {
    e.preventDefault();
    waehleProjekt();
  }
});

// ------------------------------------------------------------------ Slicen

const go = $<HTMLButtonElement>("go");

/** Slice-Ergebnisse je Platte. */
const ergebnisse = new Map<number, SliceAntwort>();

function verwerfeErgebnis(alle = false): void {
  if (alle) ergebnisse.clear();
  else ergebnisse.delete(aktivePlatte);
  zeigePlatten();
  if (!ergebnis && !schichten.length) return aktualisiereKnopf();
  ergebnis = null;
  schichten = [];
  viewer.leereVorschau();
  $("ergebnis").hidden = true;
  $("speichern").hidden = true;
  $<HTMLButtonElement>("tVorschau").disabled = true;
  setzeModus("vorbereiten");
  aktualisiereKnopf();
}

function aktualisiereKnopf(): void {
  if (beschaeftigt) return;
  go.classList.remove("busy");
  go.classList.toggle("ready", objekte.length > 0 && !ergebnis);
  go.textContent = ergebnis ? "Erneut slicen" : "Platte slicen";
}

function wackeln(text: string, karte?: string): void {
  status(text);
  go.classList.remove("shake");
  void go.offsetWidth;
  go.classList.add("shake");
  if (karte) oeffneKarte(karte);
}

async function slicen(): Promise<void> {
  if (beschaeftigt) return;
  const p = stand?.aktiv;
  if (!imTauri) return wackeln("Slicen geht nur in der Desktop-App.");
  if (!p) return wackeln("Bitte zuerst ein gültiges Druckerprofil wählen.", "k1");
  await stand!.speichern();
  if (!auf().length) return wackeln("Bitte zuerst ein Modell auf die Platte legen.", "k2");
  if (!pruefePlatte()) return wackeln("Mindestens ein Modell liegt außerhalb des Bauraums (rot markiert).");
  if (engine && !engine.gefunden) return wackeln(`OrcaSlicer nicht gefunden. ${engine.meldung}`, "k1");

  beschaeftigt = true;
  status("");
  go.classList.remove("ready");
  go.classList.add("busy");
  go.style.setProperty("--p", "0%");
  go.textContent = "Slicen … 0 %";
  const stop = await listen<Fortschritt>("slice-fortschritt", (e) => {
    const pr = Math.round(e.payload.prozent);
    go.style.setProperty("--p", `${pr}%`);
    go.textContent = `Slicen … ${pr} %`;
    if (e.payload.meldung) status(e.payload.meldung, e.payload.warnung ? "fehler" : "info");
  });
  try {
    const antwort = await invoke<SliceAntwort>("platte_slicen", {
      objekte: plattenDaten(),
      profil: p.pfad,
      platte: aktivePlatte,
    });
    go.textContent = "Vorschau wird geladen …";
    const daten = await invoke<ArrayBuffer>("gcode_vorschau", { pfad: antwort.gcode });
    ausgeblendeteTypen.clear();
    schichten = viewer.setzeVorschau(daten);
    ergebnis = antwort;
    ergebnisse.set(aktivePlatte, antwort);
    zeigePlatten();
    zeigeErgebnis();
    status("");
    $<HTMLButtonElement>("tVorschau").disabled = false;
    setzeModus("vorschau");
  } catch (e) {
    status(`Slicen fehlgeschlagen. ${String(e).split("\n").slice(0, 10).join("\n")}`);
  } finally {
    stop();
    beschaeftigt = false;
    aktualisiereKnopf();
  }
}
go.addEventListener("click", slicen);

function zeigeErgebnis(): void {
  if (!ergebnis) return;
  const i = ergebnis.info;
  const zeilen: [string, string][] = [
    ["Druckzeit", i.druckzeit_s != null ? dauer(i.druckzeit_s) : i.druckzeit ?? "–"],
    ["Filament", i.filament_m != null ? `${zahl(i.filament_m, 2)} m${i.filament_g != null ? ` · ${zahl(i.filament_g, 1)} g` : ""}` : "–"],
    ["Schichten", String(i.schichten)],
  ];
  $("stats").innerHTML = zeilen.map(([k, v]) => `<span>${k}</span><span>${esc(v)}</span>`).join("");
  $("ergebnis").hidden = false;
  $("speichern").hidden = false;
}

$("speichern").addEventListener("click", async () => {
  if (!ergebnis) return;
  const name = (objekte.length === 1 ? objekte[0].name : "platte").replace(/[^\p{L}\p{N}_-]+/gu, "_");
  const ziel = await save({ defaultPath: `${name}.gcode`, filters: [{ name: "G-Code", extensions: ["gcode"] }] });
  if (!ziel) return;
  try {
    await invoke("gcode_speichern", { quelle: ergebnis.gcode, ziel });
    status(`Gespeichert: ${ziel}`, "info");
  } catch (e) {
    status(`Speichern fehlgeschlagen: ${e}`);
  }
});

// ------------------------------------------------------------------ Modus & Vorschau

function setzeModus(m: "vorbereiten" | "vorschau"): void {
  if (m === "vorschau" && !schichten.length) return;
  modus = m;
  viewer.setzeModus(m);
  $("tVor").classList.toggle("on", m === "vorbereiten");
  $("tVorschau").classList.toggle("on", m === "vorschau");
  $("tVor").setAttribute("aria-selected", String(m === "vorbereiten"));
  $("tVorschau").setAttribute("aria-selected", String(m === "vorschau"));
  const vorschau = m === "vorschau";
  $("lw").hidden = !vorschau;
  $("hw").hidden = !vorschau;
  $("leg").hidden = !vorschau;
  $("etb").hidden = vorschau;
  zeigeAuswahl();
  if (vorschau) {
    const ls = $<HTMLInputElement>("ls");
    ls.max = String(schichten.length - 1);
    ls.value = ls.max;
    const lu = $<HTMLInputElement>("lu");
    lu.max = ls.max;
    lu.value = "0";
    $<HTMLInputElement>("hs").value = "1000";
    zeigeLegende();
    schichtGeaendert();
  } else {
    $("lbl").textContent = "";
  }
}

function schichtGeaendert(): void {
  const ls = $<HTMLInputElement>("ls");
  const lu = $<HTMLInputElement>("lu");
  const hs = $<HTMLInputElement>("hs");
  const letzte = Math.max(0, schichten.length - 1);
  let bis = Math.min(letzte, Math.max(0, Number(ls.value) || 0));
  let von = Math.min(letzte, Math.max(0, Number(lu.value) || 0));
  ls.value = String(bis);
  lu.value = String(von);
  if (von > bis) {
    // Griffe dürfen sich nicht überholen: der bewegte schiebt den anderen.
    if (document.activeElement === $("dhU")) bis = von;
    else von = bis;
    ls.value = String(bis);
    lu.value = String(von);
  }
  const anteil = Number(hs.value) / 1000;
  viewer.zeigeBereich3(von, bis, anteil);
  const n = Math.max(1, schichten.length - 1);
  const po = schichten.length > 1 ? (bis / n) * 100 : 100;
  const pu = schichten.length > 1 ? (von / n) * 100 : 0;
  $("dhO").style.bottom = `${po}%`;
  $("dhU").style.bottom = `${pu}%`;
  $("drb").style.bottom = `${pu}%`;
  $("drb").style.top = `${100 - po}%`;
  hs.style.setProperty("--p", `${anteil * 100}%`);
  const l = schichten[bis];
  if (l) {
    $("lbl").textContent = von > 0
      ? `Schicht ${von + 1}–${bis + 1} / ${schichten.length} · ${zahl(schichten[von].z, 2)}–${zahl(l.z, 2)} mm`
      : `Schicht ${bis + 1} / ${schichten.length} · ${zahl(l.z, 2)} mm`;
  }
}

const ausgeblendeteTypen = new Set<number>();

function zeit(s: number): string {
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sek = Math.round(s % 60);
  return h ? `${h}:${String(m).padStart(2, "0")}:${String(sek).padStart(2, "0")}` : `${m}:${String(sek).padStart(2, "0")}`;
}

function zeigeLegende(): void {
  const box = $("legInhalt");
  box.replaceChildren();
  const lg = viewer.legende();
  if (!lg) return;
  const gesamt = lg.typen.reduce((a, t) => a + t.zeit, 0) || 1;
  if (lg.schema === "typ") {
    const tab = document.createElement("div");
    tab.className = "vlt";
    for (const t of lg.typen) {
      const aus = ausgeblendeteTypen.has(t.typ);
      const i = document.createElement("i");
      i.style.background = TYP_FARBEN[t.typ];
      const n = document.createElement("span");
      n.textContent = TYP_NAMEN[t.typ];
      n.title = "Klicken zum Aus- oder Einblenden";
      if (aus) n.className = "aus";
      const z = document.createElement("em");
      z.textContent = zeit(t.zeit);
      const pz = document.createElement("b");
      pz.textContent = `${Math.round((t.zeit / gesamt) * 100)} %`;
      n.addEventListener("click", () => {
        if (ausgeblendeteTypen.has(t.typ)) ausgeblendeteTypen.delete(t.typ);
        else ausgeblendeteTypen.add(t.typ);
        viewer.schalteTyp(t.typ, !ausgeblendeteTypen.has(t.typ));
        zeigeLegende();
      });
      tab.append(i, n, z, pz);
    }
    box.append(tab);
    const h = document.createElement("p");
    h.className = "chint";
    h.textContent = "Zeiten aus Länge und Geschwindigkeit geschätzt (ohne Beschleunigung).";
    box.append(h);
  } else {
    const [name, einheit] = SCHEMA_NAMEN[lg.schema];
    const v = document.createElement("div");
    v.className = "vlv";
    v.style.background = `linear-gradient(to right, ${VERLAUF.join(", ")})`;
    const z = document.createElement("div");
    z.className = "vlz";
    const f = (x: number) => (lg.schema === "width" || lg.schema === "height" ? zahl(x, 2) : zahl(x, x < 10 ? 1 : 0));
    z.innerHTML = `<span>${f(lg.min)} ${einheit}</span><span>${name}</span><span>${f(lg.max)} ${einheit}</span>`;
    box.append(v, z);
  }
}

$<HTMLSelectElement>("schema").addEventListener("change", (e) => {
  viewer.setzeFarbschema((e.target as HTMLSelectElement).value as Farbschema);
  zeigeLegende();
});
$<HTMLInputElement>("travel").addEventListener("change", (e) => viewer.zeigeLeerfahrten((e.target as HTMLInputElement).checked));

$("tVor").addEventListener("click", () => {
  schliesseBibliothek();
  setzeModus("vorbereiten");
});
$("tVorschau").addEventListener("click", () => {
  schliesseBibliothek();
  setzeModus("vorschau");
});
$("ls").addEventListener("input", () => {
  $<HTMLInputElement>("hs").value = "1000";
  schichtGeaendert();
});
$("lu").addEventListener("input", schichtGeaendert);

// Doppelregler für den Schichtbereich (eigene Griffe; WebKit zeichnet senkrechte Regler unzuverlässig).
{
  const bahn = $("dr");
  const wert = (e: PointerEvent) => {
    const r = bahn.getBoundingClientRect();
    const t = 1 - (e.clientY - r.top) / r.height;
    return Math.round(Math.min(1, Math.max(0, t)) * Math.max(0, schichten.length - 1));
  };
  const setze = (id: "ls" | "lu", v: number) => {
    $<HTMLInputElement>(id).value = String(v);
    if (id === "ls") $<HTMLInputElement>("hs").value = "1000";
    (document.activeElement as HTMLElement | null)?.blur?.();
    $(id === "ls" ? "dhO" : "dhU").focus();
    schichtGeaendert();
  };
  let zieht: "ls" | "lu" | null = null;
  bahn.addEventListener("pointerdown", (e) => {
    const v = wert(e);
    const o = Number($<HTMLInputElement>("ls").value), u = Number($<HTMLInputElement>("lu").value);
    // Griff anfassen oder den näheren zur Klickstelle holen.
    zieht = e.target === $("dhU") ? "lu" : e.target === $("dhO") ? "ls" : Math.abs(v - u) < Math.abs(v - o) ? "lu" : "ls";
    bahn.setPointerCapture(e.pointerId);
    setze(zieht, v);
  });
  bahn.addEventListener("pointermove", (e) => zieht && setze(zieht, wert(e)));
  const ende = () => (zieht = null);
  bahn.addEventListener("pointerup", ende);
  bahn.addEventListener("pointercancel", ende);
  $("dhU").addEventListener("keydown", (e) => {
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
    e.preventDefault();
    e.stopPropagation();
    setze("lu", Math.max(0, Number($<HTMLInputElement>("lu").value) + (e.key === "ArrowUp" ? 1 : -1)));
  });
}
$("hs").addEventListener("input", schichtGeaendert);
window.addEventListener("keydown", (e) => {
  if (modus !== "vorschau" || (e.target as HTMLElement).tagName === "INPUT") return;
  const ls = $<HTMLInputElement>("ls");
  if (e.key === "ArrowUp" || e.key === "ArrowDown") {
    ls.value = String(Number(ls.value) + (e.key === "ArrowUp" ? 1 : -1));
    $<HTMLInputElement>("hs").value = "1000";
    schichtGeaendert();
    e.preventDefault();
  }
});

// ------------------------------------------------------------------ Darstellung

function setzeTheme(t: string): void {
  if (t === "system") document.documentElement.removeAttribute("data-theme");
  else document.documentElement.setAttribute("data-theme", t);
  localStorage.setItem("nexus.theme", t);
  for (const b of document.querySelectorAll<HTMLElement>("[data-th]")) b.setAttribute("aria-checked", String(b.dataset.th === t));
  viewer.aktualisiereFarben();
}
const themeMenu = $("themeMenu");
$("themeBtn").addEventListener("click", (e) => {
  e.stopPropagation();
  themeMenu.hidden = !themeMenu.hidden;
  $("themeBtn").setAttribute("aria-expanded", String(!themeMenu.hidden));
});
document.addEventListener("click", () => (themeMenu.hidden = true));
for (const b of document.querySelectorAll<HTMLElement>("[data-th]")) b.addEventListener("click", () => setzeTheme(b.dataset.th!));
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => viewer.aktualisiereFarben());
setzeTheme(localStorage.getItem("nexus.theme") ?? "system");

// ------------------------------------------------------------------ Start

async function start(): Promise<void> {
  zeigeModelle();
  zeigeAuswahl();
  aktualisiereKnopf();
  if (!imTauri) {
    status("Browser-Modus: Laden und Slicen sind nur in der Desktop-App möglich.", "info");
    return;
  }
  $("version").textContent = await invoke<string>("app_info");
  const sch = await schema();
  stand = new Profilstand(sch);
  fenster = new Einstellungsfenster(stand, sch);
  kalibrierung = new Kalibrierfenster({ stand: () => stand, legeTestplatteAn, status });
  let letztesBett = "";
  stand.onFehler = (t) => status(t);
  stand.onAenderung = () => {
    kalibrierung?.aktualisiere();
    const b = bettMass();
    const sig = `${b.w}x${b.d}x${b.h}`;
    if (sig !== letztesBett && stand?.aktiv?.basisWerte) {
      letztesBett = sig;
      viewer.setzeBett(b.w, b.d, b.h);
      viewer.ansichtZuruecksetzen();
    }
    zeigeProfile();
    zeigeFilament();
    zeigeProzess();
    fenster?.aktualisiere();
    pruefePlatte();
    verwerfeErgebnis(true);
  };
  await Promise.all([zeigeEngine(), ladeProfile().catch((e) => status(`Profile konnten nicht geladen werden: ${e}`))]);

  const startDateien = await invoke<string[]>("startdateien");
  if (startDateien.length) await ladeDateien(startDateien);
  if (startDateien.length && (await invoke<boolean>("test_autoslice"))) await slicen();
  const testFenster = await invoke<string | null>("test_fenster");
  if (testFenster === "drucker") druckerWahl.oeffne();
  else if (testFenster?.startsWith("vorschau-")) {
    setTimeout(async () => {
      await slicen();
      const sel = $<HTMLSelectElement>("schema");
      sel.value = testFenster.slice(9);
      sel.dispatchEvent(new Event("change"));
      const tr = $<HTMLInputElement>("travel");
      tr.checked = true;
      tr.dispatchEvent(new Event("change"));
      $<HTMLInputElement>("lu").value = String(Math.round(schichten.length * 0.3));
      $<HTMLInputElement>("ls").value = String(Math.round(schichten.length * 0.55));
      schichtGeaendert();
      viewer.naheAnsicht();
    }, 1500);
  } else if (testFenster?.startsWith("bibliothek:")) {
    setTimeout(async () => {
      await zeigeBibliothek();
      await bibLage("zeigen", testFenster.slice(11));
    }, 1500);
  } else if (testFenster?.startsWith("karte-")) {
    // karte-k3 | karte-k2f | karte-k2 …: diese Karte aufklappen
    setTimeout(() => (document.querySelector(`#${testFenster.slice(6)} .hd`) as HTMLButtonElement)?.click(), 2500);
  } else if (testFenster?.startsWith("kalibrieren")) {
    // kalibrieren | kalibrieren-grob | kalibrieren-grob-wahl
    setTimeout(async () => {
      for (let i = 0; i < 40 && !stand?.aktiv?.basisWerte; i++) await new Promise((r) => setTimeout(r, 250));
      $("kalibrieren").click();
      if (testFenster.includes("grob")) {
        (document.querySelector("#kGrob") as HTMLButtonElement).click();
        await new Promise((r) => setTimeout(r, 2500));
        if (testFenster.endsWith("wahl")) (document.querySelector('.kfeld[data-i="5"]') as HTMLButtonElement)?.click();
        if (testFenster.endsWith("slice")) await slicen();
      }
    }, 1500);
  } else if (testFenster === "mehrfach") {
    setTimeout(async () => {
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "a", ctrlKey: true, bubbles: true }));
      await kopiereAuswahl();
    }, 1500);
  } else if (testFenster?.startsWith("platten")) {
    setTimeout(async () => {
      if (objekte.length < 2) return;
      const zweites = objekte[1];
      waehle(zweites.id);
      neuePlatte();
      // Zweites Modell auf Platte 2 verschieben (wie über das Auswahlfeld).
      merke();
      zweites.platte = 1;
      viewer.setzeSichtbar(new Set(auf().map((o) => o.id)));
      nachAenderung();
      if (testFenster === "platten-slicen") await alleSlicen();
      else {
        await wechslePlatte(0);
        const a = objekte[0];
        waehle(a.id);
      }
    }, 1500);
  } else if (testFenster?.startsWith("malen")) {
    setTimeout(async () => {
      const o = objekte[0];
      if (!o) return;
      waehle(o.id);
      setzeWerkzeug("stuetzen");
      $<HTMLButtonElement>("mUeber").click();
      if (testFenster === "malen-slicen") {
        $<HTMLButtonElement>("mAn")?.click();
        await slicen();
      }
    }, 1500);
  } else if (testFenster?.startsWith("hoehe")) {
    setTimeout(async () => {
      const o = objekte[0];
      if (!o) return;
      waehle(o.id);
      fuegeBereichHinzu(o);
      if (testFenster === "hoehe-bereich") return;
      setzeWerkzeug("schichthoehe");
      $<HTMLButtonElement>("vAdapt").click();
      await new Promise((r) => setTimeout(r, 1500));
      if (testFenster === "hoehe-slicen") await slicen();
    }, 1500);
  } else if (testFenster?.startsWith("schneiden")) {
    setTimeout(async () => {
      const o = objekte[0];
      if (!o) return;
      waehle(o.id);
      if (testFenster === "schneiden") dreheUm("x", 30);
      setzeWerkzeug("schneiden");
      setzeSchnittZ(12);
      if (testFenster === "schneiden-ausfuehren") {
        await schneide();
        await slicen();
      }
    }, 1500);
  } else if (testFenster?.startsWith("teile")) {
    // Testschalter: Modifier (100 % Füllung) und negativer Zylinder am ersten Objekt.
    setTimeout(async () => {
      const o = objekte[0];
      if (!o) return;
      await fuegeTeilHinzu(o, "modifier_part", "wuerfel");
      const m = o.teile[0];
      m.einstellungen.sparse_infill_density = "100%";
      m.lage.z = 5;
      viewer.setzeTeilLage(m.uid, m.lage);
      await fuegeTeilHinzu(o, "negative_part", "zylinder");
      await fuegeTeilHinzu(o, "support_blocker", "kugel");
      const k = o.teile[2];
      k.lage.x = 12;
      viewer.setzeTeilLage(k.uid, k.lage);
      waehle(o.id, m.uid);
      if (testFenster === "teile-slicen") slicen();
      else if (testFenster === "teile-projekt") {
        await invoke("projekt_speichern", { pfad: "/tmp/nexus-test-projekt.3mf", objekte: plattenDaten(objekte, true), zustand: projektDaten() });
        for (const x of objekte) viewer.entferneModell(x.id);
        objekte = [];
        nachAenderung();
        await oeffneProjekt("/tmp/nexus-test-projekt.3mf", true);
        await slicen();
      }
      else if (testFenster === "teile-menue") teilMenue.oeffne(o, document.querySelector<HTMLElement>("#modelle .tile")!);
      else oeffneTeilEinstellungen(o, m);
    }, 1500);
  } else if (testFenster?.startsWith("objekt")) {
    // Testschalter: erstes Objekt mit eigener Einstellung, gedreht, Objektfenster bzw. Griff offen.
    setTimeout(() => {
      const o = objekte[0];
      if (!o) return;
      o.einstellungen.wall_loops = "4";
      dreheUm("x", 90);
      if (testFenster === "objekt") oeffneObjektEinstellungen(o);
      else if (testFenster === "objekt-slicen") slicen();
      else setzeWerkzeug(testFenster.endsWith("drehen") ? "drehen" : "verschieben");
      zeigeModelle();
    }, 1500);
  } else if (testFenster) setTimeout(() => fenster?.oeffne(testFenster as Art), 1500);

  const stage = $("stage");
  await getCurrentWebview().onDragDropEvent((e) => {
    if (e.payload.type === "enter" || e.payload.type === "over") stage.classList.add("drop");
    else if (e.payload.type === "leave") stage.classList.remove("drop");
    else if (e.payload.type === "drop") {
      stage.classList.remove("drop");
      if (!beschaeftigt) ladeDateien(e.payload.paths);
    }
  });
}

start();
