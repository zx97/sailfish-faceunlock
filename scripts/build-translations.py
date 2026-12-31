#!/usr/bin/env python3
"""Compile the Sailfish translation catalogues for sailfish-faceunlock.

Reads translations/translations.json (English source strings -> one list of
translations per language), checks that every string used with qsTr() in the
QML files is translated, writes one .ts per locale under translations/ts/ and
runs Qt's lrelease to produce translations/qm/sailfish-faceunlock-<locale>.qm.

lrelease is not installed on the host, so it runs inside the `dev` distrobox
container (qt6-linguist) through dev-run by default; override with
LRELEASE=/path/to/lrelease.
"""
import json
import os
import re
import shutil
import subprocess
import sys
from xml.sax.saxutils import escape

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# QML file -> translation context (Qt uses the QML file basename as context)
CONTEXTS = {
    "settings/FaceUnlockPage.qml": "FaceUnlockPage",
    "settings/devicelock-face-section.qml": "devicelock",
}

# Sailfish OS language list (from /usr/share/translations/settings-system-*.qm).
# Locales not listed in translations.json fall back to the English source.
SAILFISH_LOCALES = [
    "bg", "bn_IN", "ca", "cs", "da", "de", "el", "en_GB", "en_US", "es",
    "es_ES", "et", "fi", "fr", "gu", "hi", "hu", "it", "ja", "kn", "ko",
    "lt", "lv", "ml", "mr", "nb", "nl", "nl_BE", "pa", "pl", "pt", "pt_BR",
    "ro", "ru", "sk", "sl", "sv", "ta", "te", "tr", "tt", "uk", "vi",
    "zh_CN", "zh_HK", "zh_TW",
]


def qml_strings(path):
    with open(path, encoding="utf-8") as f:
        text = f.read()
    return sorted(set(re.findall(r'qsTr\("((?:[^"\\]|\\.)*)"', text)))


def main():
    with open(os.path.join(ROOT, "translations", "translations.json"), encoding="utf-8") as f:
        data = json.load(f)
    strings = data["strings"]
    translations = data["translations"]
    aliases = data.get("aliases", {})

    # Every qsTr() string in the QML files must be in the translation table,
    # and every translated string must be one of the qsTr() strings.
    used = {}
    all_used = set()
    for rel, ctx in CONTEXTS.items():
        found = qml_strings(os.path.join(ROOT, rel))
        used[ctx] = found
        all_used.update(found)
    missing = sorted(all_used - set(strings))
    if missing:
        print("strings used with qsTr() but not in translations.json:", file=sys.stderr)
        for s in missing:
            print("  " + s, file=sys.stderr)
        return 1
    unused = sorted(set(strings) - all_used)
    if unused:
        print("note: strings in translations.json no longer used:", unused)

    ts_dir = os.path.join(ROOT, "translations", "ts")
    qm_dir = os.path.join(ROOT, "translations", "qm")
    shutil.rmtree(ts_dir, ignore_errors=True)
    shutil.rmtree(qm_dir, ignore_errors=True)
    os.makedirs(ts_dir)
    os.makedirs(qm_dir)

    lrelease = os.environ.get("LRELEASE", "dev-run /usr/lib64/qt6/bin/lrelease-qt6")

    # Union of the base languages and the aliases: the alias locales get a
    # copy of their base catalogue.
    produced = {}
    for lang, table in sorted(translations.items()):
        for src in strings:
            if src not in table:
                print(f"{lang}: missing translation for {src!r}", file=sys.stderr)
                return 1
        axes = []
        for ctx, found in used.items():
            messages = []
            for src in found:
                messages.append(
                    "    <message>\n"
                    f"        <source>{escape(src)}</source>\n"
                    f"        <translation>{escape(table[src])}</translation>\n"
                    "    </message>\n"
                )
            axes.append(
                f"<context>\n    <name>{ctx}</name>\n" + "".join(messages) + "</context>\n"
            )
        ts_path = os.path.join(ts_dir, f"sailfish-faceunlock-{lang}.ts")
        with open(ts_path, "w", encoding="utf-8") as f:
            f.write('<?xml version="1.0" encoding="utf-8"?>\n<!DOCTYPE TS>\n')
            f.write(f'<TS version="2.1" language="{lang}">\n')
            f.write("".join(axes))
            f.write("</TS>\n")
        qm_path = os.path.join(qm_dir, f"sailfish-faceunlock-{lang}.qm")
        subprocess.run(
            lrelease.split() + [ts_path, "-qm", qm_path],
            cwd=ROOT,
            check=True,
            stdout=subprocess.DEVNULL,
        )
        produced[lang] = qm_path

    for alias, base in sorted(aliases.items()):
        if base in produced:
            shutil.copyfile(produced[base], os.path.join(qm_dir, f"sailfish-faceunlock-{alias}.qm"))
            produced[alias] = os.path.join(qm_dir, f"sailfish-faceunlock-{alias}.qm")

    missing_locales = [l for l in SAILFISH_LOCALES if l not in produced and not l.startswith("en")]
    print(f"catalogues: {len(produced)} (locales falling back to English: {', '.join(missing_locales) or 'none'})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
