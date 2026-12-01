pub mod chunk;
pub mod error;
pub mod locator;
pub mod result;
pub mod sourcemap;
pub mod utils;

use std::{cell::OnceCell, collections::HashMap};

use chunk::{Chunk, NONE};
use error::{Error, StrionErrType};
use locator::Locator;
use result::Result;
use sourcemap::{
  bit_set::BitSet,
  mappings::{
    utf16_len, DecodedSink, EncodedSink, FlatDecodedSink, MappingSink, MappingsBuilder,
    SOURCE_INDEX,
  },
  DecodedMap, FlatDecodedMap, SourceMap, SOURCEMAP_VERSION,
};
use utils::{
  cached_regex, expand_replacement, get_relative_path, guess_indent, has_non_space, is_js_space,
  normalize_range,
};

#[derive(Clone)]
pub struct GenerateMapOptions {
  pub file: Option<String>,
  pub source: Option<String>,
  pub source_root: Option<String>,
  pub include_content: Option<bool>,
  pub hires: Option<bool>,
}

impl Default for GenerateMapOptions {
  fn default() -> Self {
    Self {
      file: None,
      source_root: None,
      source: Some(String::default()),
      include_content: Some(false),
      hires: Some(false),
    }
  }
}

#[derive(Clone)]
pub struct OverwriteOptions {
  pub content_only: Option<bool>,
  pub store_name: Option<bool>,
  pub overwrite: Option<bool>,
}

impl Default for OverwriteOptions {
  fn default() -> Self {
    Self {
      content_only: Some(false),
      store_name: Some(false),
      overwrite: Some(false),
    }
  }
}

#[derive(Clone)]
pub enum IndentExclusionRanges {
  Single(Vec<u32>),
  Nested(Vec<Vec<u32>>),
}

#[derive(Clone)]
pub struct MagicStringOptions {
  pub filename: Option<String>,
  pub indent_exclusion_ranges: Option<IndentExclusionRanges>,
  pub ignore_list: Option<bool>,
}

impl Default for MagicStringOptions {
  fn default() -> Self {
    Self {
      filename: Some(String::default()),
      indent_exclusion_ranges: None,
      ignore_list: Some(false),
    }
  }
}

#[derive(Default)]
pub struct IndentOptions {
  pub exclude: Option<Vec<Vec<u32>>>,
  pub indent_start: Option<bool>,
}

/// Leading / trailing run matcher used by `trim*`
enum Trimmer {
  Space,
  LineBreak,
  Regex(regex::Regex),
}

impl Trimmer {
  fn new(char_type: Option<&str>, start: bool) -> Result<Self> {
    Ok(match char_type {
      None | Some("\\s") => Trimmer::Space,
      Some("[\\r\\n]") => Trimmer::LineBreak,
      Some(t) => {
        let pat = if start {
          format!("^{t}+")
        } else {
          format!("{t}+$")
        };
        Trimmer::Regex(cached_regex(&pat)?)
      }
    })
  }

  /// bytes to strip from the front
  #[inline]
  fn start_len(&self, s: &str) -> usize {
    match self {
      Trimmer::Space => s.len() - s.trim_start_matches(is_js_space).len(),
      Trimmer::LineBreak => s.len() - s.trim_start_matches(['\r', '\n']).len(),
      Trimmer::Regex(re) => re.find(s).map(|m| m.end()).unwrap_or(0),
    }
  }

  /// bytes to strip from the back
  #[inline]
  fn end_len(&self, s: &str) -> usize {
    match self {
      Trimmer::Space => s.len() - s.trim_end_matches(is_js_space).len(),
      Trimmer::LineBreak => s.len() - s.trim_end_matches(['\r', '\n']).len(),
      Trimmer::Regex(re) => re.find(s).map(|m| s.len() - m.start()).unwrap_or(0),
    }
  }
}

#[inline]
fn strip_start(s: &mut String, t: &Trimmer) {
  let n = t.start_len(s);
  if n > 0 {
    s.drain(..n);
  }
}

#[inline]
fn strip_end(s: &mut String, t: &Trimmer) {
  let n = t.end_len(s);
  if n > 0 {
    let len = s.len();
    s.truncate(len - n);
  }
}

/// Port of `str.replace(/^[^\r\n]/gm, replacer)`
fn indent_string(s: &str, indent: &str, should_indent: &mut bool) -> String {
  let bytes = s.as_bytes();
  let lines = memchr::memchr_iter(b'\n', bytes).count() + 1;
  let mut out = String::with_capacity(s.len() + indent.len() * lines);
  let mut line_start = 0usize;
  loop {
    if line_start < bytes.len() {
      let b = bytes[line_start];
      if b != b'\r' && b != b'\n' {
        if *should_indent {
          out.push_str(indent);
        } else {
          *should_indent = true;
        }
      }
    }
    match memchr::memchr(b'\n', &bytes[line_start..]) {
      Some(p) => {
        out.push_str(&s[line_start..line_start + p + 1]);
        line_start += p + 1;
      }
      None => {
        out.push_str(&s[line_start..]);
        break;
      }
    }
  }
  out
}

/// Positions inside `[start, end)` of `bytes` that get an indent
fn indent_positions(
  bytes: &[u8],
  start: usize,
  end: usize,
  should_indent: &mut bool,
  excluded: Option<&[bool]>,
) -> Vec<u32> {
  let mut out = Vec::new();
  match excluded {
    Some(ex) => {
      let mut i = start;
      while i < end {
        if !ex.get(i).copied().unwrap_or(false) {
          let b = bytes[i];
          if b == b'\n' {
            *should_indent = true;
          } else if b != b'\r' && *should_indent {
            *should_indent = false;
            out.push(i as u32);
          }
        }
        i += 1;
      }
    }
    None => {
      let mut i = start;
      loop {
        if *should_indent {
          // skip line breaks
          while i < end && (bytes[i] == b'\n' || bytes[i] == b'\r') {
            i += 1;
          }
          if i >= end {
            break;
          }
          *should_indent = false;
          out.push(i as u32);
          i += 1;
        } else {
          match memchr::memchr(b'\n', &bytes[i..end]) {
            Some(p) => {
              *should_indent = true;
              i += p + 1;
            }
            None => break,
          }
        }
      }
    }
  }
  out
}

struct Utf16Entry {
  t: u32,
  b: u32,
  t_end: u32,
  b_end: u32,
}

/// UTF-16 <-> byte offset translation (non-ascii chars only)
pub struct Utf16Map {
  entries: Vec<Utf16Entry>,
  pub utf16_len: u32,
}

impl Utf16Map {
  pub fn build(s: &str) -> Self {
    let mut entries = Vec::new();
    let mut t = 0u32;
    for (b, ch) in s.char_indices() {
      let bl = ch.len_utf8() as u32;
      let tl = ch.len_utf16() as u32;
      if bl > 1 {
        entries.push(Utf16Entry {
          t,
          b: b as u32,
          t_end: t + tl,
          b_end: b as u32 + bl,
        });
      }
      t += tl;
    }
    Self {
      entries,
      utf16_len: t,
    }
  }

  #[inline]
  pub fn to_byte(&self, u: u32) -> u32 {
    match self.entries.binary_search_by(|e| e.t.cmp(&u)) {
      Ok(i) => self.entries[i].b,
      Err(0) => u,
      Err(i) => {
        let e = &self.entries[i - 1];
        if u < e.t_end {
          e.b
        } else {
          e.b_end + (u - e.t_end)
        }
      }
    }
  }

  #[inline]
  pub fn to_utf16(&self, b: u32) -> u32 {
    match self.entries.binary_search_by(|e| e.b.cmp(&b)) {
      Ok(i) => self.entries[i].t,
      Err(0) => b,
      Err(i) => {
        let e = &self.entries[i - 1];
        if b < e.b_end {
          e.t
        } else {
          e.t_end + (b - e.b_end)
        }
      }
    }
  }
}

pub struct MagicString {
  pub original: String,
  pub intro: String,
  pub outro: String,

  chunks: Vec<Chunk>,
  first_chunk: u32,
  last_chunk: u32,
  last_searched_chunk: u32,
  /// chunk ending at `original.len()` (original order)
  last_orig: u32,
  /// upper bound of inserted bytes; sizes `to_string`
  extra_len: usize,
  stored_names: Vec<String>,
  ignore_list: bool,
  sourcemap_locations: BitSet,
  indent_str: Option<String>,
  locator: OnceCell<Locator>,
  is_ascii: bool,
  utf16: OnceCell<Utf16Map>,
  raw_options: MagicStringOptions,
}

impl MagicString {
  pub fn new(original: impl Into<String>, options: Option<MagicStringOptions>) -> Self {
    let original: String = original.into();
    let options = options.unwrap_or_default();
    let len = original.len() as u32;
    let is_ascii = original.is_ascii();
    Self {
      original,
      intro: String::new(),
      outro: String::new(),
      chunks: vec![Chunk::new(0, len)],
      first_chunk: 0,
      last_chunk: 0,
      last_searched_chunk: 0,
      last_orig: 0,
      extra_len: 0,
      stored_names: Vec::new(),
      ignore_list: options.ignore_list.unwrap_or_default(),
      sourcemap_locations: BitSet::new(None),
      indent_str: None,
      locator: OnceCell::new(),
      is_ascii,
      utf16: OnceCell::new(),
      raw_options: options,
    }
  }

  #[inline]
  fn locator(&self) -> &Locator {
    self.locator.get_or_init(|| Locator::new(&self.original))
  }

  #[inline]
  fn utf16_map(&self) -> &Utf16Map {
    self.utf16.get_or_init(|| Utf16Map::build(&self.original))
  }

  /// true when the original is pure ascii
  #[inline]
  pub fn is_ascii(&self) -> bool {
    self.is_ascii
  }

  /// JS (UTF-16) index -> byte index; negatives wrap on the UTF-16 length
  pub fn js_index_to_byte(&self, index: i32) -> i32 {
    if self.is_ascii {
      return index;
    }
    let map = self.utf16_map();
    let len = map.utf16_len as i64;
    let mut i = index as i64;
    if len > 0 {
      while i < 0 {
        i += len;
      }
    }
    if i < 0 {
      return index;
    }
    if i >= len {
      return (self.original.len() as i64 + (i - len)).min(i32::MAX as i64) as i32;
    }
    map.to_byte(i as u32) as i32
  }

  /// byte index -> JS (UTF-16) index
  pub fn byte_to_js_index(&self, index: u32) -> u32 {
    if self.is_ascii {
      return index;
    }
    let map = self.utf16_map();
    if index as usize >= self.original.len() {
      return map.utf16_len + (index - self.original.len() as u32);
    }
    map.to_utf16(index)
  }

  /// (line, utf16 column) of a byte index
  fn locate_js(&self, index: u32, hint: &mut usize) -> (u32, u32) {
    let (line, line_start) = self.locator().line_of(index, hint);
    if self.is_ascii {
      return (line, index - line_start);
    }
    let col = self
      .original
      .get(line_start as usize..index as usize)
      .map(utf16_len)
      .unwrap_or(index - line_start);
    (line, col)
  }

  #[inline]
  fn chunk(&self, idx: u32) -> &Chunk {
    &self.chunks[idx as usize]
  }

  #[inline]
  fn chunk_mut(&mut self, idx: u32) -> &mut Chunk {
    &mut self.chunks[idx as usize]
  }

  pub fn add_sourcemap_location(&mut self, index: u32) -> &Self {
    self.sourcemap_locations.add(index as usize);
    self
  }

  pub fn append(&mut self, str: &str) -> Result<&mut Self> {
    self.extra_len += str.len();
    self.outro.push_str(str);
    Ok(self)
  }

  pub fn prepend(&mut self, str: &str) -> Result<&mut Self> {
    self.extra_len += str.len();
    self.intro.insert_str(0, str);
    Ok(self)
  }

  pub fn append_left(&mut self, index: u32, content: &str) -> Result<&mut Self> {
    self.extra_len += content.len();
    let (ending, _) = self.split(index)?;
    if ending != NONE {
      self.chunk_mut(ending).append_left(content);
    } else {
      self.intro.push_str(content);
    }
    Ok(self)
  }

  pub fn append_right(&mut self, index: u32, content: &str) -> Result<&mut Self> {
    self.extra_len += content.len();
    let (_, starting) = self.split(index)?;
    if starting != NONE {
      self.chunk_mut(starting).append_right(content);
    } else {
      self.outro.push_str(content);
    }
    Ok(self)
  }

  pub fn prepend_left(&mut self, index: u32, content: &str) -> Result<&mut Self> {
    self.extra_len += content.len();
    let (ending, _) = self.split(index)?;
    if ending != NONE {
      self.chunk_mut(ending).prepend_left(content);
    } else {
      self.intro.insert_str(0, content);
    }
    Ok(self)
  }

  pub fn prepend_right(&mut self, index: u32, content: &str) -> Result<&mut Self> {
    self.extra_len += content.len();
    let (_, starting) = self.split(index)?;
    if starting != NONE {
      self.chunk_mut(starting).prepend_right(content);
    } else {
      self.outro.insert_str(0, content);
    }
    Ok(self)
  }

  pub fn _clone(&self) -> MagicString {
    MagicString {
      original: self.original.clone(),
      intro: self.intro.clone(),
      outro: self.outro.clone(),
      chunks: self.chunks.clone(),
      first_chunk: self.first_chunk,
      last_chunk: self.last_chunk,
      last_searched_chunk: self.first_chunk,
      last_orig: self.last_orig,
      extra_len: self.extra_len,
      stored_names: Vec::new(),
      ignore_list: self.ignore_list,
      sourcemap_locations: self.sourcemap_locations.clone(),
      indent_str: None,
      locator: OnceCell::new(),
      is_ascii: self.is_ascii,
      utf16: OnceCell::new(),
      raw_options: self.raw_options.clone(),
    }
  }

  fn walk_mappings<S: MappingSink>(&self, sink: &mut S, hires: bool) {
    let original = self.original.as_str();
    let names: Option<HashMap<&str, u32>> = if self.stored_names.is_empty() {
      None
    } else {
      Some(
        self
          .stored_names
          .iter()
          .enumerate()
          .map(|(i, n)| (n.as_str(), i as u32))
          .collect(),
      )
    };
    let locations = if self.sourcemap_locations.is_empty() {
      None
    } else {
      Some(&self.sourcemap_locations)
    };
    let mut m = MappingsBuilder::new(sink, hires, self.is_ascii);
    m.advance(&self.intro);

    let mut hint = 0usize;
    let mut idx = self.first_chunk;
    while idx != NONE {
      let c = self.chunk(idx);
      let (line, column) = self.locate_js(c.start, &mut hint);
      if !c.intro.is_empty() {
        m.advance(&c.intro);
      }
      if c.edited {
        let name = if c.store_name {
          names
            .as_ref()
            .and_then(|n| n.get(c.original(original)).copied())
        } else {
          None
        };
        m.add_edit(c.content(original), line, column, name);
      } else {
        m.add_unedited_chunk(original, c.start, c.end, line, column, locations);
      }
      if !c.outro.is_empty() {
        m.advance(&c.outro);
      }
      idx = c.next;
    }
  }

  fn map_meta(
    &self,
    options: &GenerateMapOptions,
  ) -> (
    Option<String>,
    Vec<String>,
    Option<Vec<String>>,
    Option<Vec<u8>>,
  ) {
    let file = options
      .file
      .as_deref()
      .filter(|f| !f.is_empty())
      .and_then(|f| f.split(['/', '\\']).last().map(String::from));
    let file_opt = options.file.as_deref().unwrap_or("");
    let sources = vec![match options.source.as_deref() {
      Some(source) if !source.is_empty() => get_relative_path(file_opt, source),
      _ => file_opt.to_owned(),
    }];
    let sources_content = if options.include_content.unwrap_or(false) {
      Some(vec![self.original.clone()])
    } else {
      None
    };
    let ignore = if self.ignore_list {
      Some(vec![SOURCE_INDEX])
    } else {
      None
    };
    (file, sources, sources_content, ignore)
  }

  pub fn generate_map(&self, options: Option<GenerateMapOptions>) -> Result<SourceMap> {
    let options = options.unwrap_or_default();
    let mut sink = EncodedSink::new();
    self.walk_mappings(&mut sink, options.hires.unwrap_or(false));
    let (file, sources, sources_content, x_google_ignore_list) = self.map_meta(&options);
    Ok(SourceMap {
      version: SOURCEMAP_VERSION,
      file,
      source_root: options.source_root,
      sources,
      sources_content,
      names: self.stored_names.clone(),
      mappings: sink.finish(),
      x_google_ignoreList: x_google_ignore_list,
    })
  }

  pub fn generate_decoded_map(&self, options: Option<GenerateMapOptions>) -> Result<DecodedMap> {
    let options = options.unwrap_or_default();
    let mut sink = DecodedSink::new();
    self.walk_mappings(&mut sink, options.hires.unwrap_or(false));
    let (file, sources, sources_content, x_google_ignore_list) = self.map_meta(&options);
    Ok(DecodedMap {
      version: SOURCEMAP_VERSION,
      file,
      source_root: options.source_root,
      sources,
      sources_content,
      names: self.stored_names.clone(),
      mappings: sink.finish(),
      x_google_ignoreList: x_google_ignore_list,
    })
  }

  pub fn generate_decoded_map_flat(
    &self,
    options: Option<GenerateMapOptions>,
  ) -> Result<FlatDecodedMap> {
    let options = options.unwrap_or_default();
    let mut sink = FlatDecodedSink::new();
    self.walk_mappings(&mut sink, options.hires.unwrap_or(false));
    let (file, sources, sources_content, x_google_ignore_list) = self.map_meta(&options);
    Ok(FlatDecodedMap {
      version: SOURCEMAP_VERSION,
      file,
      source_root: options.source_root,
      sources,
      sources_content,
      names: self.stored_names.clone(),
      mappings: sink.finish(),
      x_google_ignoreList: x_google_ignore_list,
    })
  }

  pub fn _move(&mut self, start: i32, end: i32, index: u32) -> Result<&mut Self> {
    let (start, end) = normalize_range(self.original.len(), start, end)?;

    if index >= start && index <= end {
      return Err(Error::from_reason(
        StrionErrType::Range,
        "Cannot move a selection inside itself",
      ));
    }

    let (_, first) = self.split(start)?;
    let (last, _) = self.split(end)?;
    let (_, new_right) = self.split(index)?;

    if first == NONE || last == NONE {
      return Ok(self);
    }

    let old_left = self.chunk(first).previous;
    let old_right = self.chunk(last).next;

    if new_right == NONE && last == self.last_chunk {
      return Ok(self);
    }
    let new_left = if new_right != NONE {
      self.chunk(new_right).previous
    } else {
      self.last_chunk
    };

    if old_left != NONE {
      self.chunk_mut(old_left).next = old_right;
    }
    if old_right != NONE {
      self.chunk_mut(old_right).previous = old_left;
    }

    if new_left != NONE {
      self.chunk_mut(new_left).next = first;
    }
    if new_right != NONE {
      self.chunk_mut(new_right).previous = last;
    }

    if self.chunk(first).previous == NONE {
      self.first_chunk = self.chunk(last).next;
    }
    if self.chunk(last).next == NONE {
      self.last_chunk = self.chunk(first).previous;
      if self.last_chunk != NONE {
        let lc = self.last_chunk;
        self.chunk_mut(lc).next = NONE;
      }
    }

    self.chunk_mut(first).previous = new_left;
    self.chunk_mut(last).next = new_right;

    if new_left == NONE {
      self.first_chunk = first;
    }
    if new_right == NONE {
      self.last_chunk = last;
    }

    Ok(self)
  }

  pub fn overwrite(
    &mut self,
    start: i32,
    end: i32,
    content: &str,
    options: Option<OverwriteOptions>,
  ) -> Result<&mut Self> {
    let mut option = options.unwrap_or_default();
    option.overwrite = Some(!option.content_only.unwrap_or_default());
    self.update(start, end, content, Some(option))
  }

  pub fn update(
    &mut self,
    start: i32,
    end: i32,
    content: &str,
    options: Option<OverwriteOptions>,
  ) -> Result<&mut Self> {
    let option = options.unwrap_or_default();
    let store_name = option.store_name.unwrap_or_default();
    let overwrite = option.overwrite.unwrap_or_default();

    let (start, end) = normalize_range(self.original.len(), start, end)?;

    if start == end {
      return Err(Error::from_reason(
        StrionErrType::Range,
        "Cannot overwrite a zero-length range – use appendLeft or prependRight instead",
      ));
    }

    let (_, first) = self.split(start)?;
    let (last, _) = self.split(end)?;
    self.extra_len += content.len();

    if store_name {
      if let Some(name) = self.original.get(start as usize..end as usize) {
        if !self.stored_names.iter().any(|n| n == name) {
          self.stored_names.push(name.to_owned());
        }
      }
    }

    if first != NONE {
      let mut chunk = first;
      while chunk != last {
        let c = self.chunk(chunk);
        if c.next != c.orig_next || c.next == NONE {
          return Err(Error::from_reason(
            StrionErrType::Overwrite,
            "Cannot overwrite across a split point",
          ));
        }
        chunk = c.next;
        self.chunk_mut(chunk).edit("", false, false);
      }
      self.chunk_mut(first).edit(content, store_name, !overwrite);
    } else if last != NONE {
      // must be inserting at the end
      let mut new_chunk = Chunk::new(start, end);
      new_chunk.edit(content, store_name, false);
      let idx = self.chunks.len() as u32;
      new_chunk.previous = last;
      self.chunks.push(new_chunk);
      self.chunk_mut(last).next = idx;
    }

    Ok(self)
  }

  pub fn remove(&mut self, start: i32, end: i32) -> Result<&Self> {
    let (start, end) = normalize_range(self.original.len(), start, end)?;

    if start == end {
      return Ok(self);
    }

    let (_, first) = self.split(start)?;
    self.split(end)?;

    let mut chunk = first;
    while chunk != NONE {
      let ch = self.chunk_mut(chunk);
      ch.intro.clear();
      ch.outro.clear();
      ch.edit("", false, false);
      chunk = if end > ch.end { ch.orig_next } else { NONE };
    }
    Ok(self)
  }

  pub fn reset(&mut self, start: i32, end: i32) -> Result<&Self> {
    let (start, end) = normalize_range(self.original.len(), start, end)?;
    if start == end {
      return Ok(self);
    }
    let (_, first) = self.split(start)?;
    self.split(end)?;

    let mut chunk = first;
    while chunk != NONE {
      let ch = self.chunk_mut(chunk);
      ch.reset();
      chunk = if end > ch.end { ch.orig_next } else { NONE };
    }
    Ok(self)
  }

  pub fn slice(&self, start: i32, end: i32) -> Result<String> {
    let (start, end) = normalize_range(self.original.len(), start, end)?;
    let original = self.original.as_str();
    let mut result = String::new();

    // find start chunk
    let mut idx = self.first_chunk;
    while idx != NONE {
      let c = self.chunk(idx);
      if !(c.start > start || c.end <= start) {
        break;
      }
      // found end chunk before start
      if c.start < end && c.end >= end {
        return Ok(result);
      }
      idx = c.next;
    }

    if idx != NONE && self.chunk(idx).edited && self.chunk(idx).start != start {
      return Err(Error::from_reason(
        StrionErrType::Slice,
        &format!(
          "Cannot use replaced character {} as slice start anchor.",
          start
        ),
      ));
    }

    let start_chunk = idx;
    while idx != NONE {
      let c = self.chunk(idx);
      if !c.intro.is_empty() && (start_chunk != idx || c.start == start) {
        result.push_str(&c.intro);
      }

      let contains_end = c.start < end && c.end >= end;
      if contains_end && c.edited && c.end != end {
        return Err(Error::from_reason(
          StrionErrType::Slice,
          &format!("Cannot use replaced character {} as slice end anchor.", end),
        ));
      }

      let content = c.content(original);
      let len = content.len() as i64;
      let slice_start = if start_chunk == idx {
        (start - c.start) as i64
      } else {
        0
      };
      let slice_end = if contains_end {
        len + end as i64 - c.end as i64
      } else {
        len
      };
      // JS String.prototype.slice clamping
      let ss = if slice_start < 0 {
        (len + slice_start).max(0)
      } else {
        slice_start.min(len)
      } as usize;
      let se = if slice_end < 0 {
        (len + slice_end).max(0)
      } else {
        slice_end.min(len)
      } as usize;
      if ss < se {
        result.push_str(content.get(ss..se).unwrap_or(""));
      }

      if !c.outro.is_empty() && (!contains_end || c.end == end) {
        result.push_str(&c.outro);
      }

      if contains_end {
        break;
      }
      idx = c.next;
    }

    Ok(result)
  }

  pub fn snip(&mut self, start: i32, end: i32) -> Result<MagicString> {
    let mut cloned = self._clone();
    cloned.remove(0, start)?;
    cloned.remove(end, cloned.original.len() as i32)?;
    Ok(cloned)
  }

  pub fn indent(
    &mut self,
    indent_str: Option<String>,
    options: Option<IndentOptions>,
  ) -> Result<&Self> {
    let options = options.unwrap_or_default();

    let indent_str = match indent_str {
      Some(s) => s,
      None => {
        self.ensure_indent_str()?;
        self.indent_str.clone().unwrap_or_else(|| "\t".to_string())
      }
    };

    if indent_str.is_empty() {
      return Ok(self);
    }

    let excluded: Option<Vec<bool>> = options.exclude.map(|exclusions| {
      let mut v = vec![false; self.original.len() + 1];
      for exclusion in exclusions {
        if exclusion.len() >= 2 {
          let hi = (exclusion[1] as usize).min(v.len());
          for x in v.iter_mut().take(hi).skip(exclusion[0] as usize) {
            *x = true;
          }
        }
      }
      v
    });
    let is_excluded = |i: u32| -> bool {
      excluded
        .as_ref()
        .map(|v| v.get(i as usize).copied().unwrap_or(false))
        .unwrap_or(false)
    };

    let mut should_indent = options.indent_start.unwrap_or(true);

    if !self.intro.is_empty() {
      let new_intro = indent_string(&self.intro, &indent_str, &mut should_indent);
      self.extra_len += new_intro.len() - self.intro.len();
      self.intro = new_intro;
    }

    let mut char_index: u32 = 0;
    let mut idx = self.first_chunk;
    while idx != NONE {
      let end = self.chunk(idx).end;

      if self.chunk(idx).edited {
        if !is_excluded(char_index) {
          let c = self.chunk_mut(idx);
          let mut grown = 0usize;
          if let Some(content) = c.content.as_mut() {
            if !content.is_empty() {
              let new_content = indent_string(content, &indent_str, &mut should_indent);
              should_indent = new_content.ends_with('\n');
              grown = new_content.len() - content.len();
              *content = new_content;
            }
          }
          self.extra_len += grown;
        }
      } else {
        let start = self.chunk(idx).start;
        char_index = start;
        let positions = indent_positions(
          self.original.as_bytes(),
          start as usize,
          end as usize,
          &mut should_indent,
          excluded.as_deref(),
        );
        self.extra_len += positions.len() * indent_str.len();
        for pos in positions {
          if pos == self.chunk(idx).start {
            self.chunk_mut(idx).prepend_right(&indent_str);
          } else {
            self.split_chunk(idx, pos)?;
            idx = self.chunk(idx).next;
            self.chunk_mut(idx).prepend_right(&indent_str);
          }
        }
      }

      char_index = self.chunk(idx).end;
      idx = self.chunk(idx).next;
    }
    let _ = char_index;

    if !self.outro.is_empty() {
      let new_outro = indent_string(&self.outro, &indent_str, &mut should_indent);
      self.extra_len += new_outro.len() - self.outro.len();
      self.outro = new_outro;
    }

    Ok(self)
  }

  pub fn is_empty(&self) -> bool {
    let original = self.original.as_str();
    let mut idx = self.first_chunk;
    while idx != NONE {
      let c = self.chunk(idx);
      if has_non_space(&c.intro) || has_non_space(c.content(original)) || has_non_space(&c.outro) {
        return false;
      }
      idx = c.next;
    }
    true
  }

  pub fn trim(&mut self, char_type: Option<&str>) {
    self.trim_start(char_type).trim_end(char_type);
  }

  /// Port of `Chunk.prototype.trimStart`
  fn chunk_trim_start(&mut self, idx: u32, t: &Trimmer) -> bool {
    strip_start(&mut self.chunk_mut(idx).intro, t);
    if !self.chunk(idx).intro.is_empty() {
      return true;
    }
    let c = self.chunk(idx);
    let content = c.content(&self.original);
    let n = t.start_len(content);
    let trimmed_len = content.len() - n;
    if trimmed_len > 0 {
      if n > 0 {
        let trimmed = content[n..].to_owned();
        let store_name = c.store_name;
        let edited = c.edited;
        let split_at = c.end as i64 - trimmed_len as i64;
        if split_at > c.start as i64 && split_at < c.end as i64 {
          let new_idx = self.raw_split(idx, split_at as u32);
          if edited {
            self.chunk_mut(new_idx).edit(&trimmed, store_name, true);
          }
          self.chunk_mut(idx).edit("", false, true);
        } else {
          self.chunk_mut(idx).edit(&trimmed, store_name, true);
        }
      }
      true
    } else {
      let c = self.chunk_mut(idx);
      c.edit("", false, true);
      strip_start(&mut c.outro, t);
      !c.outro.is_empty()
    }
  }

  /// Port of `Chunk.prototype.trimEnd`
  fn chunk_trim_end(&mut self, idx: u32, t: &Trimmer) -> bool {
    strip_end(&mut self.chunk_mut(idx).outro, t);
    if !self.chunk(idx).outro.is_empty() {
      return true;
    }
    let c = self.chunk(idx);
    let content = c.content(&self.original);
    let n = t.end_len(content);
    let trimmed_len = content.len() - n;
    if trimmed_len > 0 {
      if n > 0 {
        let trimmed = content[..trimmed_len].to_owned();
        let store_name = c.store_name;
        let edited = c.edited;
        let split_at = c.start as i64 + trimmed_len as i64;
        if split_at > c.start as i64 && split_at < c.end as i64 {
          let new_idx = self.raw_split(idx, split_at as u32);
          self.chunk_mut(new_idx).edit("", false, true);
          if edited {
            self.chunk_mut(idx).edit(&trimmed, store_name, true);
          }
        } else {
          self.chunk_mut(idx).edit(&trimmed, store_name, true);
        }
      }
      true
    } else {
      let c = self.chunk_mut(idx);
      c.edit("", false, true);
      strip_end(&mut c.intro, t);
      !c.intro.is_empty()
    }
  }

  fn after_trim_split(&mut self, idx: u32) {
    let next = self.chunk(idx).next;
    if idx == self.last_chunk {
      self.last_chunk = next;
    }
  }

  pub fn trim_start_aborted(&mut self, char_type: Option<&str>) -> bool {
    let t = match Trimmer::new(char_type, true) {
      Ok(t) => t,
      Err(_) => return false,
    };
    strip_start(&mut self.intro, &t);
    if !self.intro.is_empty() {
      return true;
    }
    let mut idx = self.first_chunk;
    while idx != NONE {
      let end = self.chunk(idx).end;
      let aborted = self.chunk_trim_start(idx, &t);
      if self.chunk(idx).end != end {
        self.after_trim_split(idx);
      }
      if aborted {
        return true;
      }
      idx = self.chunk(idx).next;
    }
    false
  }

  pub fn trim_start(&mut self, char_type: Option<&str>) -> &mut Self {
    self.trim_start_aborted(char_type);
    self
  }

  pub fn trim_end_aborted(&mut self, char_type: Option<&str>) -> bool {
    let t = match Trimmer::new(char_type, false) {
      Ok(t) => t,
      Err(_) => return false,
    };
    strip_end(&mut self.outro, &t);
    if !self.outro.is_empty() {
      return true;
    }
    let mut idx = self.last_chunk;
    while idx != NONE {
      let end = self.chunk(idx).end;
      let aborted = self.chunk_trim_end(idx, &t);
      if self.chunk(idx).end != end {
        self.after_trim_split(idx);
      }
      if aborted {
        return true;
      }
      idx = self.chunk(idx).previous;
    }
    false
  }

  pub fn trim_end(&mut self, char_type: Option<&str>) -> &mut Self {
    self.trim_end_aborted(char_type);
    self
  }

  pub fn trim_lines(&mut self) -> &mut Self {
    self.trim(Some("[\\r\\n]"));
    self
  }

  pub fn has_changed(&self) -> bool {
    let original = self.original.as_str();
    let orig = original.as_bytes();
    let mut pos = 0usize;
    let mut same = |piece: &str| -> bool {
      let p = piece.as_bytes();
      if orig.len() < pos + p.len() || &orig[pos..pos + p.len()] != p {
        return false;
      }
      pos += p.len();
      true
    };
    if !same(&self.intro) {
      return true;
    }
    let mut idx = self.first_chunk;
    while idx != NONE {
      let c = self.chunk(idx);
      if !same(&c.intro) || !same(c.content(original)) || !same(&c.outro) {
        return true;
      }
      idx = c.next;
    }
    if !same(&self.outro) {
      return true;
    }
    pos != orig.len()
  }

  pub fn replace_by_regexp(
    &mut self,
    search_value: &str,
    replacement: &str,
    global: bool,
  ) -> Result<&Self> {
    let re = cached_regex(search_value)?;
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    for caps in re.captures_iter(&self.original) {
      let m = caps.get(0).unwrap();
      let rep = expand_replacement(replacement, &caps);
      if rep != m.as_str() {
        edits.push((m.start(), m.end(), rep));
      }
      if !global {
        break;
      }
    }
    for (start, end, rep) in edits {
      self.overwrite(start as i32, end as i32, &rep, None)?;
    }
    Ok(self)
  }

  pub fn replace_by_string(&mut self, search_value: &str, replacement: &str) -> Result<&Self> {
    if let Some(start) = self.original.find(search_value) {
      self.overwrite(
        start as i32,
        (start + search_value.len()) as i32,
        replacement,
        None,
      )?;
    }
    Ok(self)
  }

  pub fn replace_all_by_string(&mut self, search_value: &str, replacement: &str) -> Result<&Self> {
    if search_value.is_empty() {
      return Ok(self);
    }
    let mut from = 0usize;
    let mut edits: Vec<usize> = Vec::new();
    while let Some(p) = self.original[from..].find(search_value) {
      edits.push(from + p);
      from = from + p + search_value.len();
    }
    if search_value != replacement {
      for start in edits {
        self.overwrite(
          start as i32,
          (start + search_value.len()) as i32,
          replacement,
          None,
        )?;
      }
    }
    Ok(self)
  }

  fn ensure_indent_str(&mut self) -> Result<()> {
    if self.indent_str.is_none() {
      self.indent_str = Some(guess_indent(&self.original)?);
    }
    Ok(())
  }

  /// Ensures a chunk boundary at `index`, splitting when needed.
  /// Returns `(chunk ending at index, chunk starting at index)`, `NONE` when absent.
  fn split(&mut self, index: u32) -> Result<(u32, u32)> {
    let mut idx = self.last_searched_chunk;
    let c = self.chunk(idx);
    if index == c.start {
      return Ok((c.orig_previous, idx));
    }
    if index == c.end {
      return Ok((idx, c.orig_next));
    }
    let forward = index > c.end;
    loop {
      let c = self.chunk(idx);
      if c.start < index && index < c.end {
        let new_idx = self.split_chunk(idx, index)?;
        return Ok((idx, new_idx));
      }
      if index == c.start {
        let prev = c.orig_previous;
        self.last_searched_chunk = idx;
        return Ok((prev, idx));
      }
      if index == c.end {
        let next = c.orig_next;
        self.last_searched_chunk = idx;
        return Ok((idx, next));
      }
      idx = if forward {
        c.orig_next
      } else {
        c.orig_previous
      };
      if idx == NONE {
        return Ok((NONE, NONE));
      }
    }
  }

  /// Port of `Chunk.prototype.split`; returns the new chunk index
  fn raw_split(&mut self, idx: u32, index: u32) -> u32 {
    let new_idx = self.chunks.len() as u32;
    let c = self.chunk_mut(idx);
    let mut new_chunk = Chunk::new(index, c.end);
    new_chunk.outro = std::mem::take(&mut c.outro);
    c.end = index;
    if c.edited {
      new_chunk.edit("", false, false);
      let store_name = c.store_name;
      c.edit("", store_name, true);
    }
    new_chunk.next = c.next;
    new_chunk.previous = idx;
    new_chunk.orig_next = c.orig_next;
    new_chunk.orig_previous = idx;
    c.next = new_idx;
    c.orig_next = new_idx;
    let next = new_chunk.next;
    let orig_next = new_chunk.orig_next;
    self.chunks.push(new_chunk);
    if next != NONE {
      self.chunk_mut(next).previous = new_idx;
    }
    if orig_next != NONE {
      self.chunk_mut(orig_next).orig_previous = new_idx;
    }
    if self.last_orig == idx {
      self.last_orig = new_idx;
    }
    new_idx
  }

  fn split_chunk(&mut self, idx: u32, index: u32) -> Result<u32> {
    {
      let c = self.chunk(idx);
      if c.edited && !c.content(&self.original).is_empty() {
        let (line, column) = self.locate_js(index, &mut 0);
        return Err(Error::from_reason(
          StrionErrType::SplitChunk,
          &format!(
            "Cannot split a chunk that has already been edited ({}:{} – '{}')",
            line,
            column,
            c.original(&self.original)
          ),
        ));
      }
    }

    let new_idx = self.raw_split(idx, index);
    if self.last_chunk == idx {
      self.last_chunk = new_idx;
    }
    self.last_searched_chunk = idx;
    Ok(new_idx)
  }

  /// total output length in bytes
  pub fn len(&self) -> usize {
    let original = self.original.as_str();
    let mut len = self.intro.len() + self.outro.len();
    let mut idx = self.first_chunk;
    while idx != NONE {
      let c = self.chunk(idx);
      len += c.intro.len() + c.content_len(original) + c.outro.len();
      idx = c.next;
    }
    len
  }

  #[allow(clippy::inherent_to_string)]
  pub fn to_string(&self) -> String {
    let original = self.original.as_str();
    let mut s = String::with_capacity(self.original.len() + self.extra_len);
    s.push_str(&self.intro);
    let mut idx = self.first_chunk;
    while idx != NONE {
      let c = self.chunk(idx);
      s.push_str(&c.intro);
      s.push_str(c.content(original));
      s.push_str(&c.outro);
      idx = c.next;
    }
    s.push_str(&self.outro);
    s
  }
}
