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

zeigeVersion();
