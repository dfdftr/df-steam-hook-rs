//! Debug log of strings that were NOT found in the dictionary.
//!
//! One line per unique (hook, string) pair, written at "debug" level (set `log_level = 1` in
//! dfint-data/config.toml). The line shows:
//!   MISS <hook> len=<bytes> sp=[lead,trail,dbl] from=[<caller offsets>] "<string>"
//! `from` lists up to 4 return addresses inside "Dwarf Fortress.exe" (offset from the module base),
//! the first one is the game function that called the hooked function.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

// maximum number of unique strings written to the log (protects the log size)
const MAX_UNIQUE: usize = 20_000;
// strings longer than this are cut in the log
const MAX_SHOWN: usize = 300;
// set to false if the game hangs or stutters badly while the log is being written
const WITH_CALLERS: bool = false;
// log misses only from these hooks (they draw text on the screen);
// add "std_string_ctor", "string_copy_n", etc. here if some interface strings are missing
const ONLY_HOOKS: &[&str] = &["addst", "addst_top", "addst_flag"];

static SEEN: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

fn first_time(func: &str, value: &[u8]) -> bool {
  let mut hasher = std::collections::hash_map::DefaultHasher::new();
  func.hash(&mut hasher);
  value.hash(&mut hasher);
  let id = hasher.finish();
  match SEEN.lock() {
    Ok(mut guard) => {
      let set = guard.get_or_insert_with(HashSet::new);
      if set.len() >= MAX_UNIQUE {
        return false;
      }
      set.insert(id)
    }
    Err(_) => false,
  }
}

fn spaces(value: &[u8]) -> String {
  let mut marks: Vec<&str> = Vec::new();
  if value.first() == Some(&b' ') {
    marks.push("lead");
  }
  if value.last() == Some(&b' ') {
    marks.push("trail");
  }
  if value.windows(2).any(|w| w == b"  ") {
    marks.push("dbl");
  }
  marks.join(",")
}

#[cfg(target_os = "windows")]
fn callers() -> String {
  use winapi::um::libloaderapi::{
    GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
  };
  let base = *crate::utils::MODULE;
  let mut found: Vec<String> = Vec::new();
  backtrace::trace(|frame| {
    let ip = frame.ip() as usize;
    let mut module = std::ptr::null_mut();
    let ok = unsafe {
      GetModuleHandleExW(
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        ip as *const u16,
        &mut module,
      )
    };
    if ok != 0 && module as usize == base && ip >= base {
      found.push(format!("{:x}", ip - base));
    }
    found.len() < 4
  });
  found.join(" ")
}

#[cfg(not(target_os = "windows"))]
fn callers() -> String {
  String::new()
}

pub fn miss(func: &'static str, value: &[u8]) {
  if !log::log_enabled!(log::Level::Debug) {
    return;
  }
  if !ONLY_HOOKS.contains(&func) {
    return;
  }
  // skip empty strings and strings without a single latin letter (numbers, symbols)
  if value.is_empty() || !value.iter().any(|b| b.is_ascii_alphabetic()) {
    return;
  }
  if !first_time(func, value) {
    return;
  }
  let shown = &value[..value.len().min(MAX_SHOWN)];
  let text = String::from_utf8_lossy(shown);
  log::debug!(
    "MISS {} len={} sp=[{}] from=[{}] {:?}",
    func,
    value.len(),
    spaces(value),
    if WITH_CALLERS { callers() } else { String::new() },
    text
  );
}
