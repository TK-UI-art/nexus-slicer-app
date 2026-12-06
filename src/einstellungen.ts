// Orca-Einstellungen: Schema, aktives Profil (Basiswerte + eigene Änderungen) und das Einstellungsfenster.

import { invoke } from "@tauri-apps/api/core";

// ------------------------------------------------------------------ Schema & Katalog

export type Art = "maschine" | "prozess" | "filament";
const ART_SCHEMA: Record<Art, "machine" | "process" | "filament"> = { maschine: "machine", prozess: "process", filament: "filament" };

export interface OptionDef {
  typ: string; // Float, Floats, Int, Ints, Bool, Bools, Percent, Percents, FloatOrPercent, FloatsOrPercents, Enum, String, Strings, Points …
  label: string;
  label_de: string;
  voll_de?: string;
  hilfe_de?: string;
  kategorie?: string;
  einheit?: string;
  min?: number;
  max?: number;
  modus: "einfach" | "erweitert" | "entwickler";
  werte?: [string, string][];
  mehrzeilig?: boolean;
  gui?: string;
  nurlesen?: boolean;
  nullable?: boolean;
}

export interface Gruppe {
  gruppe: string;
  gruppe_de: string;
  optionen: string[];
}
export interface Seite {
  seite: string;
  seite_de: string;
  gruppen: Gruppe[];
}
export interface Schema {
  orca_version: string;
  optionen: Record<string, OptionDef>;
  /** Optionen je Profilart; `objekt` = was Orca pro Objekt überschreiben lässt. */
  arten: Record<"machine" | "process" | "filament" | "objekt", string[]>;
  seiten: Record<"machine" | "process" | "filament", Seite[]>;
}

export interface KatalogDrucker {
  name: string;
  hersteller: string;
  modell: string;
  duese: string;
  standard_prozess: string;
  standard_filament: string;
}
export interface KatalogEintrag {
  name: string;
  hersteller: string;
  drucker: number[];
  bedingung?: boolean;
  typ?: string;
  schicht?: string;
}
export interface Katalog {
  drucker: KatalogDrucker[];
  prozesse: KatalogEintrag[];
  filamente: KatalogEintrag[];
}

export interface Basis {
  maschine: string;
  prozess: string;
  filament: string;
}
export type Aenderungen = Record<Art, Record<string, unknown>>;

let schemaCache: Schema | null = null;
let katalogCache: Katalog | null = null;

export async function schema(): Promise<Schema> {
  if (!schemaCache) schemaCache = JSON.parse(await invoke<string>("orca_einstellungen")) as Schema;
  return schemaCache;
}

export async function katalog(): Promise<Katalog> {
  if (!katalogCache) katalogCache = JSON.parse(await invoke<string>("orca_katalog")) as Katalog;
  return katalogCache;
}

export function artVon(s: Schema, key: string): Art | null {
  for (const a of ["prozess", "filament", "maschine"] as Art[]) if (s.arten[ART_SCHEMA[a]].includes(key)) return a;
  return null;
}

/** Prozesse und Filamente, die zu einem Drucker passen (ausdrücklich genannte zuerst). */
export function passende(k: Katalog, liste: KatalogEintrag[], drucker: string): KatalogEintrag[] {
  const i = k.drucker.findIndex((d) => d.name === drucker);
  const genannt = liste.filter((e) => i >= 0 && e.drucker.includes(i));
  const allgemein = liste.filter((e) => !e.drucker.length && !e.bedingung);
  return genannt.length ? [...genannt, ...allgemein] : allgemein;
}

// ------------------------------------------------------------------ Aktives Profil

export interface AktivesProfil {
  pfad: string;
  name: string;
  basis: Basis;
  aenderungen: Aenderungen;
  basisWerte: Record<string, unknown> | null;
}

const gleich = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

export class Profilstand {
  aktiv: AktivesProfil | null = null;
  private speicherTimer = 0;
  /** Nach jeder Änderung (Werte, Basis, Profilwechsel). */
  onAenderung: (grund: "wert" | "basis" | "profil") => void = () => {};
  onFehler: (text: string) => void = () => {};

  constructor(public schema: Schema) {}

  async lade(pfad: string): Promise<void> {
    const d = await invoke<{ name: string; basis: Basis; aenderungen: Aenderungen }>("profil_details", { pfad });
    this.aktiv = { pfad, name: d.name, basis: d.basis, aenderungen: d.aenderungen, basisWerte: null };
    this.onAenderung("profil");
    await this.ladeBasis();
  }

  /** Lässt Orca die Basisprofile auflösen (zwischengespeichert). */
  async ladeBasis(): Promise<void> {
    const a = this.aktiv;
    if (!a) return;
    try {
      const werte = await invoke<Record<string, unknown>>("orca_basis", { basis: a.basis });
      if (this.aktiv === a) {
        a.basisWerte = werte;
        this.onAenderung("basis");
      }
    } catch (e) {
      this.onFehler(`Orca-Profile konnten nicht aufgelöst werden: ${e}`);
    }
  }

  wert(key: string): unknown {
    const a = this.aktiv;
    if (!a) return undefined;
    const art = artVon(this.schema, key);
    if (art && key in a.aenderungen[art]) return a.aenderungen[art][key];
    return a.basisWerte?.[key];
  }

  basisWert(key: string): unknown {
    return this.aktiv?.basisWerte?.[key];
  }

  geaendert(key: string): boolean {
    const a = this.aktiv;
    const art = artVon(this.schema, key);
    return !!a && !!art && key in a.aenderungen[art];
  }

  anzahlAenderungen(art: Art): number {
    return this.aktiv ? Object.keys(this.aktiv.aenderungen[art]).length : 0;
  }

  setze(key: string, wert: unknown): void {
    const a = this.aktiv;
    const art = artVon(this.schema, key);
    if (!a || !art) return;
    if (a.basisWerte && gleich(wert, a.basisWerte[key])) delete a.aenderungen[art][key];
    else a.aenderungen[art][key] = wert;
    this.planeSpeichern();
    this.onAenderung("wert");
  }

  zuruecksetzen(key: string): void {
    const a = this.aktiv;
    const art = artVon(this.schema, key);
    if (!a || !art) return;
    delete a.aenderungen[art][key];
    this.planeSpeichern();
    this.onAenderung("wert");
  }

  alleZuruecksetzen(art: Art): void {
    if (!this.aktiv) return;
    this.aktiv.aenderungen[art] = {};
    this.planeSpeichern();
    this.onAenderung("wert");
  }

  /** Wechselt ein Basisprofil (Prozess oder Filament); eigene Änderungen bleiben erhalten. */
  async setzeBasis(art: Art, name: string): Promise<void> {
    const a = this.aktiv;
    if (!a || a.basis[art] === name) return;
    a.basis = { ...a.basis, [art]: name };
    a.basisWerte = null;
    this.onAenderung("basis");
    await this.speichern();
    await this.ladeBasis();
  }

  private planeSpeichern(): void {
    clearTimeout(this.speicherTimer);
    this.speicherTimer = window.setTimeout(() => this.speichern(), 400);
  }

  async speichern(): Promise<void> {
    const a = this.aktiv;
    if (!a) return;
    clearTimeout(this.speicherTimer);
    try {
      await invoke("profil_speichern", { pfad: a.pfad, name: a.name, basis: a.basis, aenderungen: a.aenderungen });
    } catch (e) {
      this.onFehler(`Profil konnte nicht gespeichert werden: ${e}`);
    }
  }

  /** Druckbett aus `printable_area` (Rechteck um alle Punkte) und `printable_height`. */
  bett(): { w: number; d: number; h: number; x0: number; y0: number } {
    const pts = this.wert("printable_area");
    let x0 = 0, y0 = 0, x1 = 235, y1 = 235;
    if (Array.isArray(pts) && pts.length) {
      const p = pts.map((s) => String(s).split("x").map(Number)).filter((q) => q.length === 2 && q.every(Number.isFinite));
      if (p.length) {
        x0 = Math.min(...p.map((q) => q[0]));
        y0 = Math.min(...p.map((q) => q[1]));
        x1 = Math.max(...p.map((q) => q[0]));
        y1 = Math.max(...p.map((q) => q[1]));
      }
    }
    const h = Number(this.wert("printable_height")) || 250;
    return { w: x1 - x0, d: y1 - y0, h, x0, y0 };
  }
}

// ------------------------------------------------------------------ Anzeige von Werten

/** Erster Wert bei Listen (ein Extruder), sonst der Wert selbst, als Text. */
export function alsText(v: unknown): string {
  if (Array.isArray(v)) return v.length ? String(v[0]) : "";
  if (v === undefined || v === null) return "";
  return String(v);
}

const istListe = (typ: string) => /s$/.test(typ) && typ !== "Points" ? true : typ === "Points";

/** Neuer Wert im Format des alten (Liste bleibt Liste, nur Eintrag 0 ändert sich). */
function mitErstem(alt: unknown, neu: string, typ: string): unknown {
  if (Array.isArray(alt)) {
    const k = [...alt];
    k[0] = neu;
    return k;
  }
  return istListe(typ) && typ !== "Points" ? [neu] : neu;
}

export function anzeigeWert(def: OptionDef | undefined, v: unknown): string {
  const t = alsText(v);
  if (!def) return t;
  if (def.typ.startsWith("Bool")) return t === "1" || t === "true" ? "an" : "aus";
  if (def.werte) return def.werte.find((w) => w[0] === t)?.[1] ?? t;
  return def.einheit && t !== "" && !t.endsWith("%") ? `${t.replace(".", ",")} ${def.einheit}` : t.replace(".", ",");
}

// ------------------------------------------------------------------ Quellen für das Einstellungsfenster

/** Was das Einstellungsfenster bearbeitet: ein Teil des Profils oder ein einzelnes Objekt. */
export interface Quelle {
  titel(): string;
  seiten(): Seite[];
  bereit(): boolean;
  wert(key: string): unknown;
  /** Wert ohne eigene Änderung (Orca-Profil bzw. Profilwert für Objekte). */
  basisWert(key: string): unknown;
  basisName: string;
  geaendert(key: string): boolean;
  anzahl(): number;
  setze(key: string, wert: unknown): void;
  zuruecksetzen(key: string): void;
  alleZuruecksetzen(): void;
}

export class ProfilQuelle implements Quelle {
  basisName = "Orca-Wert";
  constructor(private stand: Profilstand, readonly art: Art) {}
  titel(): string {
    const a = this.stand.aktiv;
    return a ? { maschine: "Drucker", prozess: "Druckeinstellungen", filament: "Filament" }[this.art] + " · " + a.basis[this.art] : "";
  }
  seiten(): Seite[] {
    return this.stand.schema.seiten[ART_SCHEMA[this.art]];
  }
  bereit(): boolean {
    return !!this.stand.aktiv?.basisWerte;
  }
  wert(k: string): unknown {
    return this.stand.wert(k);
  }
  basisWert(k: string): unknown {
    return this.stand.basisWert(k);
  }
  geaendert(k: string): boolean {
    return this.stand.geaendert(k);
  }
  anzahl(): number {
    return this.stand.anzahlAenderungen(this.art);
  }
  setze(k: string, v: unknown): void {
    this.stand.setze(k, v);
  }
  zuruecksetzen(k: string): void {
    this.stand.zuruecksetzen(k);
  }
  alleZuruecksetzen(): void {
    this.stand.alleZuruecksetzen(this.art);
  }
}

/** Seiten der Druckeinstellungen, beschränkt auf Optionen, die Orca pro Objekt erlaubt. */
export function objektSeiten(s: Schema): Seite[] {
  const erlaubt = new Set(s.arten.objekt ?? []);
  return s.seiten.process
    .map((p) => ({ ...p, gruppen: p.gruppen.map((g) => ({ ...g, optionen: g.optionen.filter((k) => erlaubt.has(k)) })).filter((g) => g.optionen.length) }))
    .filter((p) => p.gruppen.length);
}

/** Eigene Einstellungen eines Objekts; ohne eigene Änderung gilt der Wert aus dem Profil. */
export class ObjektQuelle implements Quelle {
  basisName = "Profilwert";
  private seitenCache: Seite[];
  constructor(
    private stand: Profilstand,
    private name: () => string,
    private werte: () => Record<string, unknown>,
    private geaendertCb: (vorher: Record<string, unknown>) => void,
    /** Wert ohne eigene Änderung; für Teile der Wert des Objekts. */
    private basis: (key: string) => unknown = (k) => stand.wert(k),
    private titelText = "Objekt",
  ) {
    this.seitenCache = objektSeiten(stand.schema);
  }
  titel(): string {
    return `${this.titelText} · ${this.name()}`;
  }
  seiten(): Seite[] {
    return this.seitenCache;
  }
  bereit(): boolean {
    return !!this.stand.aktiv?.basisWerte;
  }
  wert(k: string): unknown {
    const w = this.werte();
    return k in w ? w[k] : this.basis(k);
  }
  basisWert(k: string): unknown {
    return this.basis(k);
  }
  geaendert(k: string): boolean {
    return k in this.werte();
  }
  anzahl(): number {
    return Object.keys(this.werte()).length;
  }
  setze(k: string, v: unknown): void {
    const w = this.werte();
    const vorher = { ...w };
    if (gleich(v, this.basis(k))) delete w[k];
    else w[k] = v;
    this.geaendertCb(vorher);
  }
  zuruecksetzen(k: string): void {
    const w = this.werte();
    const vorher = { ...w };
    delete w[k];
    this.geaendertCb(vorher);
  }
  alleZuruecksetzen(): void {
    const w = this.werte();
    const vorher = { ...w };
    for (const k of Object.keys(w)) delete w[k];
    this.geaendertCb(vorher);
  }
}

/** Wert im Textformat, das Orca in 3MF-Objekteinstellungen erwartet (Listen mit Komma). */
export function orcaText(v: unknown): string {
  return Array.isArray(v) ? v.map(String).join(",") : String(v ?? "");
}

// ------------------------------------------------------------------ Einstellungsfenster

const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);

export class Einstellungsfenster {
  private q: Quelle;
  private seite = 0;
  private erweitert = localStorage.getItem("nexus.erweitert") === "1";
  private suche = "";
  readonly el: HTMLElement;

  constructor(private stand: Profilstand, private schema: Schema) {
    this.q = new ProfilQuelle(stand, "prozess");
    this.el = document.createElement("div");
    this.el.className = "fpan card";
    this.el.hidden = true;
    this.el.setAttribute("role", "dialog");
    document.body.append(this.el);
    this.el.addEventListener("keydown", (e) => {
      if (e.key === "Escape") this.schliessen();
    });
  }

  get offen(): boolean {
    return !this.el.hidden;
  }

  oeffne(art: Art, seitenName?: string): void {
    this.oeffneQuelle(new ProfilQuelle(this.stand, art), seitenName);
  }

  /** Bearbeitet eine beliebige Quelle, z. B. die Einstellungen eines Objekts. */
  oeffneQuelle(q: Quelle, seitenName?: string): void {
    const vorher = this.q;
    this.q = q;
    const seiten = q.seiten();
    if (vorher.seiten() !== seiten && !seitenName) {
      const alt = vorher.seiten()[this.seite]?.seite;
      seitenName = alt;
    }
    const i = seitenName ? seiten.findIndex((s) => s.seite === seitenName) : -1;
    if (i >= 0) this.seite = i;
    else if (this.seite >= seiten.length) this.seite = 0;
    this.suche = "";
    this.el.hidden = false;
    this.zeichne();
  }

  schliessen(): void {
    this.el.hidden = true;
  }

  /** Neu zeichnen, z. B. nachdem Basiswerte geladen wurden. */
  aktualisiere(): void {
    if (this.offen) this.zeichne();
  }

  /** Bearbeitet das Fenster gerade diese Quelle (bzw. eine Quelle dieser Klasse)? */
  zeigt(pruefe: (q: Quelle) => boolean): boolean {
    return this.offen && pruefe(this.q);
  }

  private sichtbar(key: string): boolean {
    const def = this.schema.optionen[key];
    if (!def) return false;
    if (this.suche) {
      const q = this.suche.toLowerCase();
      return [def.label_de, def.label, key, def.hilfe_de ?? ""].some((t) => t.toLowerCase().includes(q));
    }
    return this.erweitert ? def.modus !== "entwickler" || this.q.geaendert(key) : def.modus === "einfach" || this.q.geaendert(key);
  }

  private zeichne(): void {
    const seiten = this.q.seiten();
    const n = this.q.anzahl();
    const scrollTop = this.el.querySelector(".fbody")?.scrollTop ?? 0;
    let html = `<div class="fph"><b>${esc(this.q.titel())}</b><button type="button" class="fpx" data-x aria-label="Schließen">✕</button></div>`;
    html += `<div class="ftool"><input type="search" class="fsuche" placeholder="Einstellung suchen …" value="${esc(this.suche)}">`;
    html += `<div class="mode"><button type="button" data-m="0" class="${this.erweitert ? "" : "on"}">Einfach</button><button type="button" data-m="1" class="${this.erweitert ? "on" : ""}">Erweitert</button></div></div>`;
    if (!this.suche) {
      html += `<nav class="tabs">${seiten.map((s, i) => `<button type="button" data-s="${i}" class="${i === this.seite ? "on" : ""}">${esc(s.seite_de)}</button>`).join("")}</nav>`;
    }
    html += `<div class="fbody">`;
    if (!this.q.bereit()) {
      html += `<p class="empty">Werte werden von OrcaSlicer geladen …</p>`;
    } else {
      const gezeigt = this.suche ? seiten : [seiten[Math.min(this.seite, seiten.length - 1)]];
      let leer = true;
      for (const s of gezeigt) {
        for (const g of s.gruppen) {
          const keys = g.optionen.filter((k) => this.sichtbar(k));
          if (!keys.length) continue;
          leer = false;
          html += `<fieldset class="grp"><legend>${esc(this.suche ? `${s.seite_de} · ${g.gruppe_de}` : g.gruppe_de)}</legend>`;
          html += keys.map((k) => this.zeile(k)).join("");
          html += `</fieldset>`;
        }
      }
      if (leer) html += `<p class="empty">${this.suche ? "Keine Einstellung gefunden." : "Auf dieser Seite gibt es in der einfachen Ansicht nichts. „Erweitert“ zeigt alle Einstellungen."}</p>`;
    }
    html += `</div>`;
    html += `<div class="fpf"><span class="fpn">${n ? `${n} eigene ${n === 1 ? "Änderung" : "Änderungen"}` : "Keine eigenen Änderungen"} · OrcaSlicer ${esc(this.schema.orca_version)}</span>`;
    if (n) html += `<button type="button" class="sbtn" data-alle>Alle zurücksetzen</button>`;
    html += `</div>`;
    this.el.innerHTML = html;
    const body = this.el.querySelector<HTMLElement>(".fbody");
    if (body) body.scrollTop = scrollTop;
    this.verbinde();
  }

  private zeile(key: string): string {
    return zeileHtml(this.schema, this.q, key);
  }

  private verbinde(): void {
    this.el.querySelector("[data-x]")?.addEventListener("click", () => this.schliessen());
    this.el.querySelector("[data-alle]")?.addEventListener("click", () => {
      this.q.alleZuruecksetzen();
      this.zeichne();
    });
    const suche = this.el.querySelector<HTMLInputElement>(".fsuche");
    suche?.addEventListener("input", () => {
      this.suche = suche.value.trim();
      this.zeichne();
      const s = this.el.querySelector<HTMLInputElement>(".fsuche");
      s?.focus();
      s?.setSelectionRange(s.value.length, s.value.length);
    });
    for (const b of this.el.querySelectorAll<HTMLButtonElement>("[data-m]")) {
      b.addEventListener("click", () => {
        this.erweitert = b.dataset.m === "1";
        localStorage.setItem("nexus.erweitert", this.erweitert ? "1" : "0");
        this.zeichne();
      });
    }
    for (const b of this.el.querySelectorAll<HTMLButtonElement>("[data-s]")) {
      b.addEventListener("click", () => {
        this.seite = Number(b.dataset.s);
        this.zeichne();
        this.el.querySelector(".fbody")?.scrollTo(0, 0);
      });
    }
    verbindeZeilen(this.el, this.schema, this.q, () => {
      this.el.querySelector(".fpn")!.textContent = (() => {
        const n = this.q.anzahl();
        return `${n ? `${n} eigene ${n === 1 ? "Änderung" : "Änderungen"}` : "Keine eigenen Änderungen"} · OrcaSlicer ${this.schema.orca_version}`;
      })();
    }, () => this.zeichne());
  }
}

/** Steuerelemente aus `zeileHtml` verbinden: Werte übernehmen (mit Grenzprüfung) und Zurücksetzen. */
export function verbindeZeilen(root: ParentNode, schema: Schema, q: Quelle, geaendert?: () => void, neuZeichnen?: () => void): void {
  for (const b of root.querySelectorAll<HTMLButtonElement>("[data-r]")) {
    b.addEventListener("click", () => {
      q.zuruecksetzen(b.dataset.r!);
      neuZeichnen?.();
    });
  }
  for (const el of root.querySelectorAll<HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement>("[data-k]")) {
    const key = el.dataset.k!;
    const def = schema.optionen[key];
    const uebernehmen = () => {
      const alt = q.wert(key);
      let neu: unknown;
      if (el instanceof HTMLInputElement && el.type === "checkbox") neu = mitErstem(alt, el.checked ? "1" : "0", def.typ);
      else if (def.typ === "Points") neu = el.value.split(/[,;]\s*/).map((s) => s.trim()).filter(Boolean);
      else {
        let s = el.value;
        if (/Float|Int|Percent/.test(def.typ)) {
          s = s.trim().replace(",", ".");
          const zahl = parseFloat(s);
          if (s !== "" && !Number.isFinite(zahl)) {
            el.classList.add("bad");
            return;
          }
          if (Number.isFinite(zahl) && ((def.min !== undefined && zahl < def.min) || (def.max !== undefined && zahl > def.max))) {
            el.classList.add("bad");
            el.title = `Erlaubt: ${def.min ?? "…"} bis ${def.max ?? "…"}`;
            return;
          }
        }
        el.classList.remove("bad");
        neu = mitErstem(alt, s, def.typ);
      }
      q.setze(key, neu);
      const r = el.closest(".r") ?? el.previousElementSibling;
      r?.classList.toggle("chg", q.geaendert(key));
      geaendert?.();
    };
    el.addEventListener("change", uebernehmen);
  }
}

export function zeileHtml(schema: Schema, q: Quelle, key: string, kurz?: string): string {
  const def = schema.optionen[key];
  const v = q.wert(key);
  const t = alsText(v);
  const chg = q.geaendert(key);
  const tip = esc([def.hilfe_de ?? "", `(${key})`].join(" "));
  const label = esc(kurz ?? def.voll_de ?? def.label_de);
  const reset = `<button type="button" class="frs" data-r="${key}" title="Auf ${q.basisName} zurücksetzen: ${esc(anzeigeWert(def, q.basisWert(key)))}">↺</button>`;
  let ctl: string;
  const dis = def.nurlesen ? " disabled" : "";
  if (def.typ.startsWith("Bool")) {
    ctl = `<label class="sw"><input type="checkbox" data-k="${key}"${t === "1" || t === "true" ? " checked" : ""}${dis}><i></i></label>`;
  } else if (def.werte) {
    const opts = def.werte.map(([w, l]) => `<option value="${esc(w)}"${w === t ? " selected" : ""}>${esc(l)}</option>`);
    if (!def.werte.some((w) => w[0] === t)) opts.unshift(`<option value="${esc(t)}" selected>${esc(t)}</option>`);
    ctl = `<select data-k="${key}"${dis}>${opts.join("")}</select>`;
  } else if (def.mehrzeilig) {
    return `<div class="r rt${chg ? " chg" : ""}" title="${tip}"><span>${label}</span>${reset}</div><textarea data-k="${key}" rows="6" spellcheck="false"${dis}>${esc(t)}</textarea>`;
  } else if (def.typ === "Points") {
    const s = Array.isArray(v) ? v.join(", ") : t;
    ctl = `<span class="nu"><input type="text" class="breit" data-k="${key}" value="${esc(s)}"${dis}></span>`;
  } else {
    const breit = /^String/.test(def.typ) ? " breit" : "";
    ctl = `<span class="nu"><input type="text" class="${breit}" data-k="${key}" value="${esc(t)}"${dis}><i>${esc(def.einheit ?? "")}</i></span>`;
  }
  return `<div class="r${chg ? " chg" : ""}" title="${tip}"><span>${label}</span>${reset}${ctl}</div>`;
}

