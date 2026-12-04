// Nexus Slicer – Oberfläche: Profile, Modelle auf der Platte, Slicen, Vorschau.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open, save } from "@tauri-apps/plugin-dialog";
import { Lage, Schicht, TYP_FARBEN, TYP_NAMEN, Viewer } from "./viewer";
import {
  Art, Basis, Einstellungsfenster, Katalog, KatalogEintrag, Profilstand, anzeigeWert, katalog, passende, schema,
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
}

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
let engine: EngineStatus | null = null;
let objekte: PlattenObjekt[] = [];
let auswahl: number | null = null;
let ergebnis: SliceAntwort | null = null;
let schichten: Schicht[] = [];
let beschaeftigt = false;
let modus: "vorbereiten" | "vorschau" = "vorbereiten";

const zahl = (v: number, stellen = 1) => v.toLocaleString("de-DE", { maximumFractionDigits: stellen, minimumFractionDigits: 0 });
/** Druckbett des aktiven Profils (bis Orca geantwortet hat: Standardwerte). */
const bettMass = () => (stand?.aktiv?.basisWerte ? stand.bett() : { w: 235, d: 235, h: 250, x0: 0, y0: 0 });

function status(text: string, art: "fehler" | "info" = "fehler"): void {
  const s = $("status");
  s.textContent = text;
  s.className = art === "info" ? "info" : "";
}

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

function kachel(html: string, gedrueckt: boolean, klick: () => void, extraKlasse = ""): HTMLButtonElement {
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

/** Kurzübersicht der wichtigsten Werte; ein Klick öffnet das Einstellungsfenster. */
function zeigeWerte(): void {
  const kv = $("werte");
  if (!stand?.aktiv?.basisWerte) {
    kv.innerHTML = `<span>Werte</span><span>werden geladen …</span>`;
    return;
  }
  const s = stand.schema;
  const zeilen: [string, string][] = [
    ["layer_height", "Schichthöhe"],
    ["wall_loops", "Wände"],
    ["sparse_infill_density", "Infill"],
    ["sparse_infill_pattern", "Füllmuster"],
    ["enable_support", "Stützstrukturen"],
    ["brim_type", "Rand (Brim)"],
    ["nozzle_temperature", "Düsentemperatur"],
  ];
  kv.innerHTML = zeilen
    .map(([k, l]) => `<span>${l}${stand!.geaendert(k) ? " •" : ""}</span><span>${esc(anzeigeWert(s.optionen[k], stand!.wert(k)))}</span>`)
    .join("");
  const n = stand.anzahlAenderungen("prozess");
  $("werteHinweis").textContent = n ? `${n} eigene ${n === 1 ? "Änderung" : "Änderungen"} gegenüber „${stand.aktiv.basis.prozess}“` : "";
}

$("alleEinstellungen").addEventListener("click", () => fenster?.oeffne("prozess"));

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

// ------------------------------------------------------------------ 2 Modell

function zeigeModelle(): void {
  const box = $("modelle");
  box.replaceChildren();
  if (!objekte.length) {
    const p = document.createElement("div");
    p.className = "empty";
    p.textContent = "Noch kein Modell auf der Platte.";
    box.append(p);
  }
  for (const o of objekte) {
    const g = o.groesse.map((v) => v * o.lage.skalierung);
    box.append(kachel(`${ICON_MODELL}<b>${esc(o.name)}</b><small>${zahl(g[0], 0)}×${zahl(g[1], 0)}×${zahl(g[2], 0)}</small>`, o.id === auswahl, () => waehle(o.id)));
  }
  box.append(kachel(`${ICON_PLUS}<b>Modell hinzufügen …</b>`, false, waehleDateien, "add"));
  $("k2n").textContent = objekte.length > 1 ? `${objekte.length} Modelle` : "";
  $("k2t").textContent = objekte.length === 1 ? objekte[0].name : "Modell";
  $("k2").classList.toggle("done", objekte.length > 0);
  $("leer").hidden = objekte.length > 0;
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
  for (const pfad of modelle) {
    try {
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

async function setzeAufPlatte(info: ModellInfo, vorlage?: Lage): Promise<void> {
  const daten = await invoke<ArrayBuffer>("modell_geometrie", { id: info.id });
  const lage: Lage = vorlage ? { ...vorlage } : { x: 0, y: 0, drehung: 0, skalierung: 1 };
  const obj: PlattenObjekt = { ...info, lage };
  objekte.push(obj);
  viewer.fuegeModellHinzu(info.id, new Float32Array(daten), lage);
  freiePosition(obj);
  waehle(info.id);
  zeigeModelle();
  pruefePlatte();
  verwerfeErgebnis();
}

/** Halbe Ausdehnung des gedrehten, skalierten Grundrisses. */
function halbmass(o: PlattenObjekt): [number, number] {
  const r = (o.lage.drehung * Math.PI) / 180;
  const c = Math.abs(Math.cos(r));
  const s = Math.abs(Math.sin(r));
  const w = o.groesse[0] * o.lage.skalierung;
  const d = o.groesse[1] * o.lage.skalierung;
  return [(w * c + d * s) / 2, (w * s + d * c) / 2];
}

/** Sucht spiralförmig um die Bettmitte einen freien Platz (5 mm Abstand). */
function freiePosition(o: PlattenObjekt): void {
  const { w: bw, d: bd } = bettMass();
  const [hw, hd] = halbmass(o);
  const andere = objekte.filter((x) => x !== o);
  const abstand = 5;
  const frei = (cx: number, cy: number) =>
    cx - hw >= 0 && cy - hd >= 0 && cx + hw <= bw && cy + hd <= bd &&
    andere.every((q) => {
      const [qw, qd] = halbmass(q);
      return cx + hw + abstand <= q.lage.x - qw || cx - hw - abstand >= q.lage.x + qw || cy + hd + abstand <= q.lage.y - qd || cy - hd - abstand >= q.lage.y + qd;
    });
  for (let r = 0; r < Math.max(bw, bd); r += 5) {
    const n = Math.max(1, Math.round((2 * Math.PI * r) / 5));
    for (let i = 0; i < n; i++) {
      const a = (i / n) * 2 * Math.PI;
      const cx = bw / 2 + r * Math.cos(a);
      const cy = bd / 2 + r * Math.sin(a);
      if (frei(cx, cy)) {
        o.lage.x = Math.round(cx * 10) / 10;
        o.lage.y = Math.round(cy * 10) / 10;
        viewer.setzeLage(o.id, o.lage);
        return;
      }
    }
  }
  o.lage.x = bw / 2;
  o.lage.y = bd / 2;
  viewer.setzeLage(o.id, o.lage);
}

/** Reihenweise anordnen und als Block auf dem Bett zentrieren. */
function anordnen(): void {
  if (!objekte.length) return;
  const { w: bw, d: bd } = bettMass();
  const abstand = 5;
  const sortiert = [...objekte].sort((a, b) => halbmass(b)[1] - halbmass(a)[1]);
  const reihen: { teile: PlattenObjekt[]; breite: number; tiefe: number }[] = [];
  let reihe = { teile: [] as PlattenObjekt[], breite: 0, tiefe: 0 };
  for (const o of sortiert) {
    const [hw, hd] = halbmass(o);
    const w = hw * 2;
    if (reihe.teile.length && reihe.breite + abstand + w > bw) {
      reihen.push(reihe);
      reihe = { teile: [], breite: 0, tiefe: 0 };
    }
    reihe.breite += (reihe.teile.length ? abstand : 0) + w;
    reihe.tiefe = Math.max(reihe.tiefe, hd * 2);
    reihe.teile.push(o);
  }
  reihen.push(reihe);
  const gesamtTiefe = reihen.reduce((s, r) => s + r.tiefe, 0) + abstand * (reihen.length - 1);
  let y = bd / 2 + gesamtTiefe / 2;
  for (const r of reihen) {
    let x = bw / 2 - r.breite / 2;
    const mitteY = y - r.tiefe / 2;
    for (const o of r.teile) {
      const [hw] = halbmass(o);
      o.lage.x = Math.round((x + hw) * 10) / 10;
      o.lage.y = Math.round(mitteY * 10) / 10;
      viewer.setzeLage(o.id, o.lage);
      x += hw * 2 + abstand;
    }
    y -= r.tiefe + abstand;
  }
  nachAenderung();
}

/** Prüft, ob alle Modelle in den Bauraum passen; markiert Ausreißer rot. */
function pruefePlatte(): boolean {
  const { w: bw, d: bd, h } = bettMass();
  const schlecht = new Set<number>();
  for (const o of objekte) {
    const u = viewer.umriss(o.id);
    if (!u) continue;
    if (u.min.x < -0.01 || u.min.y < -0.01 || u.max.x > bw + 0.01 || u.max.y > bd + 0.01 || u.max.z > h + 0.01) schlecht.add(o.id);
  }
  viewer.markiereUngueltig(schlecht);
  const o = objekte.find((x) => x.id === auswahl);
  $("eWarn").textContent = o && schlecht.has(o.id) ? "außerhalb des Bauraums" : "";
  return schlecht.size === 0;
}

function waehle(id: number | null): void {
  auswahl = id;
  viewer.waehle(id);
  zeigeAuswahl();
  zeigeModelle();
}

function zeigeAuswahl(): void {
  const o = objekte.find((x) => x.id === auswahl);
  $("epop").hidden = !o || modus !== "vorbereiten";
  for (const b of ["bRotL", "bRotR", "bDup", "bDel"]) $<HTMLButtonElement>(b).disabled = !o;
  $<HTMLButtonElement>("bArr").disabled = !objekte.length;
  if (!o) return;
  $("eName").textContent = o.name;
  const setze = (id: string, v: number) => {
    const el = $<HTMLInputElement>(id);
    if (document.activeElement !== el) el.value = String(Math.round(v * 10) / 10);
  };
  setze("eX", o.lage.x);
  setze("eY", o.lage.y);
  setze("eR", o.lage.drehung);
  setze("eS", o.lage.skalierung * 100);
  pruefePlatte();
}

function nachAenderung(): void {
  zeigeAuswahl();
  zeigeModelle();
  pruefePlatte();
  verwerfeErgebnis();
}

function aendereAuswahl(f: (o: PlattenObjekt) => void): void {
  const o = objekte.find((x) => x.id === auswahl);
  if (!o || beschaeftigt) return;
  f(o);
  o.lage.drehung = ((o.lage.drehung % 360) + 360) % 360;
  viewer.setzeLage(o.id, o.lage);
  nachAenderung();
}

function entferneAuswahl(): void {
  const o = objekte.find((x) => x.id === auswahl);
  if (!o || beschaeftigt) return;
  objekte = objekte.filter((x) => x !== o);
  viewer.entferneModell(o.id);
  invoke("modell_entfernen", { id: o.id });
  waehle(objekte.length ? objekte[objekte.length - 1].id : null);
  nachAenderung();
}

async function kopiereAuswahl(): Promise<void> {
  const o = objekte.find((x) => x.id === auswahl);
  if (!o || beschaeftigt) return;
  const info = await invoke<ModellInfo>("modell_kopieren", { id: o.id });
  await setzeAufPlatte(info, o.lage);
}

viewer.onAuswahl = (id) => waehle(id);
viewer.onVerschieben = (id, x, y) => {
  const o = objekte.find((q) => q.id === id);
  if (!o) return;
  o.lage.x = x;
  o.lage.y = y;
  zeigeAuswahl();
};
viewer.onVerschiebenEnde = () => nachAenderung();

for (const [id, feld] of [["eX", "x"], ["eY", "y"], ["eR", "drehung"]] as const) {
  $<HTMLInputElement>(id).addEventListener("change", (e) => {
    const v = parseFloat((e.target as HTMLInputElement).value.replace(",", "."));
    if (Number.isFinite(v)) aendereAuswahl((o) => (o.lage[feld] = v));
  });
}
$<HTMLInputElement>("eS").addEventListener("change", (e) => {
  const v = parseFloat((e.target as HTMLInputElement).value.replace(",", "."));
  if (Number.isFinite(v) && v > 0) aendereAuswahl((o) => (o.lage.skalierung = v / 100));
});
$("bAdd").addEventListener("click", waehleDateien);
$("bRotL").addEventListener("click", () => aendereAuswahl((o) => (o.lage.drehung += 90)));
$("bRotR").addEventListener("click", () => aendereAuswahl((o) => (o.lage.drehung -= 90)));
$("bDup").addEventListener("click", kopiereAuswahl);
$("bArr").addEventListener("click", () => !beschaeftigt && anordnen());
$("bDel").addEventListener("click", entferneAuswahl);

window.addEventListener("keydown", (e) => {
  if ((e.target as HTMLElement).tagName === "INPUT") return;
  if (e.key === "Delete" || e.key === "Backspace") entferneAuswahl();
  else if (e.key === "Escape") waehle(null);
});

// ------------------------------------------------------------------ Slicen

const go = $<HTMLButtonElement>("go");

function verwerfeErgebnis(): void {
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
  if (!objekte.length) return wackeln("Bitte zuerst ein Modell auf die Platte legen.", "k2");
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
      objekte: objekte.map((o) => ({ id: o.id, platzierung: o.lage })),
      profil: p.pfad,
    });
    go.textContent = "Vorschau wird geladen …";
    const daten = await invoke<ArrayBuffer>("gcode_vorschau", { pfad: antwort.gcode });
    schichten = viewer.setzeVorschau(daten);
    ergebnis = antwort;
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
    $<HTMLInputElement>("hs").value = "1000";
    zeigeLegende();
    schichtGeaendert();
  } else {
    $("lbl").textContent = "";
  }
}

function schichtGeaendert(): void {
  const ls = $<HTMLInputElement>("ls");
  const hs = $<HTMLInputElement>("hs");
  const i = Number(ls.value);
  const anteil = Number(hs.value) / 1000;
  viewer.zeigeBis(i, anteil);
  ls.style.setProperty("--p", `${schichten.length > 1 ? (i / (schichten.length - 1)) * 100 : 100}%`);
  hs.style.setProperty("--p", `${anteil * 100}%`);
  const l = schichten[i];
  if (l) $("lbl").textContent = `Schicht ${i + 1} / ${schichten.length} · ${zahl(l.z, 2)} mm`;
}

function zeigeLegende(): void {
  const leg = $("leg");
  leg.replaceChildren();
  for (const t of viewer.vorhandeneTypen()) {
    const s = document.createElement("span");
    s.innerHTML = `<i style="background:${TYP_FARBEN[t]}"></i>${TYP_NAMEN[t]}`;
    s.title = "Klicken zum Aus- oder Einblenden";
    s.addEventListener("click", () => {
      const aus = s.classList.toggle("aus");
      viewer.schalteTyp(t, !aus);
    });
    leg.append(s);
  }
}

$("tVor").addEventListener("click", () => setzeModus("vorbereiten"));
$("tVorschau").addEventListener("click", () => setzeModus("vorschau"));
$("ls").addEventListener("input", () => {
  $<HTMLInputElement>("hs").value = "1000";
  schichtGeaendert();
});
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
  let letztesBett = "";
  stand.onFehler = (t) => status(t);
  stand.onAenderung = () => {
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
    verwerfeErgebnis();
  };
  await Promise.all([zeigeEngine(), ladeProfile().catch((e) => status(`Profile konnten nicht geladen werden: ${e}`))]);

  const startDateien = await invoke<string[]>("startdateien");
  if (startDateien.length) await ladeDateien(startDateien);
  if (startDateien.length && (await invoke<boolean>("test_autoslice"))) await slicen();
  const testFenster = await invoke<string | null>("test_fenster");
  if (testFenster === "drucker") druckerWahl.oeffne();
  else if (testFenster) setTimeout(() => fenster?.oeffne(testFenster as Art), 1500);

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
