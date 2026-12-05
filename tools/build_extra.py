#!/usr/bin/env python3
"""Конвертирует translations/*.tsv (английский<TAB>русский) в dfint-data/extra/*.csv.

Формат выхода тот же, что у dictionary.csv:  "ключ","перевод"   (UTF-8)
Порядок файлов = приоритет: чем меньше число в начале имени, тем он важнее.
Ваш dictionary.csv всегда главнее всех файлов из extra/.
Использование:  python3 tools/build_extra.py [папка_translations] [папка_выхода]
"""
import sys
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8")  # чтобы русский текст не ломал консоль Windows

# (файл, номер приоритета). Файлов нет в списке -> не используются.
FILES = [
    "overrides", "ui", "ui-extra", "ui-extra2", "terms", "bodyparts", "gems",
    "build-phrases", "raw-descriptions", "prefs", "values", "persona",
    "thought-causes", "beast-terms", "beast-parts", "dfhack",
]

src = Path(sys.argv[1] if len(sys.argv) > 1 else "translations")
dst = Path(sys.argv[2] if len(sys.argv) > 2 else "extra")
dst.mkdir(parents=True, exist_ok=True)
for old in dst.glob("*.csv"):
    old.unlink()


def q(s: str) -> str:
    return '"' + s.replace('"', '""') + '"'


total = 0
for i, name in enumerate(FILES, start=1):
    path = src / f"{name}.tsv"
    if not path.exists():
        print(f"skip (нет файла): {path}")
        continue
    seen = set()
    rows = []
    skipped = 0
    for line in path.read_text(encoding="utf-8-sig").split("\n"):
        line = line.rstrip("\r")
        if not line or line.startswith("#"):
            continue
        cols = line.split("\t")
        if len(cols) != 2:
            skipped += 1
            continue
        key, val = cols
        # шаблоны с {1} сюда не попадают (для них отдельный модуль), пустое и многострочное тоже
        if not key.strip() or not val.strip() or "{" in key or "\\n" in key or "\\n" in val:
            skipped += 1
            continue
        if key in seen:
            continue
        seen.add(key)
        rows.append(f"{q(key)},{q(val)}")
    out = dst / f"{i:02d}-{name}.csv"
    out.write_text("\n".join(rows) + "\n", encoding="utf-8")
    total += len(rows)
    print(f"{out.name:28} {len(rows):6} строк (пропущено {skipped})")
print(f"итого {total}")
