#[derive(Clone, Default)]
pub struct BitSet {
  bits: Vec<u32>,
}

impl BitSet {
  pub fn new(arg: Option<&BitSet>) -> Self {
    match arg {
      Some(bs) => BitSet {
        bits: bs.bits.clone(),
      },
      None => BitSet { bits: Vec::new() },
    }
  }

  pub fn add(&mut self, n: usize) {
    let index = n >> 5; // n / 32
    if index >= self.bits.len() {
      self.bits.resize(index + 1, 0);
    }
    self.bits[index] |= 1 << (n & 31); // n % 32
  }

  #[inline]
  pub fn has(&self, n: usize) -> bool {
    let index = n >> 5; // n / 32
    if index < self.bits.len() {
      (self.bits[index] & (1 << (n & 31))) != 0 // n % 32
    } else {
      false
    }
  }

  /// true when no bit is set
  pub fn is_empty(&self) -> bool {
    self.bits.iter().all(|w| *w == 0)
  }

  /// visit set bits in `[lo, hi)`, ascending
  pub fn for_each_in_range(&self, lo: usize, hi: usize, mut f: impl FnMut(usize)) {
    if lo >= hi || self.bits.is_empty() {
      return;
    }
    let wlo = lo >> 5;
    let whi = ((hi - 1) >> 5).min(self.bits.len() - 1);
    if wlo > whi {
      return;
    }
    for w in wlo..=whi {
      let mut word = self.bits[w];
      if w == wlo {
        word &= !0u32 << (lo & 31);
      }
      if w == (hi - 1) >> 5 {
        let top = hi & 31;
        if top != 0 {
          word &= (1u32 << top) - 1;
        }
      }
      while word != 0 {
        let t = word.trailing_zeros() as usize;
        f((w << 5) + t);
        word &= word - 1;
      }
    }
  }
}
