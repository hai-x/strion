use std::cell::RefCell;
use std::collections::HashMap;

use regex::{Captures, Regex};

use crate::error::{Error, StrionErrType};
use crate::result::Result;

pub fn normalize_range(len: usize, start: i32, end: i32) -> Result<(u32, u32)> {
  let len = len as i64;
  let mut start = start as i64;
  let mut end = end as i64;
  if len > 0 {
    while start < 0 {
      start += len;
    }
    while end < 0 {
      end += len;
    }
  }
  if end > len {
    return Err(Error::from_reason(
      StrionErrType::Range,
      "end is out of bounds",
    ));
  }
  Ok((start as u32, end as u32))
}

/// JS `\s` / `String.prototype.trim` whitespace set
#[inline]
pub fn is_js_space(c: char) -> bool {
  matches!(
    c,
    '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
      ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
  )
}

#[inline]
pub fn is_js_space_byte(b: u8) -> bool {
  matches!(b, b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | b' ')
}

/// true when `s` has a char outside JS whitespace
pub fn has_non_space(s: &str) -> bool {
  let bytes = s.as_bytes();
  // ascii fast path
  let mut i = 0;
  while i < bytes.len() {
    let b = bytes[i];
    if b >= 0x80 {
      return s[i..].chars().any(|c| !is_js_space(c));
    }
    if !is_js_space_byte(b) {
      return true;
    }
    i += 1;
  }
  false
}

thread_local! {
  static REGEX_CACHE: RefCell<HashMap<String, Regex>> = RefCell::new(HashMap::new());
}

pub fn cached_regex(pattern: &str) -> Result<Regex> {
  REGEX_CACHE.with(|cache| {
    if let Some(re) = cache.borrow().get(pattern) {
      return Ok(re.clone());
    }
    let re = Regex::new(pattern).map_err(|e| {
      Error::from_reason(
        StrionErrType::Type,
        &format!("Invalid regular expression: {e}"),
      )
    })?;
    let mut cache = cache.borrow_mut();
    if cache.len() >= 64 {
      cache.clear();
    }
    cache.insert(pattern.to_owned(), re.clone());
    Ok(re)
  })
}

/// Expand `$$`, `$&`, `$n` like magic-string does
pub fn expand_replacement(replacement: &str, caps: &Captures) -> String {
  if !replacement.contains('$') {
    return replacement.to_owned();
  }
  let bytes = replacement.as_bytes();
  let mut out = String::with_capacity(replacement.len());
  let mut i = 0;
  let mut lit_start = 0;
  while i < bytes.len() {
    if bytes[i] == b'$' && i + 1 < bytes.len() {
      let n = bytes[i + 1];
      if n == b'$' || n == b'&' || n.is_ascii_digit() {
        out.push_str(&replacement[lit_start..i]);
        if n == b'$' {
          out.push('$');
          i += 2;
        } else if n == b'&' {
          out.push_str(caps.get(0).map(|m| m.as_str()).unwrap_or(""));
          i += 2;
        } else {
          let mut j = i + 1;
          while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
          }
          let digits = &replacement[i + 1..j];
          match digits.parse::<usize>() {
            Ok(num) if num < caps.len() => {
              out.push_str(caps.get(num).map(|m| m.as_str()).unwrap_or(""));
            }
            _ => {
              out.push('$');
              out.push_str(digits);
            }
          }
          i = j;
        }
        lit_start = i;
        continue;
      }
    }
    i += 1;
  }
  out.push_str(&replacement[lit_start..]);
  out
}

pub fn guess_indent(code: &str) -> Result<String> {
  let mut tabbed = 0usize;
  let mut spaced = 0usize;
  let mut min_spaces = usize::MAX;
  for line in code.split('\n') {
    let b = line.as_bytes();
    if b.first() == Some(&b'\t') {
      tabbed += 1;
    } else if b.len() >= 2 && b[0] == b' ' && b[1] == b' ' {
      spaced += 1;
      let n = b.iter().take_while(|&&c| c == b' ').count();
      min_spaces = min_spaces.min(n);
    }
  }
  if tabbed >= spaced || (tabbed == 0 && spaced == 0) {
    return Ok("\t".to_string());
  }
  Ok(" ".repeat(min_spaces))
}

pub fn get_relative_path(from: &str, to: &str) -> String {
  let from_parts: Vec<&str> = from.split(&['/', '\\'][..]).collect();
  let to_parts: Vec<&str> = to.split(&['/', '\\'][..]).collect();

  let mut from_parts_clone = from_parts.clone();
  from_parts_clone.pop();

  let mut common_length = 0;
  while common_length < from_parts_clone.len() && common_length < to_parts.len() {
    if from_parts_clone[common_length] == to_parts[common_length] {
      common_length += 1;
    } else {
      break;
    }
  }

  let mut relative_path = Vec::new();

  for _ in common_length..from_parts_clone.len() {
    relative_path.push("..");
  }

  for part in &to_parts[common_length..] {
    relative_path.push(part);
  }

  relative_path.join("/")
}
