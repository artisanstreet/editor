use serde::Deserializer;
use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

#[derive(Clone, Copy)]
enum Fields {
    Claude,
    ClaudeMessage,
    Codex,
    Payload,
    Info,
    LastUsage,
    TotalUsage,
    Limits,
    Skip,
}

impl<'de> DeserializeSeed<'de> for Fields {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Fields {
    type Value = Value;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON value in an engine log")
    }

    fn visit_bool<E>(self, _: bool) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_str<E>(self, _: &str) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        while seq.next_element_seed(Self::Skip)?.is_some() {}
        Ok(Value::Null)
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Value, M::Error> {
        if matches!(self, Self::Skip) {
            while map.next_key_seed(Self::Skip)?.is_some() {
                map.next_value_seed(Self::Skip)?;
            }
            return Ok(Value::Null);
        }
        let mut selected = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            let value = match (self, key.as_str()) {
                (Self::Claude, "message") => map.next_value_seed(Self::ClaudeMessage)?,
                (Self::Codex, "payload") => map.next_value_seed(Self::Payload)?,
                (Self::Payload, "info") => map.next_value_seed(Self::Info)?,
                (Self::Payload, "rate_limits") => map.next_value_seed(Self::Limits)?,
                (Self::Info, "last_token_usage") => map.next_value_seed(Self::LastUsage)?,
                (Self::Info, "total_token_usage") => map.next_value_seed(Self::TotalUsage)?,
                (Self::Codex, "timestamp")
                | (Self::Payload, "type")
                | (Self::LastUsage, "input_tokens" | "cached_input_tokens" | "output_tokens")
                | (Self::TotalUsage, "total_tokens")
                | (Self::Limits, "limit_name" | "primary" | "secondary")
                | (Self::Claude, "type" | "timestamp")
                | (Self::ClaudeMessage, "model" | "id" | "usage") => map.next_value()?,
                _ => {
                    map.next_value_seed(Self::Skip)?;
                    continue;
                }
            };
            selected.insert(key, value);
        }
        Ok(Value::Object(selected))
    }
}

pub(super) fn claude(line: &str) -> serde_json::Result<Value> {
    Fields::Claude.read(line)
}

pub(super) fn codex(line: &str) -> serde_json::Result<Value> {
    Fields::Codex.read(line)
}

impl Fields {
    fn read(self, line: &str) -> serde_json::Result<Value> {
        let mut input = serde_json::Deserializer::from_str(line);
        let fields = self.deserialize(&mut input)?;
        input.end()?;
        Ok(fields)
    }
}
