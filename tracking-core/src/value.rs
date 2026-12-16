//! Attribute values.
//!
//! Tasks, metrics, events and outputs carry [`Attributes`]: named [`Value`]s that can be
//! nested, like JSON. Anything that implements [`ToValue`] can be an attribute.
//!
//! ```
//! use tracking_core::{Attributes, Value};
//!
//! let mut optimizer = Attributes::new();
//! optimizer.insert("name", "adamw");
//! optimizer.insert("betas", [0.9, 0.999]);
//! assert_eq!(optimizer.get("name"), Some(&Value::String("adamw".to_owned())));
//! assert_eq!(optimizer.to_string(), "{name: adamw, betas: [0.9, 0.999]}");
//! ```

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};

/// The value of an attribute.
///
/// Integers compare by value whatever their variant, so `I64(2) == U64(2)`: a value read
/// back from JSON is a `U64` when it isn't negative.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Value {
    /// No value.
    Null,
    /// A boolean.
    Bool(bool),
    /// A signed integer.
    I64(i64),
    /// An unsigned integer.
    U64(u64),
    /// A float. It may be NaN or infinite.
    F64(f64),
    /// A string.
    String(String),
    /// A list of values.
    List(Vec<Value>),
    /// Named values.
    Map(Attributes),
}

impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::I64(a), Value::I64(b)) => a == b,
            (Value::U64(a), Value::U64(b)) => a == b,
            (Value::I64(a), Value::U64(b)) | (Value::U64(b), Value::I64(a)) => {
                u64::try_from(*a) == Ok(*b)
            }
            (Value::F64(a), Value::F64(b)) => a == b,
            (Value::String(a), Value::String(b)) => a == b,
            (Value::List(a), Value::List(b)) => a == b,
            (Value::Map(a), Value::Map(b)) => a == b,
            _ => false,
        }
    }
}

impl fmt::Display for Value {
    /// Formats strings as they are and the rest like JSON: `[1, 2]`, `{lr: 0.001}`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => f.write_str("null"),
            Value::Bool(value) => value.fmt(f),
            Value::I64(value) => value.fmt(f),
            Value::U64(value) => value.fmt(f),
            Value::F64(value) => value.fmt(f),
            Value::String(value) => f.write_str(value),
            Value::List(values) => {
                f.write_str("[")?;
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    value.fmt(f)?;
                }
                f.write_str("]")
            }
            Value::Map(attributes) => attributes.fmt(f),
        }
    }
}

/// Named values, in the order they were added.
///
/// Adding a name that is already there replaces its value in place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attributes {
    entries: Vec<(Cow<'static, str>, Value)>,
}

impl Attributes {
    /// Returns an empty set of attributes.
    pub fn new() -> Attributes {
        Attributes::default()
    }

    /// Adds an attribute, or replaces the value of the one with the same name.
    pub fn insert(&mut self, name: impl Into<Cow<'static, str>>, value: impl ToValue) {
        self.set(name.into(), value.to_value());
    }

    pub(crate) fn set(&mut self, name: Cow<'static, str>, value: Value) {
        match self.entries.iter_mut().find(|(key, _)| *key == name) {
            Some((_, slot)) => *slot = value,
            None => self.entries.push((name, value)),
        }
    }

    /// Returns the value of the attribute named `name`.
    pub fn get(&self, name: &str) -> Option<&Value> {
        let entry = self.entries.iter().find(|(key, _)| key == name);
        entry.map(|(_, value)| value)
    }

    /// Returns the attributes in the order they were added.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &Value)> {
        self.entries.iter().map(|(key, value)| (&**key, value))
    }

    /// Returns the number of attributes.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if there are no attributes.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Adds every attribute of `other`, replacing those with the same names.
    pub fn extend(&mut self, other: Attributes) {
        for (name, value) in other.entries {
            self.set(name, value);
        }
    }
}

impl fmt::Display for Attributes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("{")?;
        for (index, (name, value)) in self.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{name}: {value}")?;
        }
        f.write_str("}")
    }
}

impl<K: Into<Cow<'static, str>>, V: ToValue> FromIterator<(K, V)> for Attributes {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Attributes {
        let mut attributes = Attributes::new();
        for (name, value) in iter {
            attributes.insert(name, value);
        }
        attributes
    }
}

/// Converts a value into an attribute [`Value`].
///
/// It takes `&self`, so arguments can be recorded without being moved.
#[diagnostic::on_unimplemented(
    message = "`{Self}` can't be an attribute value",
    label = "expected a number, boolean, string, path, list or map",
    note = "convert it, like `device.to_string()`, or use `value::serde` with the `serde` feature"
)]
pub trait ToValue {
    /// Returns the value.
    fn to_value(&self) -> Value;
}

impl<T: ToValue + ?Sized> ToValue for &T {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

impl<T: ToValue + ?Sized> ToValue for &mut T {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

impl<T: ToValue + ?Sized> ToValue for Box<T> {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

impl ToValue for Value {
    fn to_value(&self) -> Value {
        self.clone()
    }
}

impl ToValue for Attributes {
    fn to_value(&self) -> Value {
        Value::Map(self.clone())
    }
}

impl ToValue for str {
    fn to_value(&self) -> Value {
        Value::String(self.to_owned())
    }
}

impl ToValue for String {
    fn to_value(&self) -> Value {
        Value::String(self.clone())
    }
}

impl ToValue for Cow<'_, str> {
    fn to_value(&self) -> Value {
        Value::String(self.to_string())
    }
}

impl ToValue for Path {
    fn to_value(&self) -> Value {
        Value::String(self.to_string_lossy().into_owned())
    }
}

impl ToValue for PathBuf {
    fn to_value(&self) -> Value {
        self.as_path().to_value()
    }
}

impl ToValue for bool {
    fn to_value(&self) -> Value {
        Value::Bool(*self)
    }
}

macro_rules! numbers {
    ($variant:ident as $as:ty: $($ty:ty),*) => {
        $(
            impl ToValue for $ty {
                fn to_value(&self) -> Value {
                    Value::$variant(*self as $as)
                }
            }
        )*
    };
}

numbers!(I64 as i64: i8, i16, i32, i64, isize);
numbers!(U64 as u64: u8, u16, u32, u64, usize);
numbers!(F64 as f64: f32, f64);

impl<T: ToValue> ToValue for Option<T> {
    fn to_value(&self) -> Value {
        match self {
            Some(value) => value.to_value(),
            None => Value::Null,
        }
    }
}

impl<T: ToValue> ToValue for [T] {
    fn to_value(&self) -> Value {
        Value::List(self.iter().map(ToValue::to_value).collect())
    }
}

impl<T: ToValue, const N: usize> ToValue for [T; N] {
    fn to_value(&self) -> Value {
        self.as_slice().to_value()
    }
}

impl<T: ToValue> ToValue for Vec<T> {
    fn to_value(&self) -> Value {
        self.as_slice().to_value()
    }
}

impl<K: AsRef<str>, V: ToValue> ToValue for BTreeMap<K, V> {
    fn to_value(&self) -> Value {
        map(self.iter())
    }
}

impl<K: AsRef<str>, V: ToValue, S: BuildHasher> ToValue for HashMap<K, V, S> {
    fn to_value(&self) -> Value {
        map(self.iter())
    }
}

fn map<'a, K, V>(entries: impl Iterator<Item = (&'a K, &'a V)>) -> Value
where
    K: AsRef<str> + 'a,
    V: ToValue + 'a,
{
    let entries = entries.map(|(name, value)| (name.as_ref().to_owned(), value.to_value()));
    Value::Map(entries.collect())
}

/// Converts any type that implements `Serialize`, like a config struct, into a value.
///
/// Struct fields become a map, with their names sorted. A value that fails to serialize,
/// like a map whose keys aren't strings, becomes [`Value::Null`], and so does a NaN or
/// infinite float.
///
/// ```
/// #[derive(serde::Serialize)]
/// struct Config {
///     lr: f64,
///     layers: Vec<u32>,
/// }
///
/// let config = Config { lr: 3e-4, layers: vec![64, 64] };
/// let value = tracking_core::value::serde(&config);
/// assert_eq!(value.to_string(), "{layers: [64, 64], lr: 0.0003}");
/// ```
#[cfg(feature = "serde")]
pub fn serde<T: ::serde::Serialize + ?Sized>(value: &T) -> Value {
    serde_json::to_value(value).map_or(Value::Null, from_json)
}

#[cfg(feature = "serde")]
fn from_json(json: serde_json::Value) -> Value {
    match json {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(value) => Value::Bool(value),
        serde_json::Value::Number(number) => match (number.as_u64(), number.as_i64()) {
            (Some(value), _) => Value::U64(value),
            (None, Some(value)) => Value::I64(value),
            (None, None) => Value::F64(number.as_f64().unwrap_or(f64::NAN)),
        },
        serde_json::Value::String(value) => Value::String(value),
        serde_json::Value::Array(values) => {
            Value::List(values.into_iter().map(from_json).collect())
        }
        serde_json::Value::Object(entries) => {
            let entries = entries
                .into_iter()
                .map(|(name, value)| (name, from_json(value)));
            Value::Map(entries.collect())
        }
    }
}

#[cfg(feature = "serde")]
mod serde_impls {
    use super::{Attributes, Value};
    use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
    use serde::ser::{Serialize, SerializeMap, Serializer};
    use std::fmt;

    /// A float is serialized as a float, even when it is NaN or infinite. Formats with no
    /// syntax for those decide what to write: `serde_json` writes `null`. `tracking-jsonl`
    /// writes the strings `"NaN"`, `"Infinity"` and `"-Infinity"` instead.
    impl Serialize for Value {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            match self {
                Value::Null => serializer.serialize_unit(),
                Value::Bool(value) => serializer.serialize_bool(*value),
                Value::I64(value) => serializer.serialize_i64(*value),
                Value::U64(value) => serializer.serialize_u64(*value),
                Value::F64(value) => serializer.serialize_f64(*value),
                Value::String(value) => serializer.serialize_str(value),
                Value::List(values) => serializer.collect_seq(values),
                Value::Map(attributes) => attributes.serialize(serializer),
            }
        }
    }

    impl Serialize for Attributes {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut map = serializer.serialize_map(Some(self.len()))?;
            for (name, value) in self.iter() {
                map.serialize_entry(name, value)?;
            }
            map.end()
        }
    }

    impl<'de> Deserialize<'de> for Value {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Value, D::Error> {
            deserializer.deserialize_any(ValueVisitor)
        }
    }

    impl<'de> Deserialize<'de> for Attributes {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Attributes, D::Error> {
            match deserializer.deserialize_map(ValueVisitor)? {
                Value::Map(attributes) => Ok(attributes),
                _ => Err(de::Error::custom("expected a map")),
            }
        }
    }

    struct ValueVisitor;

    impl<'de> Visitor<'de> for ValueVisitor {
        type Value = Value;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an attribute value")
        }

        fn visit_unit<E>(self) -> Result<Value, E> {
            Ok(Value::Null)
        }

        fn visit_none<E>(self) -> Result<Value, E> {
            Ok(Value::Null)
        }

        fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
            Value::deserialize(deserializer)
        }

        fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
            Ok(Value::Bool(value))
        }

        fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
            Ok(Value::I64(value))
        }

        fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
            Ok(Value::U64(value))
        }

        fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
            Ok(Value::F64(value))
        }

        fn visit_str<E>(self, value: &str) -> Result<Value, E> {
            Ok(Value::String(value.to_owned()))
        }

        fn visit_string<E>(self, value: String) -> Result<Value, E> {
            Ok(Value::String(value))
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
            let mut values = Vec::new();
            while let Some(value) = seq.next_element()? {
                values.push(value);
            }
            Ok(Value::List(values))
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
            let mut attributes = Attributes::new();
            while let Some((name, value)) = map.next_entry::<String, Value>()? {
                attributes.set(name.into(), value);
            }
            Ok(Value::Map(attributes))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Attributes, ToValue, Value};
    use std::collections::BTreeMap;

    #[test]
    fn insert_replaces_in_place() {
        let mut attributes = Attributes::new();
        attributes.insert("a", 1u8);
        attributes.insert("b", 2u8);
        attributes.insert("a", 3u8);
        let names: Vec<&str> = attributes.iter().map(|(name, _)| name).collect();
        assert_eq!(
            (names, attributes.get("a")),
            (vec!["a", "b"], Some(&Value::U64(3)))
        );
    }

    #[test]
    fn integers_compare_by_value() {
        let equal = (
            Value::I64(2) == Value::U64(2),
            Value::I64(-1) == Value::U64(u64::MAX),
        );
        assert_eq!(equal, (true, false));
    }

    #[test]
    fn nested() {
        let layers = BTreeMap::from([("hidden", vec![64u32, 64]), ("out", vec![10])]);
        let value = (Some(&layers), None::<u8>);
        let text = format!("{} {}", value.0.to_value(), value.1.to_value());
        assert_eq!(text, "{hidden: [64, 64], out: [10]} null");
    }
}
