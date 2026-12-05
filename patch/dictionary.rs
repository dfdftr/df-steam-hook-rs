use anyhow::Result;
use std::collections::{BTreeSet, HashMap};
use std::io::prelude::*;

use crate::constants::PATH_DICTIONARY;
use crate::encoding::Encoding;
use crate::template::Templates;
use crate::utils;

/// Дополнительные словари. Все *.csv из этой папки читаются по алфавиту (01-..., 02-...).
/// Ваш dictionary.csv главнее всех, дальше по порядку файлов: первый найденный перевод побеждает.
const PATH_EXTRA_DIR: &str = "./dfint-data/extra";

#[static_init::dynamic]
pub static DICTIONARY: Dictionary = Dictionary::new(PATH_DICTIONARY);

#[allow(dead_code)]
pub struct Dictionary {
  map: HashMap<Vec<u8>, Vec<u8>>,
  templates: Templates,
  path: &'static str,
}

impl Dictionary {
  pub fn new(path: &'static str) -> Self {
    let mut map = match Dictionary::load(path) {
      Ok(value) => value,
      Err(_) => {
        log::error!("unable to load dictionary {path}");
        utils::message_box(
          "dfint hook error",
          format!("Unable to load dictionary {path}").as_str(),
          utils::MessageIconType::Warning,
        );
        HashMap::<Vec<u8>, Vec<u8>>::new()
      }
    };
    Self::load_extra(&mut map);
    let templates = Templates::load();
    Self { map, templates, path }
  }

  pub fn get(&self, key: &[u8]) -> Option<&Vec<u8>> {
    self.map.get(key)
  }

  /// Same as `get`, but first tries the templates with {1} {2} (see template.rs) and
  /// writes strings that are not found anywhere to the log (see misslog.rs).
  /// Returns the translation with the trailing 0, like the values of the map.
  pub fn lookup(&self, func: &'static str, key: &[u8]) -> Option<Vec<u8>> {
    if let Some(found) = self.map.get(key) {
      return Some(found.clone());
    }
    if let Some(mut translated) = self.templates.translate_cached(key, &|slot| self.resolve(slot, 1)) {
      translated.push(0);
      return Some(translated);
    }
    crate::misslog::miss(func, key);
    None
  }

  /// Translation of a piece that the game put into {N}: exact match (also without "the"/"a"/"an"),
  /// then a template. Returns the text without the trailing 0.
  fn resolve(&self, slot: &[u8], depth: u8) -> Option<Vec<u8>> {
    const MAX_DEPTH: u8 = 3;
    let strip_nul = |v: &Vec<u8>| -> Vec<u8> {
      let mut v = v.clone();
      if v.last() == Some(&0) {
        v.pop();
      }
      v
    };
    if let Some(found) = self.map.get(slot) {
      return Some(strip_nul(found));
    }
    for article in [&b"the "[..], &b"The "[..], &b"a "[..], &b"A "[..], &b"an "[..], &b"An "[..]] {
      if let Some(rest) = slot.strip_prefix(article) {
        if let Some(found) = self.map.get(rest) {
          return Some(strip_nul(found));
        }
      }
    }
    if depth < MAX_DEPTH {
      return self.templates.translate(slot, &|inner| self.resolve(inner, depth + 1));
    }
    None
  }

  pub fn size(&self) -> usize {
    self.map.len()
  }

  pub fn templates_size(&self) -> usize {
    self.templates.len()
  }

  pub fn _data(&self) -> &HashMap<Vec<u8>, Vec<u8>> {
    &self.map
  }

  pub fn _reload(&mut self) -> Result<()> {
    let mut map = Self::load(self.path)?;
    Self::load_extra(&mut map);
    self.map = map;
    self.templates = Templates::load();
    Ok(())
  }

  /// Converts UTF-8 text to the one-byte encoding of the game font.
  /// ASCII stays as is, other characters are looked up in `[maps.utf]` of dfint-data/encoding.toml
  /// (the same table that is used for keyboard input). Unknown characters become '?'.
  fn utf8_to_game(text: &str) -> Vec<u8> {
    let encoding = Encoding::new();
    let mut out: Vec<u8> = Vec::with_capacity(text.len());
    let mut unknown: usize = 0;
    for ch in text.chars() {
      if ch.is_ascii() {
        out.push(ch as u8);
        continue;
      }
      match Self::char_to_game(ch, &encoding) {
        Some(b) => out.push(b),
        None => {
          unknown += 1;
          if unknown <= 20 {
            log::warn!("dictionary: character {:?} (U+{:04X}) is not in [maps.utf] of encoding.toml", ch, ch as u32);
          }
          out.push(b'?');
        }
      }
    }
    if unknown > 0 {
      log::warn!("dictionary: {} characters were replaced with '?'", unknown);
    }
    out
  }

  fn char_to_game(ch: char, encoding: &Encoding) -> Option<u8> {
    let mut buf = [0u8; 4];
    let bytes = ch.encode_utf8(&mut buf).as_bytes();
    let mut key: u32 = 0;
    for (i, b) in bytes.iter().enumerate() {
      key |= (*b as u32) << (8 * i);
    }
    encoding.utf.get(&key).copied()
  }

  /// Like `utf8_to_game`, but for extra dictionaries: a line with a character that is not in the
  /// encoding is dropped instead of getting '?' (the missing character is returned in Err).
  pub(crate) fn line_to_game(text: &str, encoding: &Encoding) -> std::result::Result<Vec<u8>, char> {
    let mut out: Vec<u8> = Vec::with_capacity(text.len());
    for ch in text.chars() {
      if ch.is_ascii() {
        out.push(ch as u8);
        continue;
      }
      match Self::char_to_game(ch, encoding) {
        Some(b) => out.push(b),
        None => return Err(ch),
      }
    }
    Ok(out)
  }

  fn load(path: &str) -> Result<HashMap<Vec<u8>, Vec<u8>>> {
    let mut file = std::fs::File::open(path)?;
    let mut raw: Vec<u8> = Vec::new();
    file.read_to_end(&mut raw)?;

    // skip UTF-8 BOM (LibreOffice/Excel can add it)
    let body: &[u8] = if raw.starts_with(&[0xEF, 0xBB, 0xBF]) { &raw[3..] } else { &raw[..] };

    // UTF-8 file -> convert to the game encoding; anything else is the old one-byte format, used as is
    let contents: Vec<u8> = match std::str::from_utf8(body) {
      Ok(text) => Self::utf8_to_game(text),
      Err(_) => body.to_vec(),
    };

    let mut map = HashMap::<Vec<u8>, Vec<u8>>::new();
    const QUOTE: &u8 = &b"\""[0];
    for item in regex::bytes::Regex::new(r#"(?-u)"(.+)","(.+)""#)?.captures_iter(&contents) {
      let mut k = item[1].to_vec();
      let mut v = item[2].to_vec();
      v.push(0);
      k.dedup_by(|a, b| a == QUOTE && b == QUOTE);
      v.dedup_by(|a, b| a == QUOTE && b == QUOTE);
      map.insert(k, v);
    }
    Ok(map)
  }

  /// Adds entries from dfint-data/extra/*.csv. Existing entries are never replaced,
  /// so dictionary.csv (and the files with a smaller number in the name) always win.
  fn load_extra(map: &mut HashMap<Vec<u8>, Vec<u8>>) {
    let dir = match std::fs::read_dir(PATH_EXTRA_DIR) {
      Ok(dir) => dir,
      Err(_) => return, // no extra folder - nothing to do
    };
    let mut files: Vec<std::path::PathBuf> = dir
      .filter_map(|e| e.ok())
      .map(|e| e.path())
      .filter(|p| p.extension().map_or(false, |x| x.eq_ignore_ascii_case("csv")))
      .collect();
    files.sort();
    if files.is_empty() {
      return;
    }

    let encoding = Encoding::new();
    if !encoding.parsed {
      log::error!("extra dictionaries skipped: unable to read {}", crate::constants::PATH_ENCODING);
      return;
    }
    let re = match regex::bytes::Regex::new(r#"(?-u)"(.+)","(.+)""#) {
      Ok(re) => re,
      Err(_) => return,
    };
    const QUOTE: &u8 = &b"\""[0];

    for file in files {
      let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
      let raw = match std::fs::read(&file) {
        Ok(raw) => raw,
        Err(err) => {
          log::warn!("extra dictionary {name}: {err}");
          continue;
        }
      };
      let body: &[u8] = if raw.starts_with(&[0xEF, 0xBB, 0xBF]) { &raw[3..] } else { &raw[..] };
      let text = match std::str::from_utf8(body) {
        Ok(text) => text,
        Err(_) => {
          log::warn!("extra dictionary {name}: not a UTF-8 file, skipped");
          continue;
        }
      };

      let (mut added, mut existed, mut dropped) = (0usize, 0usize, 0usize);
      let mut missing: BTreeSet<char> = BTreeSet::new();
      for line in text.lines() {
        let converted = match Self::line_to_game(line, &encoding) {
          Ok(bytes) => bytes,
          Err(ch) => {
            dropped += 1;
            missing.insert(ch);
            continue;
          }
        };
        let item = match re.captures(&converted) {
          Some(item) => item,
          None => continue,
        };
        let mut k = item[1].to_vec();
        let mut v = item[2].to_vec();
        v.push(0);
        k.dedup_by(|a, b| a == QUOTE && b == QUOTE);
        v.dedup_by(|a, b| a == QUOTE && b == QUOTE);
        if map.contains_key(&k) {
          existed += 1;
        } else {
          map.insert(k, v);
          added += 1;
        }
      }
      log::info!("extra dictionary {name}: added {added}, already had {existed}, dropped {dropped}");
      if !missing.is_empty() {
        let list: String = missing.iter().take(30).collect();
        log::warn!("extra dictionary {name}: lines with characters that are not in [maps.utf] were dropped: {list}");
      }
    }
  }
}
