# Nexus Slicer

Eigene Desktop-Slicer-App (Tauri: Rust + TypeScript) für einen selbstgebauten 24-V-High-Speed-Silent-Drucker.
OrcaSlicer wird als separates Programm über die Kommandozeile aufgerufen; der eigene Mehrwert liegt in
Bedienung, Profilen und einer Klipper-bewussten Bewegungsplanung.

## Stand

Phase 0: Grundgerüst – leeres Fenster, CI-Build für macOS (Apple Silicon + Intel).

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
