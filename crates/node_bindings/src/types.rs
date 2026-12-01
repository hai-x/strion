use strion::{
  sourcemap::{DecodedMap, FlatDecodedMap, SourceMap},
  GenerateMapOptions, IndentExclusionRanges, IndentOptions, MagicStringOptions, OverwriteOptions,
};
use napi::{
  bindgen_prelude::{FromNapiValue, ToNapiValue, Uint32Array},
  sys, Either,
};

/// Inline capacity for short string arguments (utf8 bytes)
const JS_STR_INLINE: usize = 128 * 3;
/// utf16 units read with a single napi call
const JS_STR_STACK_UNITS: usize = 128;

/// String argument read via UTF-16 (memcpy speed in V8) and transcoded here;
/// short values live on the stack
pub enum JsStr {
  Inline { buf: [u8; JS_STR_INLINE], len: u16 },
  Heap(String),
}

impl JsStr {
  #[inline]
  pub fn as_str(&self) -> &str {
    match self {
      // only valid utf8 is written into `buf`
      JsStr::Inline { buf, len } => unsafe { std::str::from_utf8_unchecked(&buf[..*len as usize]) },
      JsStr::Heap(s) => s.as_str(),
    }
  }

  #[inline]
  pub fn into_string(self) -> String {
    match self {
      JsStr::Inline { .. } => self.as_str().to_owned(),
      JsStr::Heap(s) => s,
    }
  }
}

/// UTF-16 -> UTF-8 (lone surrogates become U+FFFD, like V8)
fn push_utf16(units: &[u16], out: &mut Vec<u8>) {
  const CHUNK: usize = 64;
  let mut i = 0;
  while i < units.len() {
    // bulk-narrow ascii chunks
    let end = (i + CHUNK).min(units.len());
    if units[i..end].iter().all(|&u| u < 0x80) {
      out.extend(units[i..end].iter().map(|&u| u as u8));
      i = end;
      continue;
    }
    // mixed chunk: per unit
    while i < end {
      let u = units[i];
      if u < 0x80 {
        out.push(u as u8);
        i += 1;
        continue;
      }
      let ch = if (0xD800..=0xDBFF).contains(&u)
        && i + 1 < units.len()
        && (0xDC00..=0xDFFF).contains(&units[i + 1])
      {
        let hi = (u as u32 - 0xD800) << 10;
        let lo = units[i + 1] as u32 - 0xDC00;
        i += 2;
        char::from_u32(0x10000 + hi + lo).unwrap_or('\u{FFFD}')
      } else {
        i += 1;
        char::from_u32(u as u32).unwrap_or('\u{FFFD}')
      };
      let mut tmp = [0u8; 4];
      out.extend_from_slice(ch.encode_utf8(&mut tmp).as_bytes());
    }
  }
}

impl FromNapiValue for JsStr {
  unsafe fn from_napi_value(env: sys::napi_env, val: sys::napi_value) -> napi::Result<Self> {
    let mut stack = [0u16; JS_STR_STACK_UNITS];
    let mut written = 0usize;
    let status = unsafe {
      sys::napi_get_value_string_utf16(
        env,
        val,
        stack.as_mut_ptr(),
        JS_STR_STACK_UNITS,
        &mut written,
      )
    };
    if status != sys::Status::napi_ok {
      return Err(napi::Error::new(
        napi::Status::from(status),
        "expect string",
      ));
    }
    if written < JS_STR_STACK_UNITS - 1 {
      let units = &stack[..written];
      let mut buf = [0u8; JS_STR_INLINE];
      // ascii fast path
      if units.iter().all(|&u| u < 0x80) {
        for (b, &u) in buf.iter_mut().zip(units) {
          *b = u as u8;
        }
        return Ok(JsStr::Inline {
          buf,
          len: written as u16,
        });
      }
      let mut v = Vec::with_capacity(written * 3);
      push_utf16(units, &mut v);
      if v.len() <= JS_STR_INLINE {
        buf[..v.len()].copy_from_slice(&v);
        return Ok(JsStr::Inline {
          buf,
          len: v.len() as u16,
        });
      }
      return Ok(JsStr::Heap(unsafe { String::from_utf8_unchecked(v) }));
    }
    // long string: query length, read once, transcode
    let mut len = 0usize;
    let status =
      unsafe { sys::napi_get_value_string_utf16(env, val, std::ptr::null_mut(), 0, &mut len) };
    if status != sys::Status::napi_ok {
      return Err(napi::Error::new(
        napi::Status::from(status),
        "expect string",
      ));
    }
    let mut units: Vec<u16> = Vec::with_capacity(len + 1);
    let status = unsafe {
      sys::napi_get_value_string_utf16(env, val, units.as_mut_ptr(), len + 1, &mut written)
    };
    if status != sys::Status::napi_ok {
      return Err(napi::Error::new(
        napi::Status::from(status),
        "expect string",
      ));
    }
    unsafe { units.set_len(written) };
    let mut out = Vec::with_capacity(written + written / 8);
    push_utf16(&units, &mut out);
    Ok(JsStr::Heap(unsafe { String::from_utf8_unchecked(out) }))
  }
}

/// String return that uses the latin1 fast path for ascii content
pub struct FastStr(pub String);

type ExternalStringFn = unsafe extern "C" fn(
  env: sys::napi_env,
  str_: *mut std::ffi::c_char,
  length: usize,
  finalize_cb: Option<
    unsafe extern "C" fn(sys::napi_env, *mut std::ffi::c_void, *mut std::ffi::c_void),
  >,
  hint: *mut std::ffi::c_void,
  result: *mut sys::napi_value,
  copied: *mut bool,
) -> sys::napi_status;

/// zero-copy strings are worth it only for large payloads
const EXTERNAL_STRING_MIN: usize = 64 * 1024;

static EXTERNAL_LATIN1: std::sync::OnceLock<Option<ExternalStringFn>> = std::sync::OnceLock::new();

/// `node_api_create_external_string_latin1` looked up at runtime (Node >= 20.4)
fn external_latin1() -> Option<ExternalStringFn> {
  *EXTERNAL_LATIN1.get_or_init(|| {
    #[cfg(all(unix, not(target_family = "wasm")))]
    unsafe {
      let p = libc::dlsym(
        libc::RTLD_DEFAULT,
        c"node_api_create_external_string_latin1".as_ptr(),
      );
      if p.is_null() {
        None
      } else {
        Some(std::mem::transmute::<*mut std::ffi::c_void, ExternalStringFn>(p))
      }
    }
    #[cfg(not(all(unix, not(target_family = "wasm"))))]
    {
      None
    }
  })
}

unsafe extern "C" fn drop_external_string(
  _env: sys::napi_env,
  _data: *mut std::ffi::c_void,
  hint: *mut std::ffi::c_void,
) {
  drop(unsafe { Box::from_raw(hint as *mut String) });
}

impl ToNapiValue for FastStr {
  unsafe fn to_napi_value(env: sys::napi_env, val: Self) -> napi::Result<sys::napi_value> {
    let s = val.0;
    let mut out = std::ptr::null_mut();
    if s.len() >= EXTERNAL_STRING_MIN && s.is_ascii() {
      if let Some(create) = external_latin1() {
        let boxed = Box::new(s);
        let ptr = boxed.as_ptr() as *mut std::ffi::c_char;
        let len = boxed.len();
        let hint = Box::into_raw(boxed) as *mut std::ffi::c_void;
        let mut copied = false;
        let status = unsafe {
          create(
            env,
            ptr,
            len,
            Some(drop_external_string),
            hint,
            &mut out,
            &mut copied,
          )
        };
        if status == sys::Status::napi_ok {
          return Ok(out);
        }
        // finalizer never runs on failure
        let s = unsafe { *Box::from_raw(hint as *mut String) };
        return unsafe { Self::to_napi_value_copy(env, s) };
      }
    }
    unsafe { Self::to_napi_value_copy(env, s) }
  }
}

impl FastStr {
  unsafe fn to_napi_value_copy(env: sys::napi_env, s: String) -> napi::Result<sys::napi_value> {
    let mut out = std::ptr::null_mut();
    let status = if s.is_ascii() {
      unsafe { sys::napi_create_string_latin1(env, s.as_ptr().cast(), s.len() as isize, &mut out) }
    } else {
      unsafe { sys::napi_create_string_utf8(env, s.as_ptr().cast(), s.len() as isize, &mut out) }
    };
    if status != sys::Status::napi_ok {
      return Err(napi::Error::new(
        napi::Status::from(status),
        "Failed to create string",
      ));
    }
    Ok(out)
  }
}

impl FromNapiValue for FastStr {
  unsafe fn from_napi_value(env: sys::napi_env, val: sys::napi_value) -> napi::Result<Self> {
    Ok(FastStr(unsafe { String::from_napi_value(env, val)? }))
  }
}

#[napi(object)]
pub struct JsIndentOptions {
  pub exclude: Option<Vec<Vec<u32>>>,
  pub indent_start: Option<bool>,
}

impl From<JsIndentOptions> for IndentOptions {
  fn from(js_indent_options: JsIndentOptions) -> Self {
    IndentOptions {
      exclude: js_indent_options.exclude,
      indent_start: js_indent_options.indent_start,
    }
  }
}

#[napi(object)]
#[derive(Clone)]
pub struct JsMagicStringOptions {
  pub filename: Option<String>,
  pub indent_exclusion_ranges: Option<Either<Vec<u32>, Vec<Vec<u32>>>>,
  pub ignore_list: Option<bool>,
}

impl From<JsMagicStringOptions> for MagicStringOptions {
  fn from(js_magic_string_options: JsMagicStringOptions) -> Self {
    let indent_exclusion_ranges =
      if let Some(indent_exclusion_ranges) = js_magic_string_options.indent_exclusion_ranges {
        match indent_exclusion_ranges {
          Either::A(v) => Some(IndentExclusionRanges::Single(v)),
          Either::B(v) => Some(IndentExclusionRanges::Nested(v)),
        }
      } else {
        None
      };
    MagicStringOptions {
      filename: js_magic_string_options.filename,
      indent_exclusion_ranges,
      ignore_list: js_magic_string_options.ignore_list,
    }
  }
}

#[napi(object)]
pub struct JsGenerateMapOptions {
  pub file: Option<String>,
  pub source: Option<String>,
  pub source_root: Option<String>,
  pub include_content: Option<bool>,
  pub hires: Option<bool>,
}

impl From<JsGenerateMapOptions> for GenerateMapOptions {
  fn from(js_generate_map_options: JsGenerateMapOptions) -> Self {
    GenerateMapOptions {
      file: js_generate_map_options.file,
      source: js_generate_map_options.source,
      source_root: js_generate_map_options.source_root,
      include_content: js_generate_map_options.include_content,
      hires: js_generate_map_options.hires,
    }
  }
}

#[derive(Clone)]
#[napi(object)]
pub struct JsOverwriteOptions {
  pub content_only: Option<bool>,
  pub store_name: Option<bool>,
  pub overwrite: Option<bool>,
}

impl From<JsOverwriteOptions> for OverwriteOptions {
  fn from(js_overwrite_options: JsOverwriteOptions) -> Self {
    OverwriteOptions {
      content_only: js_overwrite_options.content_only,
      store_name: js_overwrite_options.store_name,
      overwrite: js_overwrite_options.overwrite,
    }
  }
}

#[napi(object)]
pub struct StrionRegex {
  pub global: Option<bool>,
  pub rule: String,
}

#[napi(object)]
pub struct JsSourceMap {
  pub version: u8,
  pub file: Option<String>,
  pub source_root: Option<String>,
  pub sources: Vec<String>,
  pub sources_content: Option<Vec<String>>,
  pub names: Vec<String>,
  #[napi(ts_type = "string")]
  pub mappings: FastStr,
  pub x_google_ignoreList: Option<Vec<u8>>,
}

impl From<SourceMap> for JsSourceMap {
  fn from(source_map: SourceMap) -> Self {
    JsSourceMap {
      version: source_map.version,
      file: source_map.file,
      source_root: source_map.source_root,
      sources: source_map.sources,
      sources_content: source_map.sources_content,
      names: source_map.names,
      mappings: FastStr(source_map.mappings),
      x_google_ignoreList: source_map.x_google_ignoreList,
    }
  }
}

/// Wire form of `JsDecodedMap`; `mappings` is decoded to nested arrays in `main.js`
#[napi(object, js_name = "JsDecodedMapFlat")]
pub struct JsDecodedMapFlat {
  pub version: u8,
  pub file: Option<String>,
  pub source_root: Option<String>,
  pub sources: Vec<String>,
  pub sources_content: Option<Vec<String>>,
  pub names: Vec<String>,
  pub mappings: Uint32Array,
  pub x_google_ignoreList: Option<Vec<u8>>,
}

impl From<FlatDecodedMap> for JsDecodedMapFlat {
  fn from(m: FlatDecodedMap) -> Self {
    JsDecodedMapFlat {
      version: m.version,
      file: m.file,
      source_root: m.source_root,
      sources: m.sources,
      sources_content: m.sources_content,
      names: m.names,
      mappings: Uint32Array::new(m.mappings),
      x_google_ignoreList: m.x_google_ignoreList,
    }
  }
}

#[napi(object)]
pub struct JsDecodedMap {
  pub version: u8,
  pub file: Option<String>,
  pub source_root: Option<String>,
  pub sources: Vec<String>,
  pub sources_content: Option<Vec<String>>,
  pub names: Vec<String>,
  pub mappings: Vec<Vec<Vec<i64>>>,
  pub x_google_ignoreList: Option<Vec<u8>>,
}

impl From<DecodedMap> for JsDecodedMap {
  fn from(decoded_map: DecodedMap) -> Self {
    JsDecodedMap {
      version: decoded_map.version,
      file: decoded_map.file,
      source_root: decoded_map.source_root,
      sources: decoded_map.sources,
      sources_content: decoded_map.sources_content,
      names: decoded_map.names,
      mappings: decoded_map.mappings,
      x_google_ignoreList: decoded_map.x_google_ignoreList,
    }
  }
}
