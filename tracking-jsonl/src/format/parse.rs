//! Reading a [`Line`]. When `type` is the first key, the rest of the object goes straight to
//! the derived `Deserialize` of the line's struct. Otherwise the values are kept as raw JSON
//! until `type` is found, and then given to that struct in their order.

use super::{
    EventLine, Line, MetricLine, OutputLine, ProcessLine, TaskEndLine, TaskStartLine,
    TaskUpdateLine,
};
use serde::Deserialize;
use serde::de::value::{
    BorrowedStrDeserializer, MapAccessDeserializer, MapDeserializer, StrDeserializer,
    StringDeserializer,
};
use serde::de::{self, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;

const TYPE: &str = "type";

/// The kind of a line, from its `type`.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Process,
    TaskStart,
    TaskUpdate,
    Metric,
    Event,
    Output,
    TaskEnd,
    #[serde(other)]
    Unknown,
}

/// A key of a line's object: `type`, or the name of one of the line's fields.
enum Key<'de> {
    Type,
    Field(Cow<'de, str>),
}

impl<'de> Deserialize<'de> for Line {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Line, D::Error> {
        deserializer.deserialize_map(LineVisitor)
    }
}

struct LineVisitor;

impl<'de> Visitor<'de> for LineVisitor {
    type Value = Line;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a report line")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Line, A::Error> {
        match map.next_key::<Key<'de>>()? {
            Some(Key::Type) => {
                let kind = map.next_value()?;
                read(kind, MapAccessDeserializer::new(Fields(map)))
            }
            Some(Key::Field(first)) => buffered(first, map),
            None => Err(de::Error::missing_field(TYPE)),
        }
    }
}

/// Reads a line whose `type` came after `first`.
fn buffered<'de, A: MapAccess<'de>>(first: Cow<'de, str>, mut map: A) -> Result<Line, A::Error> {
    let mut fields: Vec<(Cow<'de, str>, Box<RawValue>)> = vec![(first, map.next_value()?)];
    let mut kind = None;
    while let Some(key) = map.next_key::<Key<'de>>()? {
        match key {
            Key::Type if kind.is_some() => return Err(de::Error::duplicate_field(TYPE)),
            Key::Type => kind = Some(map.next_value()?),
            Key::Field(name) => fields.push((name, map.next_value()?)),
        }
    }
    let kind = kind.ok_or_else(|| de::Error::missing_field(TYPE))?;
    let fields = fields.iter().map(|(name, value)| (name.as_ref(), &**value));
    read(kind, MapDeserializer::new(fields)).map_err(de::Error::custom)
}

/// Reads the fields of a line of `kind`.
fn read<'de, D: Deserializer<'de>>(kind: Kind, fields: D) -> Result<Line, D::Error> {
    match kind {
        Kind::Process => ProcessLine::deserialize(fields).map(Line::Process),
        Kind::TaskStart => TaskStartLine::deserialize(fields).map(Line::TaskStart),
        Kind::TaskUpdate => TaskUpdateLine::deserialize(fields).map(Line::TaskUpdate),
        Kind::Metric => MetricLine::deserialize(fields).map(Line::Metric),
        Kind::Event => EventLine::deserialize(fields).map(Line::Event),
        Kind::Output => OutputLine::deserialize(fields).map(Line::Output),
        Kind::TaskEnd => TaskEndLine::deserialize(fields).map(Line::TaskEnd),
        Kind::Unknown => IgnoredAny::deserialize(fields).map(|_| Line::Unknown),
    }
}

/// The keys left after `type`. Another `type` is refused, as the line's struct would ignore it.
struct Fields<A>(A);

impl<'de, A: MapAccess<'de>> MapAccess<'de> for Fields<A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, A::Error> {
        self.0.next_key_seed(NotType(seed))
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, A::Error> {
        self.0.next_value_seed(seed)
    }

    fn size_hint(&self) -> Option<usize> {
        self.0.size_hint()
    }
}

/// Gives a key to `seed`, unless it is `type`.
struct NotType<K>(K);

impl<'de, K: DeserializeSeed<'de>> DeserializeSeed<'de> for NotType<K> {
    type Value = K::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<K::Value, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl<'de, K: DeserializeSeed<'de>> Visitor<'de> for NotType<K> {
    type Value = K::Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a field name")
    }

    fn visit_borrowed_str<E: de::Error>(self, key: &'de str) -> Result<K::Value, E> {
        refuse_type(key)?;
        self.0.deserialize(BorrowedStrDeserializer::new(key))
    }

    fn visit_str<E: de::Error>(self, key: &str) -> Result<K::Value, E> {
        refuse_type(key)?;
        self.0.deserialize(StrDeserializer::new(key))
    }

    fn visit_string<E: de::Error>(self, key: String) -> Result<K::Value, E> {
        refuse_type(&key)?;
        self.0.deserialize(StringDeserializer::new(key))
    }
}

fn refuse_type<E: de::Error>(key: &str) -> Result<(), E> {
    match key == TYPE {
        true => Err(E::duplicate_field(TYPE)),
        false => Ok(()),
    }
}

impl<'de> Deserialize<'de> for Key<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Key<'de>, D::Error> {
        deserializer.deserialize_str(KeyVisitor(PhantomData))
    }
}

struct KeyVisitor<'de>(PhantomData<&'de ()>);

impl<'de> Visitor<'de> for KeyVisitor<'de> {
    type Value = Key<'de>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a field name")
    }

    fn visit_borrowed_str<E>(self, key: &'de str) -> Result<Key<'de>, E> {
        Ok(Key::from(Cow::Borrowed(key)))
    }

    fn visit_str<E>(self, key: &str) -> Result<Key<'de>, E> {
        Ok(Key::from(Cow::Owned(key.to_owned())))
    }

    fn visit_string<E>(self, key: String) -> Result<Key<'de>, E> {
        Ok(Key::from(Cow::Owned(key)))
    }
}

impl<'de> From<Cow<'de, str>> for Key<'de> {
    fn from(key: Cow<'de, str>) -> Key<'de> {
        match key == TYPE {
            true => Key::Type,
            false => Key::Field(key),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::format::Line;

    fn names(text: &str) -> Vec<String> {
        let Ok(Line::TaskStart(start)) = text.parse::<Line>() else {
            panic!("not a task start: {text}");
        };
        start
            .attributes
            .iter()
            .map(|(name, _)| name.to_owned())
            .collect()
    }

    const TYPE_FIRST: &str =
        r#"{"type":"task_start","task":"a.1","name":"load","attributes":{"z":1,"a":2},"time":0}"#;
    const TYPE_LAST: &str =
        r#"{"task":"a.1","name":"load","attributes":{"z":1,"a":2},"time":0,"type":"task_start"}"#;

    #[test]
    fn a_line_with_the_type_first_keeps_the_order_of_attributes() {
        assert_eq!(names(TYPE_FIRST), ["z", "a"]);
    }

    #[test]
    fn a_line_with_the_type_later_keeps_the_order_of_attributes() {
        assert_eq!(names(TYPE_LAST), ["z", "a"]);
    }

    #[test]
    fn a_line_reads_the_same_whatever_the_place_of_its_type() {
        assert_eq!(
            TYPE_LAST.parse::<Line>().unwrap(),
            TYPE_FIRST.parse::<Line>().unwrap()
        );
    }

    #[test]
    fn a_repeated_key_after_the_type_is_refused() {
        let text =
            r#"{"type":"task_end","task":"a.1","task":"a.2","outcome":"succeeded","time":0}"#;

        assert!(text.parse::<Line>().is_err());
    }

    #[test]
    fn a_repeated_key_before_the_type_is_refused() {
        let text =
            r#"{"task":"a.1","task":"a.2","outcome":"succeeded","time":0,"type":"task_end"}"#;

        assert!(text.parse::<Line>().is_err());
    }

    #[test]
    fn a_repeated_type_is_refused() {
        let text =
            r#"{"type":"task_end","task":"a.1","outcome":"succeeded","time":0,"type":"metric"}"#;

        assert!(text.parse::<Line>().is_err());
    }

    #[test]
    fn a_line_without_a_type_is_refused() {
        assert!(r#"{"task":"a.1"}"#.parse::<Line>().is_err());
    }

    #[test]
    fn a_line_of_an_unknown_type_is_unknown() {
        let text = r#"{"type":"heartbeat","beat":{"n":1}}"#;

        assert_eq!(text.parse::<Line>().unwrap(), Line::Unknown);
    }

    #[test]
    fn a_line_of_an_unknown_type_given_later_is_unknown() {
        let text = r#"{"beat":{"n":1},"type":"heartbeat"}"#;

        assert_eq!(text.parse::<Line>().unwrap(), Line::Unknown);
    }

    #[test]
    fn a_line_missing_a_field_is_refused() {
        assert!(r#"{"type":"task_end","task":"a.1","time":0}"#.parse::<Line>().is_err());
    }
}
