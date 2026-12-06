// Kalibrier-Assistenten. Erster Assistent: Flussrate (Durchfluss) in zwei Durchgängen wie in OrcaSlicer.
// Die Testplatte besteht aus Blöcken mit eigenem Objekt-Flussverhältnis (`print_flow_ratio`), das Orca
// mit dem Flussverhältnis des Filaments multipliziert. Das gewählte Ergebnis wird ins Filamentprofil geschrieben.

import { Profilstand, alsText } from "./einstellungen";

export interface TestBlock {
  name: string;
  /** Abweichung in Prozent, z. B. -5. */
  prozent: number;
  einstellungen: Record<string, unknown>;
}

export interface KalibrierHost {
  stand: () => Profilstand | null;
  /** Legt die Blöcke als 3×3-Raster auf eine (neue) Platte; Index 0 vorne links, Index 8 hinten rechts. */
  legeTestplatteAn: (bloecke: TestBlock[], titel: string) => Promise<void>;
  status: (text: string, art?: "fehler" | "info") => void;
}

interface FlussTest {
  basis: number;
  schritt: number;
  filament: string;
  angelegt: string;
}

const SPEICHER = "nexus.kalibrierung.fluss";
const zahl = (v: number, st = 3) => v.toLocaleString("de-DE", { maximumFractionDigits: st, minimumFractionDigits: 0 });
const vz = (p: number) => (p > 0 ? `+${p}` : p < 0 ? `−${-p}` : "±0");

function ladeTest(): FlussTest | null {
  try {
    const t = JSON.parse(localStorage.getItem(SPEICHER) ?? "null");
    return t && typeof t.basis === "number" ? t : null;
  } catch {
    return null;
  }
}
function speichereTest(t: FlussTest | null): void {
  try {
    if (t) localStorage.setItem(SPEICHER, JSON.stringify(t));
    else localStorage.removeItem(SPEICHER);
  } catch {
    /* ohne Speicher geht es auch, nur nicht über einen Neustart hinweg */
  }
}

export class Kalibrierfenster {
  private el: HTMLDivElement;
  private test: FlussTest | null = ladeTest();
  private wahl: number | null = null;

  constructor(private host: KalibrierHost) {
    this.el = document.createElement("div");
    this.el.className = "fpan card kal";
    this.el.hidden = true;
    this.el.setAttribute("role", "dialog");
    this.el.setAttribute("aria-label", "Kalibrieren");
    document.body.append(this.el);
    this.el.addEventListener("keydown", (e) => {
      if (e.key === "Escape") this.schliessen();
    });
  }

  get offen(): boolean {
    return !this.el.hidden;
  }

  oeffne(): void {
    this.el.hidden = false;
    this.zeichne();
  }

  schliessen(): void {
    this.el.hidden = true;
  }

  /** Nach Profil- oder Filamentwechsel neu zeichnen. */
  aktualisiere(): void {
    if (this.offen) this.zeichne();
  }

  private flussJetzt(): number {
    const v = parseFloat(alsText(this.host.stand()?.wert("filament_flow_ratio")));
    return Number.isFinite(v) && v > 0 ? v : 1;
  }

  private filamentName(): string {
    return this.host.stand()?.aktiv?.basis.filament ?? "";
  }

  private async anlegen(schritt: number, basisPruefen = true): Promise<void> {
    const st = this.host.stand();
    if (!st?.aktiv) return this.host.status("Bitte zuerst ein Druckerprofil wählen.");
    if (basisPruefen && !st.aktiv.basisWerte) return this.host.status("Die Profilwerte werden noch geladen – bitte gleich noch einmal versuchen.");
    const basis = this.flussJetzt();
    const bloecke: TestBlock[] = [];
    for (let i = 0; i < 9; i++) {
      const p = (i - 4) * schritt;
      bloecke.push({
        name: `Fluss ${vz(p)} %`,
        prozent: p,
        einstellungen: {
          print_flow_ratio: String(Math.round((1 + p / 100) * 1000) / 1000),
          // Gleichmäßige Oberseite, damit die Felder vergleichbar sind.
          top_surface_pattern: "monotonic",
          top_shell_layers: "5",
          ironing_type: "no ironing",
        },
      });
    }
    await this.host.legeTestplatteAn(bloecke, schritt >= 5 ? "Flussrate grob" : "Flussrate fein");
    this.test = { basis, schritt, filament: this.filamentName(), angelegt: new Date().toISOString() };
    speichereTest(this.test);
    this.wahl = null;
    this.zeichne();
  }

  private uebernehmen(): void {
    const st = this.host.stand();
    const t = this.test;
    if (!st?.aktiv || !t || this.wahl === null) return;
    const p = (this.wahl - 4) * t.schritt;
    const neu = Math.round(t.basis * (1 + p / 100) * 1000) / 1000;
    const alt = st.wert("filament_flow_ratio");
    const anzahl = Array.isArray(alt) ? Math.max(1, alt.length) : 1;
    st.setze("filament_flow_ratio", Array.from({ length: anzahl }, () => String(neu)));
    this.host.status(`Flussverhältnis im Filamentprofil: ${zahl(t.basis)} → ${zahl(neu)}.`, "info");
    // Nach dem Grobtest gleich den Feintest anbieten.
    this.test = { ...t, basis: neu, schritt: t.schritt >= 5 ? -1 : 0 };
    speichereTest(this.test);
    this.wahl = null;
    this.zeichne();
  }

  private zeichne(): void {
    const jetzt = this.flussJetzt();
    const t = this.test;
    const h = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);
    const fremd = t && t.filament && t.filament !== this.filamentName();

    let ergebnis = "";
    if (t && t.schritt > 0) {
      // Raster wie auf der Platte von vorne gesehen: hintere Reihe oben.
      const reihen = [2, 1, 0]
        .map((r) =>
          [0, 1, 2]
            .map((c) => {
              const i = r * 3 + c;
              const p = (i - 4) * t.schritt;
              return `<button type="button" class="kfeld${this.wahl === i ? " on" : ""}" data-i="${i}">${vz(p)} %</button>`;
            })
            .join(""),
        )
        .join("");
      const neu = this.wahl === null ? null : Math.round(t.basis * (1 + ((this.wahl - 4) * t.schritt) / 100) * 1000) / 1000;
      ergebnis = `
        <h4>2 · Ergebnis wählen</h4>
        <p class="chint">Fahre mit dem Finger über die Oberseiten. Wähle das glatteste Feld: keine Lücken zwischen den Linien, keine Wülste. Der Punkt-Marker liegt links neben dem Feld ${vz(-4 * t.schritt)} %.</p>
        ${fremd ? `<p class="chint warn">Der Test wurde mit „${h(t.filament)}“ angelegt, gewählt ist gerade ein anderes Filament.</p>` : ""}
        <div class="kraster" role="group" aria-label="Testfelder, hintere Reihe oben">${reihen}</div>
        <p class="kneu">${neu === null ? "Noch kein Feld gewählt." : `Neues Flussverhältnis: ${zahl(t.basis)} × ${zahl(1 + ((this.wahl! - 4) * t.schritt) / 100)} = <b>${zahl(neu)}</b>`}</p>
        <button type="button" class="sbtn breit" id="kUeb" ${neu === null ? "disabled" : ""}>Ins Filamentprofil übernehmen</button>`;
    } else if (t && t.schritt === -1) {
      ergebnis = `<p class="kneu">Grobtest übernommen (${zahl(t.basis)}). Für ein genaueres Ergebnis jetzt den Feintest anlegen und drucken.</p>`;
    } else if (t && t.schritt === 0) {
      ergebnis = `<p class="kneu">Fertig: Das Flussverhältnis ${zahl(t.basis)} steht im Filamentprofil.</p>`;
    }

    this.el.innerHTML = `
      <div class="fph"><b>Kalibrieren</b><button type="button" class="fpx" id="kZu" aria-label="Schließen">✕</button></div>
      <div class="kliste" role="tablist">
        <button type="button" class="kart on" role="tab" aria-selected="true">Flussrate</button>
        <button type="button" class="kart" disabled title="Folgt">Pressure Advance</button>
        <button type="button" class="kart" disabled title="Folgt">Temperatur</button>
        <button type="button" class="kart" disabled title="Folgt">Max. Volumenstrom</button>
      </div>
      <div class="kinhalt">
        <p class="chint">Stellt ein, wie viel Filament gefördert wird. Zu wenig gibt Lücken an der Oberseite, zu viel gibt Wülste und raue Flächen. Aktuell im Filamentprofil „${h(this.filamentName())}“: <b>${zahl(jetzt)}</b></p>
        <h4>1 · Testplatte anlegen, slicen und drucken</h4>
        <div class="vbtn">
          <button type="button" class="sbtn" id="kGrob" title="9 Felder von −20 % bis +20 % in 5-%-Schritten">Grobtest (±20 %)</button>
          <button type="button" class="sbtn" id="kFein" title="9 Felder von −4 % bis +4 % in 1-%-Schritten">Feintest (±4 %)</button>
        </div>
        <p class="chint">Die Felder kommen auf eine eigene Platte. Danach „Platte slicen“ und drucken.</p>
        ${ergebnis}
      </div>`;
    this.el.querySelector("#kZu")!.addEventListener("click", () => this.schliessen());
    this.el.querySelector("#kGrob")!.addEventListener("click", () => this.anlegen(5));
    this.el.querySelector("#kFein")!.addEventListener("click", () => this.anlegen(1));
    this.el.querySelectorAll<HTMLButtonElement>(".kfeld").forEach((b) =>
      b.addEventListener("click", () => {
        this.wahl = Number(b.dataset.i);
        this.zeichne();
      }),
    );
    this.el.querySelector("#kUeb")?.addEventListener("click", () => this.uebernehmen());
  }
}
