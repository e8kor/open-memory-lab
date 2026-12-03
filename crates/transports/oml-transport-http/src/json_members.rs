//! A request body's repeated JSON member, found before the body is read.
//!
//! `serde_json` reads a repeated member last-wins, so two readers of one
//! body could read two different requests. Every JSON body the transport
//! parses is first walked here, and a member its object already holds is
//! refused naming its JSON Pointer (ADR-0079, note of 2026-12-03; #354).

use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt;

use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};

/// The JSON Pointer (RFC 6901) of the first member `body` repeats in one
/// object, at any depth; `None` when it repeats none or is not JSON, which
/// the parse that follows refuses on its own terms.
pub(crate) fn repeated_member(body: &[u8]) -> Option<String> {
    let found = RefCell::new(None);
    let mut de = serde_json::Deserializer::from_slice(body);
    let _ = Walk {
        pointer: String::new(),
        found: &found,
    }
    .deserialize(&mut de);
    found.into_inner()
}

/// One value at `pointer`; a repeat is recorded in `found` and ends the walk.
struct Walk<'a> {
    pointer: String,
    found: &'a RefCell<Option<String>>,
}

/// A member name as one RFC 6901 reference token.
fn token(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

impl<'de> DeserializeSeed<'de> for Walk<'_> {
    type Value = ();

    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Walk<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let mut i = 0usize;
        while seq
            .next_element_seed(Walk {
                pointer: format!("{}/{i}", self.pointer),
                found: self.found,
            })?
            .is_some()
        {
            i += 1;
        }
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut seen = HashSet::new();
        while let Some(name) = map.next_key::<String>()? {
            let pointer = format!("{}/{}", self.pointer, token(&name));
            if !seen.insert(name) {
                *self.found.borrow_mut() = Some(pointer);
                return Err(de::Error::custom("a repeated member"));
            }
            map.next_value_seed(Walk {
                pointer,
                found: self.found,
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::repeated_member;

    #[test]
    fn a_body_without_a_repeat_names_none() {
        assert_eq!(repeated_member(br#"{"a":1,"b":[{"a":1},{"a":2}]}"#), None);
        assert_eq!(repeated_member(b"not json"), None);
    }

    #[test]
    fn a_repeat_is_named_by_its_pointer_with_rfc_6901_escapes() {
        assert_eq!(repeated_member(br#"{"a":1,"a":2}"#).as_deref(), Some("/a"));
        assert_eq!(
            repeated_member(br#"{"g":[{},{"x":{"r":1,"r":2}}]}"#).as_deref(),
            Some("/g/1/x/r")
        );
        assert_eq!(
            repeated_member(br#"{"a/b~":1,"a/b~":2}"#).as_deref(),
            Some("/a~1b~0")
        );
    }
}
