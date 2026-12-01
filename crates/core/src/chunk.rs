/// Sentinel for "no chunk" links.
pub const NONE: u32 = u32::MAX;

#[derive(Debug, Clone)]
pub struct Chunk {
  pub start: u32,
  pub end: u32,
  pub intro: String,
  pub outro: String,
  /// `None` => content is the original slice.
  pub content: Option<String>,
  pub edited: bool,
  pub store_name: bool,
  pub previous: u32,
  pub next: u32,
  /// neighbours in original order (unaffected by `move`)
  pub orig_previous: u32,
  pub orig_next: u32,
}

impl Chunk {
  #[inline]
  pub fn new(start: u32, end: u32) -> Self {
    Chunk {
      start,
      end,
      intro: String::new(),
      outro: String::new(),
      content: None,
      edited: false,
      store_name: false,
      previous: NONE,
      next: NONE,
      orig_previous: NONE,
      orig_next: NONE,
    }
  }

  #[inline]
  pub fn original<'a>(&self, source: &'a str) -> &'a str {
    source
      .get(self.start as usize..self.end as usize)
      .unwrap_or("")
  }

  #[inline]
  pub fn content<'a>(&'a self, source: &'a str) -> &'a str {
    match &self.content {
      Some(c) => c.as_str(),
      None => self.original(source),
    }
  }

  #[inline]
  pub fn content_len(&self, source: &str) -> usize {
    match &self.content {
      Some(c) => c.len(),
      None => self.original(source).len(),
    }
  }

  #[inline]
  pub fn append_left(&mut self, s: &str) {
    self.outro.push_str(s);
  }

  #[inline]
  pub fn append_right(&mut self, s: &str) {
    self.intro.push_str(s);
  }

  #[inline]
  pub fn prepend_left(&mut self, s: &str) {
    self.outro.insert_str(0, s);
  }

  #[inline]
  pub fn prepend_right(&mut self, s: &str) {
    self.intro.insert_str(0, s);
  }

  #[inline]
  pub fn contains(&self, index: u32) -> bool {
    self.start < index && index < self.end
  }

  pub fn reset(&mut self) {
    self.intro.clear();
    self.outro.clear();
    if self.edited {
      self.content = None;
      self.store_name = false;
      self.edited = false;
    }
  }

  pub fn edit(&mut self, content: &str, store_name: bool, content_only: bool) {
    match &mut self.content {
      Some(c) => {
        c.clear();
        c.push_str(content);
      }
      None => self.content = Some(String::from(content)),
    }
    if !content_only {
      self.intro.clear();
      self.outro.clear();
    }
    self.store_name = store_name;
    self.edited = true;
  }
}
