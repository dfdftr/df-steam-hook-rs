#!/usr/bin/env python3
"""Конвертирует translations/*.tsv в файлы для хука.

Выход (UTF-8, формат "ключ","перевод" как у dictionary.csv):
  <out>/NN-<имя>.csv   точные строки (без {N}); порядок NN = приоритет, dictionary.csv главнее всех
  <out>/../templates.csv   шаблоны с {1} {2} ... (для src/template.rs); порядок строк = приоритет

Форматы входных файлов:
  2 колонки:  английский<TAB>русский
  4 колонки:  группа<TAB>kind<TAB>английский<TAB>русский   (sentences, thoughts, combat, ...)
              берутся только строки kind=core; prefix/suffix (составные фразы) пока не используются

Использование:  python3 tools/build_extra.py [translations] [папка_extra]
"""
import re
import sys
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8")

# (файл, номер приоритета для точных строк). Файла нет -> пропускается.
FILES = [
    "overrides", "ui", "ui-extra", "ui-extra2", "terms", "bodyparts", "gems",
    "build-phrases", "raw-descriptions", "prefs", "values", "persona",
    "thought-causes", "beast-terms", "beast-parts", "dfhack",
    # из df-ja: тут и точные фразы, и шаблоны с {N}
    "sentences-fix", "quotes", "thoughts", "combat", "beast-desc", "paragraphs", "sentences",
]
# порядок для шаблонов: ручные правки раньше автоматических
TEMPLATE_ORDER = [
    "overrides", "sentences-fix", "paragraphs", "quotes", "thoughts", "combat",
    "beast-desc", "sentences", "ui", "ui-extra", "ui-extra2", "terms", "build-phrases",
    "raw-descriptions", "prefs", "values", "persona", "thought-causes", "dfhack",
]

SLOT = re.compile(r"\{(\d+)\}")
ADJACENT = re.compile(r"\{\d+\}\{\d+\}")


def q(s: str) -> str:
    return '"' + s.replace('"', '""') + '"'


def read_rows(path: Path):
    """-> [(group, key, value)]; group = 'manual', hex-адрес или ''."""
    rows = []
    for line in path.read_text(encoding="utf-8-sig").split("\n"):
        line = line.rstrip("\r")
        if not line or line.startswith("#"):
            continue
        cols = line.split("\t")
        if len(cols) == 2:
            rows.append(("", cols[0], cols[1]))
        elif len(cols) == 4 and cols[1] == "core":
            rows.append((cols[0], cols[2], cols[3]))
    return rows


def template_ok(group: str, key: str, val: str) -> bool:
    """Отсекаем шаблоны, которые совпали бы почти с любой строкой."""
    if "{REST}" in key or "{REST}" in val:
        return False                              # нужны prefix/suffix
    if ADJACENT.search(key):
        return False                              # {1}{2}: граница неоднозначна
    slots = set(SLOT.findall(key))
    if not slots or not set(SLOT.findall(val)) <= slots:
        return False                              # в переводе есть слот, которого нет в оригинале
    literal = SLOT.sub("", key)
    letters = sum(c.isalpha() for c in literal)
    return letters >= (2 if group == "manual" else 4)


src = Path(sys.argv[1] if len(sys.argv) > 1 else "translations")
dst = Path(sys.argv[2] if len(sys.argv) > 2 else "extra")
dst.mkdir(parents=True, exist_ok=True)
for old in dst.glob("*.csv"):
    old.unlink()

total = 0
templates = []          # (-длина литерала, порядок файла, номер строки, key, val)
tseen = set()
for i, name in enumerate(FILES, start=1):
    path = src / f"{name}.tsv"
    if not path.exists():
        print(f"skip (нет файла): {path}")
        continue
    seen, rows, skipped = set(), [], 0
    for group, key, val in read_rows(path):
        if not key.strip() or not val.strip() or "\\n" in key or "\\n" in val:
            skipped += 1
            continue
        if "{" in key:
            continue                                   # шаблоны собираем ниже
        if key in seen:
            continue
        seen.add(key)
        rows.append(f"{q(key)},{q(val)}")
    out = dst / f"{i:02d}-{name}.csv"
    out.write_text("\n".join(rows) + "\n", encoding="utf-8")
    total += len(rows)
    print(f"{out.name:28} {len(rows):6} строк (пропущено {skipped})")

t_total = t_bad = 0
for order, name in enumerate(TEMPLATE_ORDER):
    path = src / f"{name}.tsv"
    if not path.exists():
        continue
    for n, (group, key, val) in enumerate(read_rows(path)):
        if "{" not in key:
            continue
        if not val.strip() or "\\n" in key or "\\n" in val or key in tseen:
            continue
        if not template_ok(group, key, val):
            t_bad += 1
            continue
        tseen.add(key)
        # дубликаты уже отсеяны по приоритету файла; дальше конкретные шаблоны (длинный литерал) раньше общих
        templates.append((-len(SLOT.sub("", key)), order, n, key, val))

templates.sort()
tpl_path = dst.parent / "templates.csv"
tpl_path.write_text("".join(f"{q(k)},{q(v)}\n" for _, _, _, k, v in templates), encoding="utf-8")
print(f"{tpl_path.name:28} {len(templates):6} шаблонов (отброшено слишком общих: {t_bad})")
print(f"итого точных {total}")
