use std::{borrow::Cow, fmt, str::FromStr};

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// RNG seed, serialized as a 16-char lowercase hex string (never a JSON number).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Seed(pub u64);

impl fmt::Display for Seed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

impl FromStr for Seed {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.len() != 16 || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(format!("seed must be 16 lowercase hex chars, got {s:?}"));
        }
        u64::from_str_radix(s, 16)
            .map(Seed)
            .map_err(|e| e.to_string())
    }
}

impl Serialize for Seed {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Seed {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = Cow::<str>::deserialize(d)?;
        s.parse().map_err(de::Error::custom)
    }
}

impl JsonSchema for Seed {
    fn schema_name() -> Cow<'static, str> {
        "Seed".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({"type": "string", "pattern": "^[0-9a-f]{16}$"})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_serializes_as_16_hex() {
        assert_eq!(
            serde_json::to_string(&Seed(42)).unwrap(),
            "\"000000000000002a\""
        );
    }
    #[test]
    fn seed_max_round_trips() {
        let s: Seed = serde_json::from_str("\"ffffffffffffffff\"").unwrap();
        assert_eq!(s, Seed(u64::MAX));
        assert_eq!(serde_json::to_string(&s).unwrap(), "\"ffffffffffffffff\"");
    }
    #[test]
    fn seed_rejects_bad_input() {
        for bad in [
            "\"2a\"",
            "\"000000000000002A\"",
            "\"zzzzzzzzzzzzzzzz\"",
            "42",
        ] {
            assert!(serde_json::from_str::<Seed>(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn seed_schema_is_hex_string() {
        let v = serde_json::to_value(schemars::schema_for!(Seed)).unwrap();
        assert_eq!(v["type"], "string");
        assert_eq!(v["pattern"], "^[0-9a-f]{16}$");
    }
}
