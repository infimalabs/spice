//! Typed values owned by the app-server configuration domain.

use std::fmt;

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::ser::{SerializeStruct, Serializer};
use serde::{Deserialize, Deserializer, Serialize};

const ROWS: &str = "serve.pack.rows";
const DEFAULT_ROWS: u32 = 40;
const PROJECT_NAME_LIMIT: usize = 80;

/// One trimmed project label suitable for the browser's title.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ProjectName(String);

impl ProjectName {
    /// Admit a nonempty, single-line label without bidirectional controls.
    #[must_use]
    pub fn new(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.is_empty()
            || value.chars().count() > PROJECT_NAME_LIMIT
            || value.chars().any(|ch| {
                ch.is_control()
                    || matches!(ch, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        {
            return None;
        }
        Some(Self(value.to_owned()))
    }

    /// The label with surrounding whitespace removed.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ProjectName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Label;
        impl Visitor<'_> for Label {
            type Value = ProjectName;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(
                    formatter,
                    "a nonempty single-line label of at most {PROJECT_NAME_LIMIT} characters without controls"
                )
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<ProjectName, E> {
                ProjectName::new(value)
                    .ok_or_else(|| E::invalid_value(serde::de::Unexpected::Str(value), &self))
            }
        }
        deserializer.deserialize_str(Label)
    }
}

/// Effective app-server configuration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Config {
    pack: Pack,
    project_name: Option<ProjectName>,
}

impl Config {
    /// Admit one row limit.
    ///
    /// # Errors
    ///
    /// Refuses zero or a value wider than the portable `u32` configuration
    /// range and names `serve.pack.rows`.
    pub fn new(rows: u64) -> Result<Self, ConfigError> {
        Ok(Self {
            pack: Pack {
                rows: Rows::new(rows)?,
            },
            project_name: None,
        })
    }

    /// Runtime-ready ranked-row limit.
    #[must_use]
    pub const fn rows(&self) -> usize {
        self.pack.rows.get() as usize
    }

    /// Operator override for the derived project name.
    #[must_use]
    pub const fn project_name(&self) -> Option<&ProjectName> {
        self.project_name.as_ref()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::new(u64::from(DEFAULT_ROWS)).expect("the compiled server row count is positive")
    }
}

impl Serialize for Config {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer
            .serialize_struct("ServeConfig", 1 + usize::from(self.project_name.is_some()))?;
        state.serialize_field("pack", &self.pack)?;
        if let Some(name) = &self.project_name {
            state.serialize_field("project_name", name)?;
        }
        state.end()
    }
}

impl<'de> Deserialize<'de> for Config {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(ConfigVisitor)
    }
}

struct ConfigVisitor;

impl<'de> Visitor<'de> for ConfigVisitor {
    type Value = Config;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the serve configuration table")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut config = Config::default();
        let mut pack_seen = false;
        while let Some(field) = map.next_key::<String>()? {
            match field.as_str() {
                "pack" if !pack_seen => {
                    config.pack = map.next_value()?;
                    pack_seen = true;
                }
                "project_name" if config.project_name.is_none() => {
                    config.project_name = Some(map.next_value()?);
                }
                "pack" | "project_name" => {
                    return Err(serde::de::Error::custom(format_args!(
                        "duplicate configuration field serve.{field}"
                    )));
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                    return Err(serde::de::Error::custom(format_args!(
                        "unknown configuration field serve.{field}"
                    )));
                }
            }
        }
        Ok(config)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Pack {
    rows: Rows,
}

impl Default for Pack {
    fn default() -> Self {
        Self {
            rows: Rows(DEFAULT_ROWS),
        }
    }
}

impl Serialize for Pack {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("ServePackConfig", 1)?;
        state.serialize_field("rows", &self.rows)?;
        state.end()
    }
}

impl<'de> Deserialize<'de> for Pack {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(PackVisitor)
    }
}

struct PackVisitor;

impl<'de> Visitor<'de> for PackVisitor {
    type Value = Pack;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the serve.pack configuration table")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut rows = None;
        while let Some(field) = map.next_key::<String>()? {
            if field == "rows" {
                if rows.is_some() {
                    return Err(serde::de::Error::custom(format!(
                        "duplicate configuration field {ROWS}"
                    )));
                }
                let value = map.next_value::<u64>().map_err(|error| {
                    serde::de::Error::custom(format!("invalid {ROWS}: {error}"))
                })?;
                rows = Some(Rows::new(value).map_err(serde::de::Error::custom)?);
            } else {
                map.next_value::<IgnoredAny>()?;
                return Err(serde::de::Error::custom(format!(
                    "unknown configuration field serve.pack.{field}"
                )));
            }
        }
        Ok(Pack {
            rows: rows.unwrap_or(Rows(DEFAULT_ROWS)),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Rows(u32);

impl Rows {
    fn new(value: u64) -> Result<Self, ConfigError> {
        if value == 0 {
            return Err(ConfigError::ZeroRows);
        }
        let value = u32::try_from(value).map_err(|_| ConfigError::RowsOverflow { value })?;
        Ok(Self(value))
    }

    const fn get(self) -> u32 {
        self.0
    }
}

impl Serialize for Rows {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(self.0)
    }
}

/// Why an effective app-server value was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigError {
    /// Packing zero rows cannot make progress.
    ZeroRows,
    /// The row count exceeded the portable configuration range.
    RowsOverflow {
        /// Exact refused value.
        value: u64,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroRows => formatter.write_str("serve.pack.rows must be positive"),
            Self::RowsOverflow { value } => write!(
                formatter,
                "serve.pack.rows exceeds the maximum {}: {value}",
                u32::MAX
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_explicit_rows_are_runtime_ready_and_round_trip() {
        let builtin = Config::default();
        assert_eq!(builtin.rows(), 40);
        assert_eq!(
            wire::decode::<Config>(b"{}").expect("empty serve config"),
            builtin
        );
        assert_eq!(
            wire::decode::<Config>(br#"{"pack":{}}"#).expect("empty pack"),
            builtin
        );

        let explicit: Config =
            wire::decode(br#"{"pack":{"rows":80}}"#).expect("decode serve config");
        assert_eq!(explicit.rows(), 80);
        let bytes = wire::encode(&explicit).expect("encode serve config");
        assert_eq!(bytes, br#"{"pack":{"rows":80}}"#);
        assert_eq!(
            wire::decode::<Config>(&bytes).expect("round trip"),
            explicit
        );
        let document = toml::to_string(&explicit).expect("encode TOML");
        assert_eq!(
            toml::from_str::<Config>(&document).expect("round-trip TOML"),
            explicit
        );
    }

    #[test]
    fn zero_overflow_and_unknown_rows_name_the_full_path() {
        for (document, path) in [
            (br#"{"pack":40}"#.as_slice(), "serve.pack"),
            (br#"{"pack":{"rows":0}}"#.as_slice(), ROWS),
            (br#"{"pack":{"rows":4294967296}}"#.as_slice(), ROWS),
            (br#"{"pack":{"rows":"40"}}"#.as_slice(), ROWS),
            (br#"{"pack":{"other":40}}"#.as_slice(), "serve.pack.other"),
        ] {
            let error = wire::decode::<Config>(document).expect_err("configuration must refuse");
            assert!(error.to_string().contains(path), "{error}");
        }

        let error = wire::decode::<Config>(br#"{"other":{}}"#)
            .expect_err("unknown serve field must refuse");
        assert!(error.to_string().contains("serve.other"), "{error}");
    }
}
