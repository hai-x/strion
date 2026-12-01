// https://github.com/web-infra-dev/rspack/blob/main/crates/rspack_regex/src/napi.rs

use napi::{
  bindgen_prelude::{
    FromNapiValue, Function, JsObjectValue, Object, ToNapiValue, TypeName, Unknown,
    ValidateNapiValue,
  },
  Env, JsValue,
};

use crate::StrionRegex;

impl ValidateNapiValue for StrionRegex {}

impl TypeName for StrionRegex {
  fn type_name() -> &'static str {
    "RegExp"
  }

  fn value_type() -> napi::ValueType {
    napi::ValueType::Object
  }
}

impl FromNapiValue for StrionRegex {
  unsafe fn from_napi_value(
    env: napi::sys::napi_env,
    napi_val: napi::sys::napi_value,
  ) -> napi::Result<Self> {
    let js_object = unsafe { Object::from_napi_value(env, napi_val)? };

    let env = Env::from(env);
    let global = env.get_global()?;
    let object_prototype_to_string = global
      .get_named_property_unchecked::<Object>("Object")?
      .get_named_property::<Object>("prototype")?
      .get_named_property::<Function<(), Unknown>>("toString")?;

    let js_unknown = object_prototype_to_string.apply(&js_object, ())?;
    let js_string = js_unknown.coerce_to_string()?.into_utf8()?;
    let js_object_type = js_string.as_str()?;

    if js_object_type == "[object RegExp]" {
      let source = js_object.get_named_property::<String>("source")?;
      let flags = js_object.get_named_property::<String>("flags")?;

      Self::with_flags(&source, &flags)
        .map_err(|err| napi::Error::new(napi::Status::InvalidArg, err.to_string()))
    } else {
      Err(napi::Error::new(
        napi::Status::ObjectExpected,
        format!(
          "Expect value to be '[object RegExp]', but received {}",
          js_object_type
        ),
      ))
    }
  }
}

impl ToNapiValue for StrionRegex {
  unsafe fn to_napi_value(
    env: napi::sys::napi_env,
    val: Self,
  ) -> napi::Result<napi::sys::napi_value> {
    let env = Env::from(env);

    let global = env.get_global()?;
    let regex = global.get_named_property::<Function<(String, String), Unknown>>("RegExp")?;

    Ok(regex.new_instance((val.source, val.flags))?.raw())
  }
}
