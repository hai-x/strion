/**
 * SourceMap Spec
 * https://docs.google.com/document/d/1U1RGAehQwRypUTovF1KRlpiOFze0b-_2gc6fAH0KY0k/edit?pli=1#heading=h.mofvlxcwqzej
 */
pub mod bit_set;
pub mod error;
pub mod mappings;

use base64::{engine::general_purpose, Engine};
use error::SourcemapError;
use mappings::{encode_mappings, Mappings};
use serde_derive::Serialize;

pub static SOURCEMAP_VERSION: u8 = 3;

#[derive(Serialize)]
#[allow(non_snake_case)]
pub struct DecodedMap {
  pub version: u8,
  pub file: Option<String>,
  pub source_root: Option<String>,
  pub sources: Vec<String>,
  pub sources_content: Option<Vec<String>>,
  pub names: Vec<String>,
  pub mappings: Mappings,
  pub x_google_ignoreList: Option<Vec<u8>>,
}

/// Decoded map with mappings in the flat `FlatDecodedSink` layout
#[allow(non_snake_case)]
pub struct FlatDecodedMap {
  pub version: u8,
  pub file: Option<String>,
  pub source_root: Option<String>,
  pub sources: Vec<String>,
  pub sources_content: Option<Vec<String>>,
  pub names: Vec<String>,
  pub mappings: Vec<u32>,
  pub x_google_ignoreList: Option<Vec<u8>>,
}

#[allow(non_snake_case)]
#[derive(Serialize, Clone)]
pub struct SourceMap {
  pub version: u8,
  pub file: Option<String>,
  pub source_root: Option<String>,
  pub sources: Vec<String>,
  pub sources_content: Option<Vec<String>>,
  pub names: Vec<String>,
  pub mappings: String,
  pub x_google_ignoreList: Option<Vec<u8>>,
}

impl SourceMap {
  pub fn new(
    mappings: &str,
    file: Option<&str>,
    names: Vec<&str>,
    sources_content: Vec<Option<&str>>,
    source_root: Option<&str>,
    sources: Vec<Option<&str>>,
    #[allow(non_snake_case)] x_google_ignoreList: Option<Vec<u8>>,
  ) -> Self {
    Self {
      version: SOURCEMAP_VERSION,
      mappings: String::from(mappings),
      file: file.map(|f| f.to_owned()),
      names: names.iter().map(|&n| n.to_owned()).collect::<Vec<String>>(),
      sources_content: sources_content
        .iter()
        .map(|s| s.map(|s| s.to_owned()))
        .collect(),
      source_root: source_root.map(|s| s.to_owned()),
      sources: sources
        .iter()
        .filter_map(|s| s.map(|s| s.to_owned()))
        .collect(),
      x_google_ignoreList,
    }
  }

  // @private
  pub fn from_decoded_map(
    DecodedMap {
      version,
      file,
      mappings,
      names,
      sources_content,
      sources,
      source_root,
      x_google_ignoreList,
    }: DecodedMap,
  ) -> Result<Self, SourcemapError> {
    Ok(Self {
      version,
      file,
      mappings: encode_mappings(&mappings)?,
      names,
      sources_content,
      sources,
      source_root,
      x_google_ignoreList,
    })
  }

  #[allow(clippy::inherent_to_string)]
  pub fn to_string(&self) -> Result<String, ()> {
    let s = serde_json::to_string(self);
    match s {
      Ok(s) => Ok(s),
      Err(_) => Ok(String::default()),
    }
  }

  pub fn to_url(&self) -> Result<String, ()> {
    let str = self.to_string()?;
    let mut out = String::from("data:application/json;charset=utf-8;base64,");
    out.push_str(&general_purpose::STANDARD.encode(&str));
    Ok(out)
  }
}
