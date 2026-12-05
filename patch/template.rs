//! Шаблоны с {1} {2} ... (перевод предложений, в которые игра подставляет имена и слова).
//!
//! Файл ./dfint-data/templates.csv собирает tools/build_extra.py, формат тот же, что у dictionary.csv:
//!   "When {1} becomes exasperated, {2} begins to speak very deliberately","Когда {1} становится раздражённым, {2} начинает говорить очень медленно"
//! Порядок строк = приоритет (build_extra.py ставит более конкретные шаблоны раньше общих).
//!
//! Как работает:
//!  1. из английского ключа делается regex:  ^When (.+?) becomes exasperated, (.+?) begins to speak very deliberately$
//!     (regex компилируется лениво, только для шаблонов, которые прошли предфильтр);
//!  2. предфильтр: Aho-Corasick по самому длинному куску текста между {N}, плюс проверка начала и конца строки;
//!  3. то, что попало в {N}, переводится словарём (точное совпадение, потом тоже шаблоном, глубина 2).
//!     Не нашлось (имена и т.п.) - остаётся как есть;
//!  4. результат (и промах тоже) кэшируется: игра перерисовывает одни и те же строки каждый кадр.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use aho_corasick::{AhoCorasick, MatchKind};
use regex::bytes::{Regex, RegexBuilder};

use crate::dictionary::Dictionary;
use crate::encoding::Encoding;

pub const PATH_TEMPLATES: &str = "./dfint-data/templates.csv";

// предел кэша (при переполнении очищается целиком) и длина строки, длиннее которой шаблоны не ищем
const CACHE_MAX: usize = 30_000;
const MAX_LEN: usize = 2_000;

enum Piece {
  Lit(Vec<u8>),
  Slot(usize),
}

struct Template {
  pattern: String,
  re: OnceLock<Option<Regex>>,
  slots: Vec<usize>, // номера {N} в порядке групп захвата
  head: Vec<u8>,     // текст до первого {N}
  tail: Vec<u8>,     // текст после последнего {N}
  min_len: usize,
  out: Vec<Piece>,
}

#[derive(Default)]
pub struct Templates {
  items: Vec<Template>,
  matcher: Option<AhoCorasick>,
  owner: Vec<usize>, // номер образца в AhoCorasick -> номер шаблона
  cache: Mutex<HashMap<Vec<u8>, Option<Vec<u8>>>>,
}

/// "a {1} b {2}" -> (["a ", " b ", ""], [1, 2])
fn split_tokens(src: &[u8]) -> (Vec<Vec<u8>>, Vec<usize>) {
  let mut lits: Vec<Vec<u8>> = vec![Vec::new()];
  let mut slots: Vec<usize> = Vec::new();
  let mut i = 0;
  while i < src.len() {
    if src[i] == b'{' {
      let mut j = i + 1;
      while j < src.len() && src[j].is_ascii_digit() {
        j += 1;
      }
      if j > i + 1 && j < src.len() && src[j] == b'}' {
        let n = std::str::from_utf8(&src[i + 1..j]).ok().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
        slots.push(n);
        lits.push(Vec::new());
        i = j + 1;
        continue;
      }
    }
    lits.last_mut().unwrap().push(src[i]);
    i += 1;
  }
  (lits, slots)
}

fn escape_into(lit: &[u8], out: &mut String) {
  for &b in lit {
    if b.is_ascii_alphanumeric() || b == b' ' || b == b'_' {
      out.push(b as char);
    } else if b.is_ascii_graphic() {
      // экранируем только метасимволы regex
      if b"\\.+*?()|[]{}^$#&-~".contains(&b) {
        out.push('\\');
      }
      out.push(b as char);
    } else {
      out.push_str(&format!("\\x{:02X}", b));
    }
  }
}

/// добавляет байты, не допуская двойного пробела на стыке ("Urist " + " перебивает")
fn push_joined(out: &mut Vec<u8>, chunk: &[u8]) {
  let chunk = if out.last() == Some(&b' ') && chunk.first() == Some(&b' ') { &chunk[1..] } else { chunk };
  out.extend_from_slice(chunk);
}

fn split_spaces(s: &[u8]) -> (&[u8], &[u8], &[u8]) {
  let start = s.iter().position(|b| *b != b' ').unwrap_or(s.len());
  let end = s.iter().rposition(|b| *b != b' ').map(|i| i + 1).unwrap_or(start);
  (&s[..start], &s[start..end], &s[end..])
}

impl Templates {
  /// Читает dfint-data/templates.csv. Нет файла или кодировки - шаблонов просто нет.
  pub fn load() -> Self {
    let raw = match std::fs::read(PATH_TEMPLATES) {
      Ok(raw) => raw,
      Err(_) => return Self::default(),
    };
    let encoding = Encoding::new();
    if !encoding.parsed {
      log::error!("templates skipped: unable to read encoding.toml");
      return Self::default();
    }
    let text = match std::str::from_utf8(if raw.starts_with(&[0xEF, 0xBB, 0xBF]) { &raw[3..] } else { &raw[..] }) {
      Ok(text) => text,
      Err(_) => {
        log::warn!("templates: {PATH_TEMPLATES} is not a UTF-8 file, skipped");
        return Self::default();
      }
    };
    let re = match regex::bytes::Regex::new(r#"(?-u)"(.+)","(.+)""#) {
      Ok(re) => re,
      Err(_) => return Self::default(),
    };
    const QUOTE: &u8 = &b"\""[0];
    let (mut pairs, mut dropped) = (Vec::new(), 0usize);
    for line in text.lines() {
      let converted = match Dictionary::line_to_game(line, &encoding) {
        Ok(bytes) => bytes,
        Err(_) => {
          dropped += 1; // в строке символ, которого нет в [maps.utf]
          continue;
        }
      };
      if let Some(item) = re.captures(&converted) {
        let mut k = item[1].to_vec();
        let mut v = item[2].to_vec();
        k.dedup_by(|a, b| a == QUOTE && b == QUOTE);
        v.dedup_by(|a, b| a == QUOTE && b == QUOTE);
        pairs.push((k, v));
      }
    }
    let result = Self::from_pairs(pairs);
    log::info!("templates {PATH_TEMPLATES}: loaded {}, dropped (unknown characters) {dropped}", result.len());
    result
  }

  /// pairs: (английский шаблон, перевод), оба в кодировке игры, порядок = приоритет
  pub fn from_pairs(pairs: Vec<(Vec<u8>, Vec<u8>)>) -> Self {
    let mut items: Vec<Template> = Vec::new();
    let mut keywords: Vec<Vec<u8>> = Vec::new();
    let mut owner: Vec<usize> = Vec::new();
    for (key, val) in pairs {
      let (lits, slots) = split_tokens(&key);
      // без {N} это обычная строка словаря; без текста шаблон подошёл бы всему
      let keyword = match lits.iter().max_by_key(|l| l.len()) {
        Some(k) if !slots.is_empty() && !k.is_empty() => k.clone(),
        _ => continue,
      };
      let mut pattern = String::from("^");
      for (i, lit) in lits.iter().enumerate() {
        escape_into(lit, &mut pattern);
        if i < slots.len() {
          pattern.push_str("(.+?)");
        }
      }
      pattern.push('$');

      let (vlits, vslots) = split_tokens(&val);
      let mut out: Vec<Piece> = Vec::new();
      for (i, lit) in vlits.into_iter().enumerate() {
        if !lit.is_empty() {
          out.push(Piece::Lit(lit));
        }
        if let Some(n) = vslots.get(i) {
          out.push(Piece::Slot(*n));
        }
      }
      let min_len = lits.iter().map(|l| l.len()).sum::<usize>() + slots.len();
      keywords.push(keyword);
      owner.push(items.len());
      items.push(Template {
        pattern,
        re: OnceLock::new(),
        head: lits.first().cloned().unwrap_or_default(),
        tail: lits.last().cloned().unwrap_or_default(),
        slots,
        min_len,
        out,
      });
    }
    let matcher = if keywords.is_empty() {
      None
    } else {
      match AhoCorasick::builder().match_kind(MatchKind::Standard).build(&keywords) {
        Ok(ac) => Some(ac),
        Err(err) => {
          log::error!("templates: unable to build matcher: {err}");
          return Self::default();
        }
      }
    };
    Self { items, matcher, owner, cache: Mutex::new(HashMap::new()) }
  }

  pub fn len(&self) -> usize {
    self.items.len()
  }

  /// Для верхнего уровня (хуки): с кэшем. Возвращает перевод без завершающего нуля.
  pub fn translate_cached(&self, input: &[u8], resolve: &dyn Fn(&[u8]) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    if self.items.is_empty() || input.len() < 4 || input.len() > MAX_LEN || !input.iter().any(|b| b.is_ascii_alphabetic()) {
      return None;
    }
    if let Ok(cache) = self.cache.lock() {
      if let Some(hit) = cache.get(input) {
        return hit.clone();
      }
    }
    let result = self.translate(input, resolve);
    if let Ok(mut cache) = self.cache.lock() {
      if cache.len() >= CACHE_MAX {
        cache.clear();
      }
      cache.insert(input.to_vec(), result.clone());
    }
    result
  }

  /// Без кэша (для вложенных вызовов из `resolve`).
  pub fn translate(&self, input: &[u8], resolve: &dyn Fn(&[u8]) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    let matcher = self.matcher.as_ref()?;
    let mut candidates: Vec<usize> =
      matcher.find_overlapping_iter(input).map(|m| self.owner[m.pattern().as_usize()]).collect();
    candidates.sort_unstable(); // порядок в файле = приоритет
    candidates.dedup();

    for idx in candidates {
      let t = &self.items[idx];
      if input.len() < t.min_len || !input.starts_with(&t.head) || !input.ends_with(&t.tail) {
        continue;
      }
      let re = match t
        .re
        .get_or_init(|| RegexBuilder::new(&t.pattern).unicode(false).dot_matches_new_line(true).build().ok())
      {
        Some(re) => re,
        None => continue,
      };
      let caps = match re.captures(input) {
        Some(caps) => caps,
        None => continue,
      };
      let mut out: Vec<u8> = Vec::with_capacity(input.len() * 2);
      for piece in &t.out {
        match piece {
          Piece::Lit(bytes) => push_joined(&mut out, bytes),
          Piece::Slot(n) => {
            if let Some(g) = t.slots.iter().position(|s| s == n) {
              let raw: &[u8] = caps.get(g + 1).map(|m| m.as_bytes()).unwrap_or(&[]);
              let (lead, core, trail) = split_spaces(raw);
              push_joined(&mut out, lead);
              let translated = if core.is_empty() { None } else { resolve(core) };
              match translated {
                Some(bytes) => push_joined(&mut out, &bytes),
                None => push_joined(&mut out, core),
              }
              push_joined(&mut out, trail);
            }
          }
        }
      }
      return Some(out);
    }
    None
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn example_from_readme() {
    let t = Templates::from_pairs(vec![(
      b"When {1} becomes exasperated, {2} begins to speak very deliberately".to_vec(),
      b"Kogda {1} stanovitsya razdrazhennym, {2} nachinaet govorit' ochen' medlenno".to_vec(),
    )]);
    let no_dict = |_: &[u8]| None;
    let got = t.translate(b"When Urist becomes exasperated, Bob begins to speak very deliberately", &no_dict);
    assert_eq!(got.unwrap(), b"Kogda Urist stanovitsya razdrazhennym, Bob nachinaet govorit' ochen' medlenno".to_vec());
    assert!(t.translate(b"When Urist becomes happy", &no_dict).is_none());
  }

  #[test]
  fn slot_is_translated_and_spaces_collapse() {
    let t = Templates::from_pairs(vec![(b"{1}interrupts others".to_vec(), b"{1} perebivaet drugih".to_vec())]);
    let dict = |s: &[u8]| if s == b"dwarf" { Some(b"dvarf".to_vec()) } else { None };
    assert_eq!(t.translate(b"dwarf interrupts others", &dict).unwrap(), b"dvarf perebivaet drugih".to_vec());
  }
}
