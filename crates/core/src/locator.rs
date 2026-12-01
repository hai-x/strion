pub struct Locator {
  line_offsets: Vec<u32>,
}

impl Locator {
  pub fn new(source: &str) -> Self {
    let bytes = source.as_bytes();
    let mut line_offsets = Vec::with_capacity(bytes.len() / 32 + 1);
    line_offsets.push(0);
    for p in memchr::memchr_iter(b'\n', bytes) {
      line_offsets.push(p as u32 + 1);
    }
    Locator { line_offsets }
  }

  /// (line, column), both zero based
  #[inline]
  pub fn locate(&self, index: u32) -> (u32, u32) {
    let line = match self.line_offsets.binary_search(&index) {
      Ok(i) => i,
      Err(i) => i - 1,
    };
    (line as u32, index - self.line_offsets[line])
  }

  /// (line, byte offset of the line start); `hint` caches the last line
  #[inline]
  pub fn line_of(&self, index: u32, hint: &mut usize) -> (u32, u32) {
    let offsets = &self.line_offsets;
    let h = *hint;
    let line = if h < offsets.len()
      && offsets[h] <= index
      && (h + 1 == offsets.len() || index < offsets[h + 1])
    {
      h
    } else if h + 1 < offsets.len()
      && offsets[h + 1] <= index
      && (h + 2 == offsets.len() || index < offsets[h + 2])
    {
      h + 1
    } else {
      match offsets.binary_search(&index) {
        Ok(i) => i,
        Err(i) => i - 1,
      }
    };
    *hint = line;
    (line as u32, offsets[line])
  }
}
