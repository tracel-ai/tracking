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
//! assert_eq!(optimizer.get("name"), Some(&Value::String("adamw".into())));
//! assert_eq!(optimizer.to_string(), "{name: adamw, betas: [0.9, 0.999]}");
//! ```

use std::borrow::{Borrow, Cow};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::hash::{BuildHasher, Hash, Hasher};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Maximum UTF-8 byte length stored inline inside [`Str`] without heap allocation.
const INLINE_CAP: usize = 22;

#[derive(Clone)]
enum StrRepr {
    Inline { len: u8, bytes: [u8; INLINE_CAP] },
    Heap(Arc<str>),
}

/// An immutable string stored in a [`Value`].
///
/// Short strings (up to 22 UTF-8 bytes) are stored inline with no heap allocation; longer
/// strings are reference-counted (`Arc<str>`) so cloning is always cheap.
#[derive(Clone)]
pub struct Str(StrRepr);

impl Str {
    /// Creates a new [`Str`] from `text`.
    #[inline]
    pub fn new(text: &str) -> Str {
        let len = text.len();
        if len <= INLINE_CAP {
            let mut bytes = [0u8; INLINE_CAP];
            bytes[..len].copy_from_slice(text.as_bytes());
            Str(StrRepr::Inline {
                len: len as u8,
                bytes,
            })
        } else {
            Str(StrRepr::Heap(Arc::from(text)))
        }
    }

    /// Returns the string as a `&str`.
    #[inline]
    pub fn as_str(&self) -> &str {
        match &self.0 {
            StrRepr::Inline { len, bytes } => {
                // Only valid UTF-8 slices are ever written into `bytes[..len]`.
                std::str::from_utf8(&bytes[..usize::from(*len)]).unwrap_or("")
            }
            StrRepr::Heap(text) => text,
        }
    }

    /// Returns the byte slice of this string.
    #[inline]
    fn as_bytes_raw(&self) -> &[u8] {
        match &self.0 {
            StrRepr::Inline { len, bytes } => &bytes[..usize::from(*len)],
            StrRepr::Heap(text) => text.as_bytes(),
        }
    }
}

impl Default for Str {
    #[inline]
    fn default() -> Str {
        Str(StrRepr::Inline {
            len: 0,
            bytes: [0u8; INLINE_CAP],
        })
    }
}

impl Deref for Str {
    type Target = str;

    #[inline]
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Str {
    #[inline]
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Borrow<str> for Str {
    #[inline]
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl From<&str> for Str {
    #[inline]
    fn from(text: &str) -> Str {
        Str::new(text)
    }
}

impl From<String> for Str {
    #[inline]
    fn from(text: String) -> Str {
        if text.len() <= INLINE_CAP {
            Str::new(&text)
        } else {
            Str(StrRepr::Heap(Arc::from(text)))
        }
    }
}

impl From<Cow<'_, str>> for Str {
    #[inline]
    fn from(text: Cow<'_, str>) -> Str {
        match text {
            Cow::Borrowed(text) => Str::new(text),
            Cow::Owned(text) => Str::from(text),
        }
    }
}

impl From<Arc<str>> for Str {
    #[inline]
    fn from(text: Arc<str>) -> Str {
        if text.len() <= INLINE_CAP {
            Str::new(&text)
        } else {
            Str(StrRepr::Heap(text))
        }
    }
}

impl From<Str> for String {
    #[inline]
    fn from(text: Str) -> String {
        text.as_str().to_owned()
    }
}

impl PartialEq for Str {
    #[inline]
    fn eq(&self, other: &Str) -> bool {
        self.as_bytes_raw() == other.as_bytes_raw()
    }
}

impl Eq for Str {}

impl PartialEq<str> for Str {
    #[inline]
    fn eq(&self, other: &str) -> bool {
        self.as_bytes_raw() == other.as_bytes()
    }
}

impl PartialEq<&str> for Str {
    #[inline]
    fn eq(&self, other: &&str) -> bool {
        self.as_bytes_raw() == other.as_bytes()
    }
}

impl PartialEq<String> for Str {
    #[inline]
    fn eq(&self, other: &String) -> bool {
        self.as_bytes_raw() == other.as_bytes()
    }
}

impl PartialEq<Str> for &str {
    #[inline]
    fn eq(&self, other: &Str) -> bool {
        self.as_bytes() == other.as_bytes_raw()
    }
}

impl PartialEq<Str> for String {
    #[inline]
    fn eq(&self, other: &Str) -> bool {
        self.as_bytes() == other.as_bytes_raw()
    }
}

impl PartialOrd for Str {
    #[inline]
    fn partial_cmp(&self, other: &Str) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Str {
    #[inline]
    fn cmp(&self, other: &Str) -> Ordering {
        self.as_bytes_raw().cmp(other.as_bytes_raw())
    }
}

impl Hash for Str {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl fmt::Display for Str {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Debug for Str {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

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
    String(Str),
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
            Value::String(value) => f.write_str(value.as_str()),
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

type Entry = (Cow<'static, str>, Value);

/// Named values, in the order they were added.
///
/// Adding a name that is already there replaces its value in place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attributes {
    entries: Vec<Entry>,
}

impl Attributes {
    /// Returns an empty set of attributes.
    #[inline]
    pub fn new() -> Attributes {
        Attributes {
            entries: Vec::new(),
        }
    }

    #[inline]
    pub(crate) fn with_capacity(capacity: usize) -> Attributes {
        Attributes {
            entries: Vec::with_capacity(capacity),
        }
    }

    #[inline]
    pub(crate) fn from_one(name: Cow<'static, str>, value: Value) -> Attributes {
        Attributes {
            entries: vec![(name, value)],
        }
    }

    #[cfg(feature = "serde")]
    #[inline]
    pub(crate) fn from_vec(entries: Vec<Entry>) -> Attributes {
        Attributes { entries }
    }

    #[inline]
    pub(crate) fn reserve(&mut self, additional: usize) {
        self.entries.reserve(additional);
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
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if there are no attributes.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Adds every attribute of `other`, replacing those with the same names.
    pub fn extend(&mut self, other: Attributes) {
        if self.entries.is_empty() {
            self.entries = other.entries;
            return;
        }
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
        let iter = iter.into_iter();
        let mut attributes = Attributes::with_capacity(iter.size_hint().0);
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
    #[inline]
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

impl<T: ToValue + ?Sized> ToValue for &mut T {
    #[inline]
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

impl<T: ToValue + ?Sized> ToValue for Box<T> {
    #[inline]
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

impl ToValue for Value {
    #[inline]
    fn to_value(&self) -> Value {
        self.clone()
    }
}

impl ToValue for Attributes {
    #[inline]
    fn to_value(&self) -> Value {
        Value::Map(self.clone())
    }
}

impl ToValue for Str {
    #[inline]
    fn to_value(&self) -> Value {
        Value::String(self.clone())
    }
}

impl ToValue for str {
    #[inline]
    fn to_value(&self) -> Value {
        Value::String(Str::new(self))
    }
}

impl ToValue for String {
    #[inline]
    fn to_value(&self) -> Value {
        Value::String(Str::new(self))
    }
}

impl ToValue for Cow<'_, str> {
    #[inline]
    fn to_value(&self) -> Value {
        Value::String(Str::new(self))
    }
}

impl ToValue for Path {
    fn to_value(&self) -> Value {
        Value::String(Str::from(self.to_string_lossy()))
    }
}

impl ToValue for PathBuf {
    fn to_value(&self) -> Value {
        self.as_path().to_value()
    }
}

impl ToValue for bool {
    #[inline]
    fn to_value(&self) -> Value {
        Value::Bool(*self)
    }
}

macro_rules! numbers {
    ($variant:ident as $as:ty: $($ty:ty),*) => {
        $(
            impl ToValue for $ty {
                #[inline]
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
/// Struct fields become a map, with their names sorted. An integer that isn't negative
/// becomes a [`Value::U64`]. Map keys that are numbers or booleans become strings, like
/// `"1"` or `"true"`. A value that fails to serialize, like a map whose keys are lists or an
/// integer that doesn't fit 64 bits, becomes [`Value::Null`], and so does a NaN or infinite
/// float.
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
    serde_impls::to_value(value)
}

#[cfg(feature = "serde")]
mod serde_impls {
    use super::{Attributes, Str, Value};
    use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
    use serde::ser::{Serialize, SerializeMap, Serializer};
    use std::borrow::Cow;
    use std::fmt;

    impl Serialize for Str {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_str(self.as_str())
        }
    }

    impl<'de> Deserialize<'de> for Str {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Str, D::Error> {
            struct StrVisitor;

            impl Visitor<'_> for StrVisitor {
                type Value = Str;

                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("a string")
                }

                fn visit_str<E>(self, value: &str) -> Result<Str, E> {
                    Ok(Str::new(value))
                }

                fn visit_string<E>(self, value: String) -> Result<Str, E> {
                    Ok(Str::from(value))
                }
            }

            deserializer.deserialize_str(StrVisitor)
        }
    }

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
                Value::String(value) => serializer.serialize_str(value.as_str()),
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
            Ok(Value::String(Str::new(value)))
        }

        fn visit_string<E>(self, value: String) -> Result<Value, E> {
            Ok(Value::String(Str::from(value)))
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
            let mut values = Vec::with_capacity(seq.size_hint().unwrap_or(0));
            while let Some(value) = seq.next_element()? {
                values.push(value);
            }
            Ok(Value::List(values))
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
            let mut attributes = Attributes::with_capacity(map.size_hint().unwrap_or(0));
            while let Some((name, value)) = map.next_entry::<String, Value>()? {
                attributes.set(name.into(), value);
            }
            Ok(Value::Map(attributes))
        }
    }

    #[derive(Debug)]
    struct SerError;

    impl fmt::Display for SerError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("could not serialize attribute value")
        }
    }

    impl std::error::Error for SerError {}

    impl serde::ser::Error for SerError {
        fn custom<T: fmt::Display>(_msg: T) -> Self {
            SerError
        }
    }

    pub(super) fn to_value<T: Serialize + ?Sized>(value: &T) -> Value {
        value.serialize(ValueSerializer).unwrap_or(Value::Null)
    }

    /// Serializes into a `Value` the way `serde_json::to_value` builds its tree, without
    /// building it.
    struct ValueSerializer;

    impl Serializer for ValueSerializer {
        type Ok = Value;
        type Error = SerError;
        type SerializeSeq = SeqSerializer;
        type SerializeTuple = SeqSerializer;
        type SerializeTupleStruct = SeqSerializer;
        type SerializeTupleVariant = TupleVariantSerializer;
        type SerializeMap = MapSerializer;
        type SerializeStruct = StructSerializer;
        type SerializeStructVariant = StructVariantSerializer;

        fn serialize_bool(self, v: bool) -> Result<Value, SerError> {
            Ok(Value::Bool(v))
        }

        fn serialize_i8(self, v: i8) -> Result<Value, SerError> {
            Ok(integer(i64::from(v)))
        }

        fn serialize_i16(self, v: i16) -> Result<Value, SerError> {
            Ok(integer(i64::from(v)))
        }

        fn serialize_i32(self, v: i32) -> Result<Value, SerError> {
            Ok(integer(i64::from(v)))
        }

        fn serialize_i64(self, v: i64) -> Result<Value, SerError> {
            Ok(integer(v))
        }

        fn serialize_i128(self, v: i128) -> Result<Value, SerError> {
            match u64::try_from(v) {
                Ok(v) => Ok(Value::U64(v)),
                Err(_) => i64::try_from(v).map(Value::I64).map_err(|_| SerError),
            }
        }

        fn serialize_u8(self, v: u8) -> Result<Value, SerError> {
            Ok(Value::U64(u64::from(v)))
        }

        fn serialize_u16(self, v: u16) -> Result<Value, SerError> {
            Ok(Value::U64(u64::from(v)))
        }

        fn serialize_u32(self, v: u32) -> Result<Value, SerError> {
            Ok(Value::U64(u64::from(v)))
        }

        fn serialize_u64(self, v: u64) -> Result<Value, SerError> {
            Ok(Value::U64(v))
        }

        fn serialize_u128(self, v: u128) -> Result<Value, SerError> {
            u64::try_from(v).map(Value::U64).map_err(|_| SerError)
        }

        fn serialize_f32(self, v: f32) -> Result<Value, SerError> {
            self.serialize_f64(f64::from(v))
        }

        fn serialize_f64(self, v: f64) -> Result<Value, SerError> {
            Ok(if v.is_finite() {
                Value::F64(v)
            } else {
                Value::Null
            })
        }

        fn serialize_char(self, v: char) -> Result<Value, SerError> {
            let mut buf = [0u8; 4];
            Ok(Value::String(Str::new(v.encode_utf8(&mut buf))))
        }

        fn serialize_str(self, v: &str) -> Result<Value, SerError> {
            Ok(Value::String(Str::new(v)))
        }

        fn serialize_bytes(self, v: &[u8]) -> Result<Value, SerError> {
            Ok(Value::List(
                v.iter().map(|&b| Value::U64(u64::from(b))).collect(),
            ))
        }

        fn serialize_none(self) -> Result<Value, SerError> {
            Ok(Value::Null)
        }

        fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<Value, SerError> {
            value.serialize(self)
        }

        fn serialize_unit(self) -> Result<Value, SerError> {
            Ok(Value::Null)
        }

        fn serialize_unit_struct(self, _name: &'static str) -> Result<Value, SerError> {
            Ok(Value::Null)
        }

        fn serialize_unit_variant(
            self,
            _name: &'static str,
            _variant_index: u32,
            variant: &'static str,
        ) -> Result<Value, SerError> {
            Ok(Value::String(Str::new(variant)))
        }

        fn serialize_newtype_struct<T: ?Sized + Serialize>(
            self,
            _name: &'static str,
            value: &T,
        ) -> Result<Value, SerError> {
            value.serialize(self)
        }

        fn serialize_newtype_variant<T: ?Sized + Serialize>(
            self,
            _name: &'static str,
            _variant_index: u32,
            variant: &'static str,
            value: &T,
        ) -> Result<Value, SerError> {
            Ok(Value::Map(Attributes::from_one(
                Cow::Borrowed(variant),
                value.serialize(self)?,
            )))
        }

        fn serialize_seq(self, len: Option<usize>) -> Result<SeqSerializer, SerError> {
            Ok(SeqSerializer {
                values: Vec::with_capacity(len.unwrap_or(0)),
            })
        }

        fn serialize_tuple(self, len: usize) -> Result<SeqSerializer, SerError> {
            self.serialize_seq(Some(len))
        }

        fn serialize_tuple_struct(
            self,
            _name: &'static str,
            len: usize,
        ) -> Result<SeqSerializer, SerError> {
            self.serialize_seq(Some(len))
        }

        fn serialize_tuple_variant(
            self,
            _name: &'static str,
            _variant_index: u32,
            variant: &'static str,
            len: usize,
        ) -> Result<TupleVariantSerializer, SerError> {
            Ok(TupleVariantSerializer {
                variant,
                values: Vec::with_capacity(len),
            })
        }

        fn serialize_map(self, len: Option<usize>) -> Result<MapSerializer, SerError> {
            Ok(MapSerializer {
                entries: Vec::with_capacity(len.unwrap_or(0)),
                next_key: None,
            })
        }

        fn serialize_struct(
            self,
            _name: &'static str,
            len: usize,
        ) -> Result<StructSerializer, SerError> {
            Ok(StructSerializer {
                entries: Vec::with_capacity(len),
            })
        }

        fn serialize_struct_variant(
            self,
            _name: &'static str,
            _variant_index: u32,
            variant: &'static str,
            len: usize,
        ) -> Result<StructVariantSerializer, SerError> {
            Ok(StructVariantSerializer {
                variant,
                entries: Vec::with_capacity(len),
            })
        }
    }

    /// An integer that isn't negative is a `U64`, as `serde_json` reads it.
    fn integer(value: i64) -> Value {
        u64::try_from(value).map_or(Value::I64(value), Value::U64)
    }

    /// Sorts the entries by name. Of entries with the same name, the last one is kept.
    fn finish_sorted(mut entries: Vec<(Cow<'static, str>, Value)>) -> Attributes {
        entries.reverse();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries.dedup_by(|later, earlier| later.0 == earlier.0);
        Attributes::from_vec(entries)
    }

    struct SeqSerializer {
        values: Vec<Value>,
    }

    impl serde::ser::SerializeSeq for SeqSerializer {
        type Ok = Value;
        type Error = SerError;

        fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), SerError> {
            self.values.push(value.serialize(ValueSerializer)?);
            Ok(())
        }

        fn end(self) -> Result<Value, SerError> {
            Ok(Value::List(self.values))
        }
    }

    impl serde::ser::SerializeTuple for SeqSerializer {
        type Ok = Value;
        type Error = SerError;

        fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), SerError> {
            serde::ser::SerializeSeq::serialize_element(self, value)
        }

        fn end(self) -> Result<Value, SerError> {
            serde::ser::SerializeSeq::end(self)
        }
    }

    impl serde::ser::SerializeTupleStruct for SeqSerializer {
        type Ok = Value;
        type Error = SerError;

        fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), SerError> {
            serde::ser::SerializeSeq::serialize_element(self, value)
        }

        fn end(self) -> Result<Value, SerError> {
            serde::ser::SerializeSeq::end(self)
        }
    }

    struct TupleVariantSerializer {
        variant: &'static str,
        values: Vec<Value>,
    }

    impl serde::ser::SerializeTupleVariant for TupleVariantSerializer {
        type Ok = Value;
        type Error = SerError;

        fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), SerError> {
            self.values.push(value.serialize(ValueSerializer)?);
            Ok(())
        }

        fn end(self) -> Result<Value, SerError> {
            Ok(Value::Map(Attributes::from_one(
                Cow::Borrowed(self.variant),
                Value::List(self.values),
            )))
        }
    }

    struct KeySerializer;

    impl Serializer for KeySerializer {
        type Ok = Cow<'static, str>;
        type Error = SerError;
        type SerializeSeq = serde::ser::Impossible<Self::Ok, SerError>;
        type SerializeTuple = serde::ser::Impossible<Self::Ok, SerError>;
        type SerializeTupleStruct = serde::ser::Impossible<Self::Ok, SerError>;
        type SerializeTupleVariant = serde::ser::Impossible<Self::Ok, SerError>;
        type SerializeMap = serde::ser::Impossible<Self::Ok, SerError>;
        type SerializeStruct = serde::ser::Impossible<Self::Ok, SerError>;
        type SerializeStructVariant = serde::ser::Impossible<Self::Ok, SerError>;

        fn serialize_str(self, v: &str) -> Result<Self::Ok, SerError> {
            Ok(Cow::Owned(v.to_owned()))
        }

        fn serialize_char(self, v: char) -> Result<Self::Ok, SerError> {
            Ok(Cow::Owned(v.to_string()))
        }

        fn serialize_unit_variant(
            self,
            _name: &'static str,
            _variant_index: u32,
            variant: &'static str,
        ) -> Result<Self::Ok, SerError> {
            Ok(Cow::Borrowed(variant))
        }

        fn serialize_newtype_struct<T: ?Sized + Serialize>(
            self,
            _name: &'static str,
            value: &T,
        ) -> Result<Self::Ok, SerError> {
            value.serialize(self)
        }

        fn serialize_bool(self, v: bool) -> Result<Self::Ok, SerError> {
            Ok(Cow::Owned(v.to_string()))
        }
        fn serialize_i8(self, v: i8) -> Result<Self::Ok, SerError> {
            Ok(Cow::Owned(v.to_string()))
        }
        fn serialize_i16(self, v: i16) -> Result<Self::Ok, SerError> {
            Ok(Cow::Owned(v.to_string()))
        }
        fn serialize_i32(self, v: i32) -> Result<Self::Ok, SerError> {
            Ok(Cow::Owned(v.to_string()))
        }
        fn serialize_i64(self, v: i64) -> Result<Self::Ok, SerError> {
            Ok(Cow::Owned(v.to_string()))
        }
        fn serialize_u8(self, v: u8) -> Result<Self::Ok, SerError> {
            Ok(Cow::Owned(v.to_string()))
        }
        fn serialize_u16(self, v: u16) -> Result<Self::Ok, SerError> {
            Ok(Cow::Owned(v.to_string()))
        }
        fn serialize_u32(self, v: u32) -> Result<Self::Ok, SerError> {
            Ok(Cow::Owned(v.to_string()))
        }
        fn serialize_u64(self, v: u64) -> Result<Self::Ok, SerError> {
            Ok(Cow::Owned(v.to_string()))
        }
        fn serialize_i128(self, v: i128) -> Result<Self::Ok, SerError> {
            Ok(Cow::Owned(v.to_string()))
        }
        fn serialize_u128(self, v: u128) -> Result<Self::Ok, SerError> {
            Ok(Cow::Owned(v.to_string()))
        }
        fn serialize_f32(self, v: f32) -> Result<Self::Ok, SerError> {
            match v.is_finite() {
                true => Ok(Cow::Owned(format!("{v:?}"))),
                false => Err(SerError),
            }
        }
        fn serialize_f64(self, v: f64) -> Result<Self::Ok, SerError> {
            match v.is_finite() {
                true => Ok(Cow::Owned(format!("{v:?}"))),
                false => Err(SerError),
            }
        }
        fn serialize_bytes(self, _: &[u8]) -> Result<Self::Ok, SerError> {
            Err(SerError)
        }
        fn serialize_none(self) -> Result<Self::Ok, SerError> {
            Err(SerError)
        }
        fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<Self::Ok, SerError> {
            Err(SerError)
        }
        fn serialize_unit(self) -> Result<Self::Ok, SerError> {
            Err(SerError)
        }
        fn serialize_unit_struct(self, _: &'static str) -> Result<Self::Ok, SerError> {
            Err(SerError)
        }
        fn serialize_newtype_variant<T: ?Sized + Serialize>(
            self,
            _: &'static str,
            _: u32,
            _: &'static str,
            _: &T,
        ) -> Result<Self::Ok, SerError> {
            Err(SerError)
        }
        fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, SerError> {
            Err(SerError)
        }
        fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, SerError> {
            Err(SerError)
        }
        fn serialize_tuple_struct(
            self,
            _: &'static str,
            _: usize,
        ) -> Result<Self::SerializeTupleStruct, SerError> {
            Err(SerError)
        }
        fn serialize_tuple_variant(
            self,
            _: &'static str,
            _: u32,
            _: &'static str,
            _: usize,
        ) -> Result<Self::SerializeTupleVariant, SerError> {
            Err(SerError)
        }
        fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, SerError> {
            Err(SerError)
        }
        fn serialize_struct(
            self,
            _: &'static str,
            _: usize,
        ) -> Result<Self::SerializeStruct, SerError> {
            Err(SerError)
        }
        fn serialize_struct_variant(
            self,
            _: &'static str,
            _: u32,
            _: &'static str,
            _: usize,
        ) -> Result<Self::SerializeStructVariant, SerError> {
            Err(SerError)
        }
    }

    struct MapSerializer {
        entries: Vec<(Cow<'static, str>, Value)>,
        next_key: Option<Cow<'static, str>>,
    }

    impl serde::ser::SerializeMap for MapSerializer {
        type Ok = Value;
        type Error = SerError;

        fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), SerError> {
            self.next_key = Some(key.serialize(KeySerializer)?);
            Ok(())
        }

        fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), SerError> {
            let key = self.next_key.take().ok_or(SerError)?;
            self.entries.push((key, value.serialize(ValueSerializer)?));
            Ok(())
        }

        fn end(self) -> Result<Value, SerError> {
            Ok(Value::Map(finish_sorted(self.entries)))
        }
    }

    struct StructSerializer {
        entries: Vec<(Cow<'static, str>, Value)>,
    }

    impl serde::ser::SerializeStruct for StructSerializer {
        type Ok = Value;
        type Error = SerError;

        fn serialize_field<T: ?Sized + Serialize>(
            &mut self,
            key: &'static str,
            value: &T,
        ) -> Result<(), SerError> {
            self.entries
                .push((Cow::Borrowed(key), value.serialize(ValueSerializer)?));
            Ok(())
        }

        fn end(self) -> Result<Value, SerError> {
            Ok(Value::Map(finish_sorted(self.entries)))
        }
    }

    struct StructVariantSerializer {
        variant: &'static str,
        entries: Vec<(Cow<'static, str>, Value)>,
    }

    impl serde::ser::SerializeStructVariant for StructVariantSerializer {
        type Ok = Value;
        type Error = SerError;

        fn serialize_field<T: ?Sized + Serialize>(
            &mut self,
            key: &'static str,
            value: &T,
        ) -> Result<(), SerError> {
            self.entries
                .push((Cow::Borrowed(key), value.serialize(ValueSerializer)?));
            Ok(())
        }

        fn end(self) -> Result<Value, SerError> {
            Ok(Value::Map(Attributes::from_one(
                Cow::Borrowed(self.variant),
                Value::Map(finish_sorted(self.entries)),
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Attributes, Str, ToValue, Value};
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
    fn a_short_string_reads_back() {
        let text = "0123456789012345678901";

        assert_eq!(Str::new(text).as_str(), text);
    }

    #[test]
    fn a_long_string_reads_back() {
        let text = "https://example.com/very/long/path/to/model.safetensors";

        assert_eq!(Str::new(text).as_str(), text);
    }

    #[test]
    fn a_string_converts_into_the_same_string() {
        let text = String::from("https://example.com/very/long/path/to/model.safetensors");

        assert_eq!(String::from(Str::from(text.clone())), text);
    }

    #[test]
    fn nested_values_display_like_json() {
        let layers = BTreeMap::from([("hidden", vec![64u32, 64]), ("out", vec![10])]);
        let value = (Some(&layers), None::<u8>);

        let text = format!("{} {}", value.0.to_value(), value.1.to_value());

        assert_eq!(text, "{hidden: [64, 64], out: [10]} null");
    }

    #[cfg(feature = "serde")]
    mod serde {
        use super::super::{Value, serde};
        use std::collections::BTreeMap;

        #[derive(::serde::Serialize)]
        struct Wide {
            small: i128,
            large: u128,
        }

        #[derive(::serde::Serialize)]
        struct Unordered {
            z: u8,
            a: u8,
        }

        #[test]
        fn struct_fields_are_sorted_by_name() {
            let value = serde(&Unordered { z: 1, a: 2 });

            assert_eq!(value.to_string(), "{a: 2, z: 1}");
        }

        #[test]
        fn a_float_that_is_not_finite_is_null() {
            assert_eq!(serde(&f64::NAN), Value::Null);
        }

        #[test]
        fn a_non_negative_signed_integer_is_unsigned() {
            assert!(matches!(serde(&7i32), Value::U64(7)));
        }

        #[test]
        fn a_negative_integer_is_signed() {
            assert!(matches!(serde(&-7i32), Value::I64(-7)));
        }

        #[test]
        fn wide_integers_that_fit_64_bits_are_kept() {
            let value = serde(&Wide {
                small: -3,
                large: u128::from(u64::MAX),
            });

            assert_eq!(
                value.to_string(),
                format!("{{large: {}, small: -3}}", u64::MAX)
            );
        }

        #[test]
        fn a_wide_integer_that_does_not_fit_64_bits_fails() {
            let value = serde(&Wide {
                small: 0,
                large: u128::MAX,
            });

            assert_eq!(value, Value::Null);
        }

        #[test]
        fn integer_and_boolean_map_keys_become_strings() {
            let map = (
                BTreeMap::from([(1u32, "one")]),
                BTreeMap::from([(-1i64, "minus one")]),
                BTreeMap::from([(true, "yes")]),
            );

            let value = serde(&map);

            assert_eq!(
                value.to_string(),
                "[{1: one}, {-1: minus one}, {true: yes}]"
            );
        }

        struct Twice;

        impl ::serde::Serialize for Twice {
            fn serialize<S: ::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                use ::serde::ser::SerializeMap;
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("a", &1)?;
                map.serialize_entry("a", &2)?;
                map.end()
            }
        }

        #[test]
        fn a_repeated_map_key_keeps_the_last_value() {
            assert_eq!(serde(&Twice).to_string(), "{a: 2}");
        }

        #[test]
        fn a_map_key_that_is_a_list_fails() {
            let map = BTreeMap::from([(vec![1u8], "list")]);

            assert_eq!(serde(&map), Value::Null);
        }
    }
}
