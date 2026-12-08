use schemars::r#gen::SchemaGenerator;
use schemars::schema::{
    InstanceType, Metadata, ObjectValidation, Schema, SchemaObject, StringValidation,
};
use schemars::JsonSchema;
use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SchemaVersion {
    #[default]
    V1,
}

fn string_schema(description: &str, pattern: &str) -> Schema {
    Schema::Object(SchemaObject {
        instance_type: Some(InstanceType::String.into()),
        metadata: Some(Box::new(Metadata {
            description: Some(description.to_string()),
            ..Default::default()
        })),
        string: Some(Box::new(StringValidation {
            pattern: Some(pattern.to_string()),
            ..Default::default()
        })),
        ..Default::default()
    })
}

pub fn is_valid_identifier(s: &str) -> bool {
    let bytes = s.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 63
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

macro_rules! string_newtype {
    (
        $name:ident,
        schema_name = $sname:literal,
        pattern = $pat:literal,
        desc = $desc:literal,
        validate = $validator:expr
    ) => {
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        pub struct $name(String);

        impl $name {
            pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
                let s = raw.into();
                let validate: fn(&str) -> Result<(), String> = $validator;
                validate(&s)?;
                Ok(Self(s))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl std::borrow::Borrow<str> for $name {
            fn borrow(&self) -> &str {
                &self.0
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Self::parse(String::deserialize(deserializer)?).map_err(de::Error::custom)
            }
        }

        impl JsonSchema for $name {
            fn schema_name() -> String {
                $sname.to_string()
            }

            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                string_schema($desc, $pat)
            }
        }
    };
}

string_newtype!(
    Identifier,
    schema_name = "Identifier",
    pattern = "^[a-z][a-z0-9_-]{0,62}$",
    desc = "Lowercase identifier starting with a letter (letters, digits, hyphens, underscores).",
    validate = |s| {
        is_valid_identifier(s).then_some(()).ok_or_else(|| {
            format!("invalid identifier '{s}': must match ^[a-z][a-z0-9_-]{{0,62}}$")
        })
    }
);

string_newtype!(
    VaultUri,
    schema_name = "VaultUri",
    pattern = "^vault://[a-zA-Z0-9._/-]+$",
    desc = "Encrypted Klyro Vault secret URI (e.g., 'vault://providers/cloudflare_r2').",
    validate = |s| {
        let rest = s
            .strip_prefix("vault://")
            .ok_or_else(|| format!("invalid VaultUri '{s}': must start with 'vault://'"))?;
        (!rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-')))
        .then_some(())
        .ok_or_else(|| format!("invalid VaultUri '{s}'"))
    }
);

string_newtype!(
    DriverUri,
    schema_name = "DriverUri",
    pattern = "^(wasm|grpc|oci)://[a-zA-Z0-9._:@/-]+$",
    desc = "Extension driver URI ('wasm://...', 'grpc://...', or 'oci://...').",
    validate = |s| {
        let rest = s
            .strip_prefix("wasm://")
            .or_else(|| s.strip_prefix("grpc://"))
            .or_else(|| s.strip_prefix("oci://"))
            .ok_or_else(|| {
                format!("invalid DriverUri '{s}': must start with wasm://, grpc://, or oci://")
            })?;
        (!rest.is_empty()
            && rest.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'@' | b'/' | b'-')
            }))
        .then_some(())
        .ok_or_else(|| format!("invalid DriverUri '{s}'"))
    }
);

string_newtype!(
    ProviderRef,
    schema_name = "ProviderRef",
    pattern = "^(local(\\.[a-z0-9_-]+)?|provider\\.[a-z][a-z0-9_-]*)$",
    desc = "Target backend ('local', 'local.<device>', or 'provider.<id>').",
    validate = |s| {
        let valid = s == "local"
            || s.strip_prefix("local.").is_some_and(|d| {
                !d.is_empty()
                    && d.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
            })
            || s.strip_prefix("provider.").is_some_and(is_valid_identifier);
        valid
            .then_some(())
            .ok_or_else(|| format!("invalid ProviderRef '{s}'"))
    }
);

impl ProviderRef {
    pub fn provider_id(&self) -> Option<&str> {
        self.0.strip_prefix("provider.")
    }

    pub fn is_local(&self) -> bool {
        self.0 == "local" || self.0.starts_with("local.")
    }
}

fn validate_prefixed_id(s: &str, prefix: &str, label: &str) -> Result<(), String> {
    s.strip_prefix(prefix)
        .is_some_and(is_valid_identifier)
        .then_some(())
        .ok_or_else(|| format!("invalid {label} '{s}': expected '{prefix}<id>'"))
}

string_newtype!(
    OffloadRef,
    schema_name = "OffloadRef",
    pattern = "^offload\\.[a-z][a-z0-9_-]*$",
    desc = "Reference to an offload route declared in offloads.toml (e.g., 'offload.video_transcode').",
    validate = |s| validate_prefixed_id(s, "offload.", "OffloadRef")
);

impl OffloadRef {
    pub fn offload_id(&self) -> &str {
        self.0.strip_prefix("offload.").expect("validated prefix")
    }
}

string_newtype!(
    NetworkRef,
    schema_name = "NetworkRef",
    pattern = "^sdn\\.[a-z][a-z0-9_-]*$",
    desc = "Reference to a Klyro Linux SDN network (e.g., 'sdn.default').",
    validate = |s| validate_prefixed_id(s, "sdn.", "NetworkRef")
);

string_newtype!(
    Hostname,
    schema_name = "Hostname",
    pattern = "^(\\*\\.)?[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?(\\.[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?)+$",
    desc = "Valid DNS hostname or wildcard domain (e.g., 'stream.example.com', 's3.offload.klyro').",
    validate = |s| {
        let trimmed = s.strip_prefix("*.").unwrap_or(s);
        let mut count = 0usize;
        let all_ok = trimmed.split('.').all(|l| {
            count += 1;
            !l.is_empty()
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
        (count >= 2 && all_ok)
            .then_some(())
            .ok_or_else(|| format!("invalid hostname '{s}'"))
    }
);

string_newtype!(
    MountPath,
    schema_name = "MountPath",
    pattern = "^/.+$",
    desc = "Absolute guest mount path (e.g., '/media').",
    validate = |s| {
        (s.len() >= 2 && s.starts_with('/'))
            .then_some(())
            .ok_or_else(|| format!("invalid mount path '{s}': must start with '/'"))
    }
);

macro_rules! pattern_map {
    ($name:ident, key = $key:ty, pattern = $pat:literal, min = $min:expr, desc = $desc:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
        pub struct $name<T>(BTreeMap<$key, T>);

        impl<T> Default for $name<T> {
            fn default() -> Self {
                Self(BTreeMap::new())
            }
        }

        impl<T> Deref for $name<T> {
            type Target = BTreeMap<$key, T>;
            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }

        impl<T> DerefMut for $name<T> {
            fn deref_mut(&mut self) -> &mut Self::Target {
                &mut self.0
            }
        }

        impl<'de, T: Deserialize<'de>> Deserialize<'de> for $name<T> {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct MapVisitor<T>(PhantomData<T>);

                impl<'de, T: Deserialize<'de>> Visitor<'de> for MapVisitor<T> {
                    type Value = $name<T>;

                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("a validated TOML table")
                    }

                    fn visit_map<M: MapAccess<'de>>(
                        self,
                        mut access: M,
                    ) -> Result<Self::Value, M::Error> {
                        let mut map = BTreeMap::new();
                        while let Some((k, v)) = access.next_entry::<String, T>()? {
                            let key = <$key>::parse(k).map_err(de::Error::custom)?;
                            if map.insert(key.clone(), v).is_some() {
                                return Err(de::Error::custom(format!("duplicate key '{key}'")));
                            }
                        }
                        Ok($name(map))
                    }
                }

                deserializer.deserialize_map(MapVisitor(PhantomData))
            }
        }

        impl<T: JsonSchema> JsonSchema for $name<T> {
            fn schema_name() -> String {
                format!("{}_{}", stringify!($name), T::schema_name())
            }

            fn json_schema(generator: &mut SchemaGenerator) -> Schema {
                let mut pattern_props = schemars::Map::new();
                pattern_props.insert($pat.to_string(), generator.subschema_for::<T>());
                Schema::Object(SchemaObject {
                    instance_type: Some(InstanceType::Object.into()),
                    metadata: $desc.map(|d: &str| {
                        Box::new(Metadata {
                            description: Some(d.to_string()),
                            ..Default::default()
                        })
                    }),
                    object: Some(Box::new(ObjectValidation {
                        min_properties: $min,
                        additional_properties: Some(Box::new(Schema::Bool(false))),
                        pattern_properties: pattern_props,
                        ..Default::default()
                    })),
                    ..Default::default()
                })
            }
        }
    };
}

pattern_map!(
    NamedMap,
    key = Identifier,
    pattern = "^[a-z][a-z0-9_-]{0,62}$",
    min = Some(1),
    desc = None
);

pattern_map!(
    MountMap,
    key = MountPath,
    pattern = "^/.+$",
    min = None,
    desc = Some("Map of guest mount paths (e.g., '/media') to Klyro storage or tiered offload sources.")
);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByteSize {
    raw: String,
    bytes: u64,
}

impl ByteSize {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        let split = s
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .ok_or_else(|| format!("invalid byte size '{s}': missing unit"))?;
        let (num_str, unit) = s.split_at(split);
        if num_str.is_empty() || num_str.starts_with('0') {
            return Err(format!("invalid byte size '{s}': numeric part must be positive"));
        }
        let val: f64 = num_str
            .parse()
            .map_err(|_| format!("invalid byte size '{s}'"))?;
        let mult: f64 = match unit {
            "B" => 1.0,
            "KiB" => 1024.0,
            "MiB" => 1024.0_f64.powi(2),
            "GiB" => 1024.0_f64.powi(3),
            "TiB" => 1024.0_f64.powi(4),
            "PiB" => 1024.0_f64.powi(5),
            "KB" => 1e3,
            "MB" => 1e6,
            "GB" => 1e9,
            "TB" => 1e12,
            "PB" => 1e15,
            _ => return Err(format!("invalid byte size '{s}': unknown unit '{unit}'")),
        };
        let total = val * mult;
        if !total.is_finite() || total <= 0.0 || total > u64::MAX as f64 {
            return Err(format!("invalid byte size '{s}': out of range"));
        }
        Ok(Self {
            raw: s,
            bytes: total.round() as u64,
        })
    }

    pub fn as_bytes(&self) -> u64 {
        self.bytes
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

impl fmt::Display for ByteSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

impl Serialize for ByteSize {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.raw)
    }
}

impl<'de> Deserialize<'de> for ByteSize {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::parse(String::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

impl JsonSchema for ByteSize {
    fn schema_name() -> String {
        "ByteSize".to_string()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        string_schema(
            "Human-readable byte size (e.g., '4MiB', '250GiB', '2TiB').",
            "^[1-9][0-9]*(\\.[0-9]+)?(B|KiB|MiB|GiB|TiB|PiB|KB|MB|GB|TB|PB)$",
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DurationSpec {
    raw: String,
    duration: Duration,
}

impl DurationSpec {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        let split = s
            .find(|c: char| !c.is_ascii_digit())
            .ok_or_else(|| format!("invalid duration '{s}': missing unit (ms, s, m, h, d)"))?;
        let (num_str, unit) = s.split_at(split);
        if num_str.is_empty() || num_str.starts_with('0') {
            return Err(format!("invalid duration '{s}': must be a positive integer"));
        }
        let val: u64 = num_str
            .parse()
            .map_err(|_| format!("invalid duration '{s}'"))?;
        let duration = match unit {
            "ms" => Duration::from_millis(val),
            "s" => Duration::from_secs(val),
            "m" => Duration::from_secs(val.checked_mul(60).ok_or("duration overflow")?),
            "h" => Duration::from_secs(val.checked_mul(3600).ok_or("duration overflow")?),
            "d" => Duration::from_secs(val.checked_mul(86_400).ok_or("duration overflow")?),
            _ => return Err(format!("invalid duration '{s}': unknown unit '{unit}'")),
        };
        Ok(Self { raw: s, duration })
    }

    pub fn as_std_duration(&self) -> Duration {
        self.duration
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

impl fmt::Display for DurationSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

impl Serialize for DurationSpec {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.raw)
    }
}

impl<'de> Deserialize<'de> for DurationSpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::parse(String::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

impl JsonSchema for DurationSpec {
    fn schema_name() -> String {
        "Duration".to_string()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        string_schema(
            "Human-readable duration (e.g., '500ms', '30s', '5m', '6h', '7d').",
            "^[1-9][0-9]*(ms|s|m|h|d)$",
        )
    }
}
