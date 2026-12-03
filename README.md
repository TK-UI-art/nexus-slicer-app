# Nexus Slicer

Eigene Desktop-Slicer-App (Tauri: Rust + TypeScript) für einen selbstgebauten 24-V-High-Speed-Silent-Drucker.
OrcaSlicer wird als separates Programm über die Kommandozeile aufgerufen; der eigene Mehrwert liegt in
Bedienung, Profilen und einer Klipper-bewussten Bewegungsplanung.

## Stand

- Phase 0: Grundgerüst, CI-Build für macOS (Apple Silicon).
- Phase 1: OrcaSlicer-Anbindung über die Kommandozeile, eigenes Profilformat, `nexus-cli`.

## Profile

Eigene Profile sind TOML-Dateien mit deutschen Schlüsseln (Beispiel: `profiles/beispiel-klipper.toml`).
Jeder Abschnitt erbt per `basis` von einem OrcaSlicer-Systemprofil; nur abweichende Werte stehen in der Datei.
Unter `[maschine.orca]`, `[prozess.orca]` und `[filament.orca]` lassen sich beliebige Orca-Einstellungen direkt setzen.

## nexus-cli

```sh
cd src-tauri && cargo build --release --bin nexus-cli
# Slicen mit Nexus-Profil
target/release/nexus-cli slice --profil ../profiles/beispiel-klipper.toml --ausgabe aus ../tests/fixtures/wuerfel_20mm.stl
# Slicen mit fertigen Orca-Profilen (z. B. aus der Orca-Oberfläche exportiert)
target/release/nexus-cli slice --orca-profile maschine.json prozess.json filament.json --ausgabe aus modell.stl
# G-Code vergleichen (Zeitstempel und Profilnamen werden ignoriert)
target/release/nexus-cli vergleich a.gcode b.gcode
```

OrcaSlicer wird unter `/Applications/OrcaSlicer.app` (macOS) bzw. als `orca-slicer` im PATH gesucht;
ein anderer Ort lässt sich mit `--orca PFAD` oder der Umgebungsvariable `NEXUS_ORCA_PATH` angeben.

## Lokal entwickeln

Voraussetzungen: Node.js 22, Rust (stable), unter macOS die Xcode Command Line Tools.

```sh
npm install
npm run tauri dev      # App mit Live-Reload starten
npm run tauri build    # .app / .dmg bauen
```

## Builds

GitHub Actions baut bei jedem Push auf `main` eine `.dmg` für beide Mac-Architekturen.
Download: Reiter „Actions“ → letzter Lauf → Abschnitt „Artifacts“.

## Lizenzhinweis

OrcaSlicer steht unter AGPLv3 und wird nicht eingebunden, sondern nur als externes Programm aufgerufen.
