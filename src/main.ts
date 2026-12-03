import { invoke } from "@tauri-apps/api/core";

// Prüft die Verbindung Oberfläche -> Rust-Backend.
async function zeigeVersion(): Promise<void> {
  const ziel = document.getElementById("version");
  if (!ziel) return;
  try {
    const info = await invoke<string>("app_info");
    ziel.textContent = info;
  } catch {
    ziel.textContent = "Backend nicht erreichbar (Browser-Modus)";
  }
}

interface EngineStatus {
  gefunden: boolean;
  pfad: string | null;
  meldung: string;
}

// Zeigt, ob OrcaSlicer installiert ist und wo.
async function zeigeEngine(): Promise<void> {
  const ziel = document.getElementById("engine");
  if (!ziel) return;
  try {
    const s = await invoke<EngineStatus>("engine_status");
    ziel.textContent = s.gefunden ? `OrcaSlicer gefunden: ${s.pfad}` : `OrcaSlicer fehlt – ${s.meldung}`;
    ziel.classList.add(s.gefunden ? "ok" : "fehlt");
  } catch {
    ziel.textContent = "OrcaSlicer: Status unbekannt (Browser-Modus)";
  }
}

zeigeVersion();
zeigeEngine();
