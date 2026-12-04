#!/usr/bin/env python3
"""Erzeugt aus den OrcaSlicer-Quellen die Einstellungsliste und den Profilkatalog für Nexus.

Aufruf:  python3 tools/orca_schema.py <orca-quellordner> <ausgabeordner>

Liest (Pfade relativ zum Orca-Quellordner):
  src/libslic3r/PrintConfig.cpp      Optionen: Typ, Beschriftung, Tooltip, Grenzen, Auswahlwerte, Modus
  src/libslic3r/Preset.cpp           welche Optionen zu Prozess / Filament / Drucker gehören
  src/slic3r/GUI/Tab.cpp             Seiten und Gruppen der Orca-Oberfläche
  localization/i18n/de/*.po          deutsche Texte
  resources/profiles/                Systemprofile (für den Katalog)

Schreibt:
  orca-einstellungen.json            Optionen + Seitenaufbau (für die Oberfläche)
  orca-katalog.json                  Drucker, Prozesse, Filamente mit Zuordnung
"""

import json
import os
import re
import sys
from collections import OrderedDict

# --------------------------------------------------------------------- Hilfen

STR = r'"(?:[^"\\]|\\.)*"'


def unquote(lit: str) -> str:
    """C++-String-Literal(e) zu Python-Text; benachbarte Literale werden verbunden."""
    parts = re.findall(STR, lit)
    out = []
    for p in parts:
        s = p[1:-1]
        s = (s.replace(r"\n", "\n").replace(r"\t", "\t").replace(r"\"", '"')
              .replace(r"\'", "'").replace(r"\\", "\\"))
        out.append(s)
    return "".join(out)


def l_arg(text: str, attr: str):
    """Wert von def->attr = L("…") oder = "…" (auch über mehrere Zeilen)."""
    m = re.search(r"def->" + attr + r"\s*=\s*(?:_?L\s*\(\s*)?((?:" + STR + r"\s*)+)", text)
    return unquote(m.group(1)) if m else None


def num(text: str, attr: str):
    m = re.search(r"def->" + attr + r"\s*=\s*(-?[0-9.]+)f?\s*;", text)
    if not m:
        return None
    v = float(m.group(1))
    return int(v) if v.is_integer() else v


# --------------------------------------------------------------------- Übersetzung

def read_po(path: str) -> dict:
    tr = {}
    cur = {"msgctxt": None, "msgid": None, "msgstr": None}
    field = None

    def flush():
        if cur["msgid"] and cur["msgstr"]:
            tr.setdefault(cur["msgid"], cur["msgstr"])
        cur.update(msgctxt=None, msgid=None, msgstr=None)

    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.rstrip("\n")
            if line.startswith("msgctxt "):
                flush()
                field = "msgctxt"
                cur[field] = unquote(line[8:])
            elif line.startswith("msgid "):
                if cur["msgstr"] is not None:
                    flush()
                field = "msgid"
                cur[field] = unquote(line[6:])
            elif line.startswith("msgstr "):
                field = "msgstr"
                cur[field] = unquote(line[7:])
            elif line.startswith('"') and field:
                cur[field] = (cur[field] or "") + unquote(line)
            elif not line.strip():
                flush()
                field = None
    flush()
    return tr


# --------------------------------------------------------------------- Optionen

def read_enum_maps(src: str) -> dict:
    """static const t_config_enum_values s_keys_map_X = { {"a", …}, … };"""
    maps = {}
    for m in re.finditer(r"s_keys_map_(\w+)\s*(?:=\s*)?\{(.*?)\};", src, re.S):
        maps[m.group(1)] = re.findall(r'\{\s*"([^"]+)"\s*,', m.group(2))
    return maps


def read_options(path: str, tr: dict) -> OrderedDict:
    src = open(path, encoding="utf-8").read()
    enum_maps = read_enum_maps(src)
    starts = [(m.start(), m.group(1), m.group(2), m.group(3))
              for m in re.finditer(r'def\s*=\s*this->add(_nullable)?\(\s*"(\w+)"\s*,\s*(co\w+)\s*\)', src)]
    opts = OrderedDict()
    for i, (pos, nullable, key, typ) in enumerate(starts):
        end = starts[i + 1][0] if i + 1 < len(starts) else len(src)
        # Block endet spätestens an der nächsten Funktionsdefinition.
        block = src[pos:end]
        cut = re.search(r"\n\}\s*\n", block)
        if cut:
            block = block[:cut.start()]
        label = l_arg(block, "label")
        full = l_arg(block, "full_label")
        tooltip = l_arg(block, "tooltip")
        category = l_arg(block, "category")
        sidetext = l_arg(block, "sidetext")
        mode = re.search(r"def->mode\s*=\s*(com\w+)", block)
        values = [unquote(v) for v in re.findall(r"enum_values\.push_back\(\s*(" + STR + r")\s*\)", block)]
        labels = [unquote(v) for v in re.findall(r"enum_labels\.push_back\(\s*(?:_?L\s*\(\s*)?(" + STR + r")", block)]
        if typ == "coEnum" and not values:
            em = re.search(r"ConfigOptionEnum<(\w+)>", block)
            if em and em.group(1) in enum_maps:
                values = enum_maps[em.group(1)]
        gui = re.search(r"GUIType::(\w+)", block)
        o = OrderedDict()
        o["typ"] = typ[2:]  # Float, Percent, Enum, Bools …
        if nullable:
            o["nullable"] = True
        o["label"] = label or full or key
        o["label_de"] = tr.get(full or "", "") or tr.get(label or "", "") or (label or full or key)
        if full and full != label:
            o["voll_de"] = tr.get(full, full)
        if tooltip:
            o["hilfe_de"] = tr.get(tooltip, tooltip)
        if category:
            o["kategorie"] = category
        if sidetext:
            o["einheit"] = tr.get(sidetext, sidetext)
        for a in ("min", "max"):
            v = num(block, a)
            if v is not None:
                o[a] = v
        o["modus"] = {"comSimple": "einfach", "comAdvanced": "erweitert", "comDevelop": "entwickler"}.get(
            mode.group(1) if mode else "", "einfach")
        if values:
            o["werte"] = [[v, tr.get(labels[k], labels[k]) if k < len(labels) else v] for k, v in enumerate(values)]
        if re.search(r"def->multiline\s*=\s*true", block):
            o["mehrzeilig"] = True
        if gui:
            o["gui"] = gui.group(1)
        if re.search(r"def->readonly\s*=\s*true", block):
            o["nurlesen"] = True
        opts[key] = o

    # In einer Schleife erzeugte Achsgrenzen (machine_max_speed_x usw.).
    vorlagen = [
        ("machine_max_speed_", "Maximum speed %s", "Maximale Geschwindigkeit %s", "mm/s"),
        ("machine_max_acceleration_", "Maximum acceleration %s", "Maximale Beschleunigung %s", "mm/s²"),
        ("machine_max_jerk_", "Maximum jerk %s", "Maximaler Ruck %s", "mm/s"),
    ]
    if 'add("machine_max_speed_" + axis.name' in src:
        for prefix, lab, lab_de, unit in vorlagen:
            for achse in "xyze":
                key = prefix + achse
                if key in opts:
                    continue
                A = achse.upper()
                opts[key] = OrderedDict(typ="Floats", label=lab % A, label_de=tr.get(lab % A, lab_de % A),
                                        einheit=unit, min=0, modus="erweitert")
    return opts


def read_extruder_keys(path: str) -> list:
    src = open(path, encoding="utf-8").read()
    m = re.search(r"m_extruder_option_keys\s*=\s*\{(.*?)\};", src, re.S)
    return re.findall(r'"(\w+)"', m.group(1)) if m else []


def read_preset_lists(path: str, extruder_keys=()) -> dict:
    src = open(path, encoding="utf-8").read()

    def lst(name):
        m = re.search(r"s_Preset_" + name + r"\s*\{(.*?)\};", src, re.S)
        if not m:
            return []
        body = re.sub(r"/\*.*?\*/", "", m.group(1), flags=re.S)
        body = re.sub(r"//[^\n]*", "", body)
        return re.findall(r'"(\w+)"', body)

    return {
        "process": lst("print_options"),
        "filament": lst("filament_options"),
        "machine": lst("printer_options") + lst("machine_limits_options") + [k for k in extruder_keys],
    }


# --------------------------------------------------------------------- Seitenaufbau

def read_object_keys(path: str) -> set:
    """Optionen, die Orca pro Objekt oder Bereich überschreiben lässt (PrintObjectConfig, PrintRegionConfig)."""
    src = open(path, encoding="utf-8").read()
    keys = set()
    for m in re.finditer(r"^PRINT_CONFIG_CLASS_DEFINE\(\s*(\w+),(.*?)\n\)", src, re.S | re.M):
        if m.group(1) in ("PrintObjectConfig", "PrintRegionConfig"):
            keys.update(re.findall(r"\(\(\s*[\w<>:, ]+?,\s*(\w+)\)\)", m.group(2)))
    return keys


def read_layout(path: str, tr: dict) -> dict:
    src = open(path, encoding="utf-8").read()
    funcs = {
        "process": ["TabPrint::build("],
        "filament": ["TabFilament::build("],
        "machine": ["TabPrinter::build_fff(", "TabPrinter::build_kinematics_page(", "TabPrinter::build_unregular_pages("],
    }
    layout = {}
    for kind, names in funcs.items():
        pages = []
        for fname in names:
            # Definition (am Zeilenanfang, beliebiger Rückgabetyp) bis zur schließenden Klammer auf oberster Ebene.
            m0 = re.search(r"^[A-Za-z][^\n;]*\b" + re.escape(fname), src, re.M)
            if not m0:
                continue
            i = m0.start()
            j = src.find("\n}\n", i)
            body = src[i:j if j > 0 else len(src)]
            page = None
            group = None
            for m in re.finditer(
                r'add_options_page\(\s*(?:_?L\(\s*)?(' + STR + r')'
                r'|new_optgroup\(\s*(?:_?L\(\s*)?(' + STR + r')'
                r'|(?:append_single_option_line|get_option|append_option_line)\(\s*"(\w+)"', body):
                if m.group(1):
                    title = unquote(m.group(1))
                    page = next((p for p in pages if p["seite"] == title), None)
                    if not page:
                        page = {"seite": title, "seite_de": tr.get(title, title), "gruppen": []}
                        pages.append(page)
                    group = None
                elif m.group(2):
                    if page is None:
                        continue
                    title = unquote(m.group(2))
                    group = {"gruppe": title, "gruppe_de": tr.get(title, title), "optionen": []}
                    page["gruppen"].append(group)
                elif m.group(3) and group is not None:
                    if m.group(3) not in group["optionen"]:
                        group["optionen"].append(m.group(3))
        for p in pages:
            p["gruppen"] = [g for g in p["gruppen"] if g["optionen"]]
        layout[kind] = [p for p in pages if p["gruppen"]]
    return layout


# --------------------------------------------------------------------- Katalog

def read_catalog(profiles: str) -> dict:
    kinds = {"machine_list": "machine", "process_list": "process", "filament_list": "filament"}
    files = {}  # (kind, vendor, name) -> path
    vendors = []
    for f in sorted(os.listdir(profiles)):
        if not f.endswith(".json"):
            continue
        vendor = f[:-5]
        try:
            idx = json.load(open(os.path.join(profiles, f), encoding="utf-8"))
        except Exception:
            continue
        vendors.append(vendor)
        for lk, kind in kinds.items():
            for e in idx.get(lk, []):
                files[(kind, vendor, e["name"])] = os.path.join(profiles, vendor, e["sub_path"])

    cache = {}

    def load(kind, vendor, name, depth=0):
        key = (kind, vendor, name)
        if key in cache:
            return cache[key]
        path = files.get(key) or files.get((kind, "OrcaFilamentLibrary", name))
        if not path or not os.path.isfile(path) or depth > 20:
            return {}
        try:
            own = json.load(open(path, encoding="utf-8"))
        except Exception:
            return {}
        parent = own.get("inherits")
        merged = dict(load(kind, vendor, parent, depth + 1)) if parent else {}
        merged.update(own)
        cache[key] = merged
        return merged

    printers, printer_ids = [], {}
    processes, filaments = [], []
    for (kind, vendor, name), _ in files.items():
        if kind != "machine":
            continue
        p = load(kind, vendor, name)
        if p.get("instantiation") != "true":
            continue
        printer_ids[name] = len(printers)
        printers.append({
            "name": name,
            "hersteller": vendor,
            "modell": p.get("printer_model", ""),
            "duese": (p.get("nozzle_diameter") or [""])[0],
            "standard_prozess": p.get("default_print_profile", ""),
            "standard_filament": (p.get("default_filament_profile") or [""])[0],
        })

    def compat(p):
        lst = p.get("compatible_printers") or []
        ids = sorted({printer_ids[n] for n in lst if n in printer_ids})
        return ids, bool(p.get("compatible_printers_condition"))

    for (kind, vendor, name), _ in files.items():
        if kind == "machine":
            continue
        p = load(kind, vendor, name)
        if p.get("instantiation") != "true":
            continue
        ids, cond = compat(p)
        e = {"name": name, "hersteller": vendor, "drucker": ids}
        if cond:
            e["bedingung"] = True
        if kind == "filament":
            e["typ"] = (p.get("filament_type") or [""])[0]
            filaments.append(e)
        else:
            e["schicht"] = p.get("layer_height", "")
            processes.append(e)
    return {"drucker": printers, "prozesse": processes, "filamente": filaments}


# --------------------------------------------------------------------- Hauptteil

def main():
    if len(sys.argv) != 3:
        print(__doc__)
        sys.exit(2)
    root, out = sys.argv[1], sys.argv[2]
    po = next((os.path.join(root, "localization/i18n/de", f) for f in os.listdir(os.path.join(root, "localization/i18n/de")) if f.endswith(".po")), None)
    tr = read_po(po) if po else {}
    opts = read_options(os.path.join(root, "src/libslic3r/PrintConfig.cpp"), tr)
    lists = read_preset_lists(os.path.join(root, "src/libslic3r/Preset.cpp"),
                              read_extruder_keys(os.path.join(root, "src/libslic3r/PrintConfig.cpp")))
    layout = read_layout(os.path.join(root, "src/slic3r/GUI/Tab.cpp"), tr)

    # Orca bearbeitet die Bettform in einem eigenen Dialog; für Nexus als normale Gruppe.
    if layout.get("machine"):
        bett = {"gruppe": "Printable space", "gruppe_de": tr.get("Printable space", "Druckbereich"),
                "optionen": ["printable_area", "printable_height", "bed_exclude_area"]}
        layout["machine"][0]["gruppen"].insert(0, bett)

    # Seitenaufbau nur mit bekannten Optionen der jeweiligen Profilart.
    for kind, pages in layout.items():
        allowed = set(lists[kind])
        for p in pages:
            for g in p["gruppen"]:
                g["optionen"] = [k for k in g["optionen"] if k in opts and k in allowed]
            p["gruppen"] = [g for g in p["gruppen"] if g["optionen"]]
        layout[kind] = [p for p in pages if p["gruppen"]]

    # Optionen, die Orca in Schleifen oder Sonderdialogen anzeigt, nach Regeln einsortieren.
    intern = re.compile(r"^(inherits|plugins|compatible_|.*_settings_id$|printer_model$|printer_variant$|printer_technology$|"
                        r"host_type$|print_host|printhost_|flashforge_|.*extruder_id$|.*_variant(_list)?$|default_print_profile$|"
                        r"default_filament_profile$|upward_compatible_machine$|bed_custom_|physical_extruder_map$|imex_|"
                        r"nozzle_flush_dataset$|.*_map$|calib_)")
    regeln = {
        "machine": [
            (re.compile(r"^(retract|retraction|deretraction|wipe|z_hop|travel_slope)"), "Extruder", "Retraction", "Rückzug"),
            (re.compile(r"^machine_(max|min)_"), "Motion ability", "Machine limits", "Bewegungsgrenzen"),
        ],
        "filament": [],
        "process": [],
    }
    for kind, pages in layout.items():
        drin = {k for p in pages for g in p["gruppen"] for k in g["optionen"]}
        rest = [k for k in lists[kind] if k in opts and k not in drin and not intern.match(k)]
        for key in rest:
            ziel = next(((seite, gruppe, gde) for rx, seite, gruppe, gde in regeln[kind] if rx.match(key)), None)
            seite, gruppe, gde = ziel or ("Others", "Further settings", "Weitere Einstellungen")
            page = next((p for p in pages if p["seite"] == seite), None)
            if not page:
                page = {"seite": seite, "seite_de": tr.get(seite, seite), "gruppen": []}
                pages.append(page)
            grp = next((g for g in page["gruppen"] if g["gruppe"] == gruppe), None)
            if not grp:
                grp = {"gruppe": gruppe, "gruppe_de": tr.get(gruppe, gde), "optionen": []}
                page["gruppen"].append(grp)
            grp["optionen"].append(key)

    version = ""
    m = re.search(r'set\(SoftFever_VERSION "([^"]+)"', open(os.path.join(root, "version.inc")).read()) if os.path.exists(os.path.join(root, "version.inc")) else None
    if m:
        version = m.group(1)
    hpp = os.path.join(root, "src/libslic3r/PrintConfig.hpp")
    if os.path.exists(hpp):
        objekt = read_object_keys(hpp)
        lists["objekt"] = [k for k in lists["process"] if k in objekt and not intern.match(k)]
    used = {k for kind in lists for k in lists[kind]}
    schema = OrderedDict(
        orca_version=version,
        optionen=OrderedDict((k, v) for k, v in opts.items() if k in used),
        arten=lists,
        seiten=layout,
    )
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, "orca-einstellungen.json"), "w", encoding="utf-8") as f:
        json.dump(schema, f, ensure_ascii=False, separators=(",", ":"))
    with open(os.path.join(out, "orca-katalog.json"), "w", encoding="utf-8") as f:
        json.dump(read_catalog(os.path.join(root, "resources/profiles")), f, ensure_ascii=False, separators=(",", ":"))

    # Kurzer Bericht
    n_layout = {k: sum(len(g["optionen"]) for p in v for g in p["gruppen"]) for k, v in layout.items()}
    print(f"Orca {version}: {len(schema['optionen'])} Optionen, Seitenaufbau {n_layout}, "
          f"übersetzt {sum(1 for o in schema['optionen'].values() if o['label_de'] != o['label'])}")


if __name__ == "__main__":
    main()
