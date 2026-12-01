use super::bit_set::BitSet;
use super::error::SourcemapError;

pub type Seg = Vec<i64>;
pub type Line = Vec<Seg>;

pub type Mappings = Vec<Line>;

pub static SOURCE_INDEX: u8 = 0;

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

#[inline]
fn push_vlq(out: &mut Vec<u8>, value: i64) {
  // single digit fast path
  if (-15..=15).contains(&value) {
    let n = if value < 0 {
      ((-value) << 1) | 1
    } else {
      value << 1
    };
    out.push(B64[n as usize]);
    return;
  }
  let mut num: u64 = if value < 0 {
    ((-value as u64) << 1) | 1
  } else {
    (value as u64) << 1
  };
  loop {
    let mut digit = (num & 31) as u8;
    num >>= 5;
    if num > 0 {
      digit |= 32;
    }
    out.push(B64[digit as usize]);
    if num == 0 {
      break;
    }
  }
}

/// UTF-16 length of `s`
#[inline]
pub fn utf16_len(s: &str) -> u32 {
  if s.is_ascii() {
    s.len() as u32
  } else {
    s.chars().map(|c| c.len_utf16() as u32).sum()
  }
}

/// Receives absolute segments as they're discovered
pub trait MappingSink {
  fn new_line(&mut self);
  fn segment(&mut self, gen_col: u32, o_line: u32, o_col: u32, name: Option<u32>);
}

/// Emits the VLQ `mappings` string directly
pub struct EncodedSink {
  out: Vec<u8>,
  line_has_segment: bool,
  prev_gen_col: i64,
  prev_src: i64,
  prev_line: i64,
  prev_col: i64,
  prev_name: i64,
}

impl EncodedSink {
  pub fn new() -> Self {
    Self {
      out: Vec::with_capacity(256),
      line_has_segment: false,
      prev_gen_col: 0,
      prev_src: 0,
      prev_line: 0,
      prev_col: 0,
      prev_name: 0,
    }
  }

  pub fn finish(self) -> String {
    // only base64 chars, ',' and ';' are pushed
    unsafe { String::from_utf8_unchecked(self.out) }
  }
}

impl Default for EncodedSink {
  fn default() -> Self {
    Self::new()
  }
}

impl MappingSink for EncodedSink {
  #[inline]
  fn new_line(&mut self) {
    self.out.push(b';');
    self.prev_gen_col = 0;
    self.line_has_segment = false;
  }

  #[inline]
  fn segment(&mut self, gen_col: u32, o_line: u32, o_col: u32, name: Option<u32>) {
    let gen_col = gen_col as i64;
    let o_line = o_line as i64;
    let o_col = o_col as i64;
    let dg = gen_col - self.prev_gen_col;
    let ds = SOURCE_INDEX as i64 - self.prev_src;
    let dl = o_line - self.prev_line;
    let dc = o_col - self.prev_col;
    self.prev_gen_col = gen_col;
    self.prev_src = SOURCE_INDEX as i64;
    self.prev_line = o_line;
    self.prev_col = o_col;
    let sep = self.line_has_segment;
    self.line_has_segment = true;
    // common case: every delta fits one digit
    if name.is_none()
      && (-15..=15).contains(&dg)
      && (-15..=15).contains(&ds)
      && (-15..=15).contains(&dl)
      && (-15..=15).contains(&dc)
    {
      #[inline(always)]
      fn d(v: i64) -> u8 {
        let n = if v < 0 { ((-v) << 1) | 1 } else { v << 1 };
        B64[n as usize]
      }
      let seg = [b',', d(dg), d(ds), d(dl), d(dc)];
      self
        .out
        .extend_from_slice(if sep { &seg[..] } else { &seg[1..] });
      return;
    }
    if sep {
      self.out.push(b',');
    }
    push_vlq(&mut self.out, dg);
    push_vlq(&mut self.out, ds);
    push_vlq(&mut self.out, dl);
    push_vlq(&mut self.out, dc);
    if let Some(name) = name {
      let name = name as i64;
      push_vlq(&mut self.out, name - self.prev_name);
      self.prev_name = name;
    }
  }
}

/// Collects absolute decoded segments
pub struct DecodedSink {
  raw: Mappings,
}

impl DecodedSink {
  pub fn new() -> Self {
    Self { raw: vec![vec![]] }
  }

  pub fn finish(self) -> Mappings {
    self.raw
  }
}

impl Default for DecodedSink {
  fn default() -> Self {
    Self::new()
  }
}

impl MappingSink for DecodedSink {
  #[inline]
  fn new_line(&mut self) {
    self.raw.push(Vec::new());
  }

  #[inline]
  fn segment(&mut self, gen_col: u32, o_line: u32, o_col: u32, name: Option<u32>) {
    let mut seg = Vec::with_capacity(if name.is_some() { 5 } else { 4 });
    seg.push(gen_col as i64);
    seg.push(SOURCE_INDEX as i64);
    seg.push(o_line as i64);
    seg.push(o_col as i64);
    if let Some(name) = name {
      seg.push(name as i64);
    }
    self.raw.last_mut().unwrap().push(seg);
  }
}

/// Flat encoding: `[nLines, (nSegs, (k, v0..vk-1)*)*]`
pub struct FlatDecodedSink {
  out: Vec<u32>,
  line_count_idx: usize,
  n_lines: u32,
}

impl FlatDecodedSink {
  pub fn new() -> Self {
    Self {
      out: vec![0, 0],
      line_count_idx: 1,
      n_lines: 1,
    }
  }

  pub fn finish(mut self) -> Vec<u32> {
    self.out[0] = self.n_lines;
    self.out
  }
}

impl Default for FlatDecodedSink {
  fn default() -> Self {
    Self::new()
  }
}

impl MappingSink for FlatDecodedSink {
  #[inline]
  fn new_line(&mut self) {
    self.out.push(0);
    self.line_count_idx = self.out.len() - 1;
    self.n_lines += 1;
  }

  #[inline]
  fn segment(&mut self, gen_col: u32, o_line: u32, o_col: u32, name: Option<u32>) {
    self.out[self.line_count_idx] += 1;
    match name {
      Some(name) => {
        self
          .out
          .extend_from_slice(&[5, gen_col, SOURCE_INDEX as u32, o_line, o_col, name]);
      }
      None => {
        self
          .out
          .extend_from_slice(&[4, gen_col, SOURCE_INDEX as u32, o_line, o_col]);
      }
    }
  }
}

/// Port of magic-string's `Mappings` driving a sink
pub struct MappingsBuilder<'a, S: MappingSink> {
  sink: &'a mut S,
  hires: bool,
  /// original is pure ascii => byte offsets == utf16 offsets
  ascii: bool,
  generated_code_line: u32,
  generated_code_column: u32,
}

impl<'a, S: MappingSink> MappingsBuilder<'a, S> {
  pub fn new(sink: &'a mut S, hires: bool, ascii: bool) -> Self {
    Self {
      sink,
      hires,
      ascii,
      generated_code_line: 0,
      generated_code_column: 0,
    }
  }

  #[inline]
  fn new_line(&mut self) {
    self.generated_code_line += 1;
    self.generated_code_column = 0;
    self.sink.new_line();
  }

  pub fn advance(&mut self, s: &str) {
    if s.is_empty() {
      return;
    }
    let bytes = s.as_bytes();
    let mut last = 0usize;
    let mut any = false;
    for p in memchr::memchr_iter(b'\n', bytes) {
      self.new_line();
      last = p + 1;
      any = true;
    }
    if any {
      self.generated_code_column = 0;
    }
    self.generated_code_column += utf16_len(&s[last..]);
  }

  pub fn add_edit(&mut self, content: &str, o_line: u32, o_col: u32, name: Option<u32>) {
    if content.is_empty() {
      return;
    }
    let bytes = content.as_bytes();
    let last_index = bytes.len() - 1;
    let mut previous_line_end: usize = 0; // index after the previous '\n'
    for p in memchr::memchr_iter(b'\n', bytes) {
      if p >= last_index {
        break;
      }
      self
        .sink
        .segment(self.generated_code_column, o_line, o_col, name);
      self.new_line();
      previous_line_end = p + 1;
    }
    self
      .sink
      .segment(self.generated_code_column, o_line, o_col, name);
    self.advance(&content[previous_line_end..]);
  }

  pub fn add_unedited_chunk(
    &mut self,
    original: &str,
    start: u32,
    end: u32,
    o_line: u32,
    o_col: u32,
    locations: Option<&BitSet>,
  ) {
    let bytes = original.as_bytes();
    let start = start as usize;
    let end = (end as usize).min(bytes.len());
    if start >= end {
      return;
    }
    let mut o_line = o_line;
    let mut o_col = o_col;

    if self.hires {
      if self.ascii {
        for &b in &bytes[start..end] {
          if b == b'\n' {
            o_line += 1;
            o_col = 0;
            self.new_line();
          } else {
            self
              .sink
              .segment(self.generated_code_column, o_line, o_col, None);
            o_col += 1;
            self.generated_code_column += 1;
          }
        }
      } else {
        for ch in original[start..end].chars() {
          if ch == '\n' {
            o_line += 1;
            o_col = 0;
            self.new_line();
          } else {
            // one segment per utf16 unit, like magic-string
            for _ in 0..ch.len_utf16() {
              self
                .sink
                .segment(self.generated_code_column, o_line, o_col, None);
              o_col += 1;
              self.generated_code_column += 1;
            }
          }
        }
      }
      return;
    }

    let mut i = start;
    loop {
      let nl = memchr::memchr(b'\n', &bytes[i..end])
        .map(|p| i + p)
        .unwrap_or(end);
      if i < nl {
        // first char of the line (or chunk)
        self
          .sink
          .segment(self.generated_code_column, o_line, o_col, None);
        if let Some(locs) = locations {
          let base_gen = self.generated_code_column;
          let base_col = o_col;
          let sink = &mut *self.sink;
          let ascii = self.ascii;
          locs.for_each_in_range(i + 1, nl, |j| {
            if !original.is_char_boundary(j) {
              return;
            }
            let d = if ascii {
              (j - i) as u32
            } else {
              utf16_len(&original[i..j])
            };
            sink.segment(base_gen + d, o_line, base_col + d, None);
          });
        }
        let n = if self.ascii {
          (nl - i) as u32
        } else {
          utf16_len(&original[i..nl])
        };
        o_col += n;
        self.generated_code_column += n;
      }
      if nl < end {
        o_line += 1;
        o_col = 0;
        self.new_line();
        i = nl + 1;
      } else {
        let _ = o_col;
        break;
      }
    }
  }
}

/// Encode absolute decoded mappings into a VLQ string
pub fn encode_mappings(raw_mappings: &Mappings) -> Result<String, SourcemapError> {
  let mut out: Vec<u8> = Vec::with_capacity(raw_mappings.len() * 8);
  let mut prev_src: i64 = 0;
  let mut prev_line: i64 = 0;
  let mut prev_col: i64 = 0;
  let mut prev_name: i64 = 0;
  for (line_idx, line) in raw_mappings.iter().enumerate() {
    if line_idx > 0 {
      out.push(b';');
    }
    let mut prev_gen_col: i64 = 0;
    for (seg_idx, seg) in line.iter().enumerate() {
      if seg_idx > 0 {
        out.push(b',');
      }
      if seg.is_empty() {
        continue;
      }
      push_vlq(&mut out, seg[0] - prev_gen_col);
      prev_gen_col = seg[0];
      if seg.len() >= 4 {
        push_vlq(&mut out, seg[1] - prev_src);
        prev_src = seg[1];
        push_vlq(&mut out, seg[2] - prev_line);
        prev_line = seg[2];
        push_vlq(&mut out, seg[3] - prev_col);
        prev_col = seg[3];
      }
      if seg.len() >= 5 {
        push_vlq(&mut out, seg[4] - prev_name);
        prev_name = seg[4];
      }
    }
  }
  Ok(unsafe { String::from_utf8_unchecked(out) })
}
