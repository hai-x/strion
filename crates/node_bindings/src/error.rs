use strion::error::{Error, StrionErrType};

#[inline]
pub fn to_napi_error(err: Error) -> napi::Error {
  let mut reason = String::from("<rust-magic-string> ");
  match err.err_type {
    StrionErrType::Default => {
      reason.push_str("Default error (not expected to occur)");
    }
    StrionErrType::Deprecated => {
      reason.push_str("Deprecated api error");
    }
    StrionErrType::Range => {
      reason.push_str("Index out of range");
    }
    StrionErrType::Overwrite => {
      reason.push_str("Overwrite error");
    }
    StrionErrType::Type => {
      reason.push_str("TypeError");
    }
    StrionErrType::SplitChunk => {
      reason.push_str("Split chunk error");
    }
    StrionErrType::JSON => {
      reason.push_str("Json serialize error");
    }
    StrionErrType::IO => {
      reason.push_str("IO error");
    }
    StrionErrType::Vlq => {
      reason.push_str("Vlq encode error");
    }
    StrionErrType::StringFromUTF8 => {
      reason.push_str("String from utf-8 error");
    }
    StrionErrType::Slice => {
      reason.push_str("Slice error");
    }
  }
  reason.push_str(": ");
  reason.push_str(err.err_msg.unwrap_or_default().as_str());
  napi::Error::new(napi::Status::GenericFailure, reason)
}
