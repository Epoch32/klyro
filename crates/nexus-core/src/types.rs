use schemars::r#gen::SchemaGenerator;
use schemars::schema::{InstanceType, Metadata, ObjectValidation, Schema, SchemaObject, StringValidation};
use schemars::JsonSchema;
use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};
use std::time::Duration;

/// Manifest schema version.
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

/// Validates lowercase Nexus identifiers: `^[a-z][a-z0-9_-]{0,62}$`.
pub fn is_valid_identifier(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 63 {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

/// A validated lowercase identifier (`^[a-z][a-z0-9_-]{0,62}$`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Identifier(String);

impl Identifier {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        if is_valid_identifier(&s) {
            Ok(Self(s))
        } else {
            Err(format!(
                "invalid identifier '{s}': must start with a lowercase letter and contain only [a-z0-9_-] (max 63 chars)"
            ))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Identifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Identifier {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(s).map_err(de::Error::custom)
    }
}

impl JsonSchema for Identifier {
    fn schema_name() -> String {
        "Identifier".to_string()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        string_schema(
            "Lowercase identifier starting with a letter (letters, digits, hyphens, underscores).",
            "^[a-z][a-z0-9_-]{0,62}$",
        )
    }
}

/// A map keyed by validated Nexus [`Identifier`]s, emitting `patternProperties` in JSON Schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NamedMap<T>(BTreeMap<Identifier, T>);

impl<T> Default for NamedMap<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<T> Deref for NamedMap<T> {
    type Target = BTreeMap<Identifier, T>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> DerefMut for NamedMap<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for NamedMap<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NamedMapVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for NamedMapVisitor<T> {
            type Value = NamedMap<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a table keyed by lowercase identifiers")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut access: M) -> Result<Self::Value, M::Error> {
                let mut map = BTreeMap::new();
                while let Some((k, v)) = access.next_entry::<String, T>()? {
                    let id = Identifier::parse(k).map_err(de::Error::custom)?;
                    if map.insert(id.clone(), v).is_some() {
                        return Err(de::Error::custom(format!("duplicate key '{id}'")));
                    }
                }
                Ok(NamedMap(map))
            }
        }

        deserializer.deserialize_map(NamedMapVisitor(PhantomData))
    }
}

impl<T: JsonSchema> JsonSchema for NamedMap<T> {
    fn schema_name() -> String {
        format!("NamedMap_{}", T::schema_name())
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut pattern_props = schemars::Map::new();
        pattern_props.insert(
            "^[a-z][a-z0-9_-]{0,62}$".to_string(),
            generator.subschema_for::<T>(),
        );
        Schema::Object(SchemaObject {
            instance_type: Some(InstanceType::Object.into()),
            object: Some(Box::new(ObjectValidation {
                min_properties: Some(1),
                additional_properties: Some(Box::new(Schema::Bool(false))),
                pattern_properties: pattern_props,
                ..Default::default()
            })),
            ..Default::default()
        })
    }
}

/// Human-readable byte size (e.g., `"4MiB"`, `"250GiB"`, `"2TiB"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByteSize {
    raw: String,
    bytes: u64,
}

impl ByteSize {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        let split_idx = s
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .ok_or_else(|| format!("invalid byte size '{s}': missing unit (e.g., MiB, GiB, TiB)"))?;
        let (num_str, unit) = s.split_at(split_idx);
        if num_str.is_empty() || num_str.starts_with('0') {
            return Err(format!("invalid byte size '{s}': numeric part must be positive"));
        }
        let val: f64 = num_str
            .parse()
            .map_err(|_| format!("invalid byte size '{s}': invalid number"))?;
        if !val.is_finite() || val <= 0.0 {
            return Err(format!("invalid byte size '{s}': must be > 0"));
        }
        let mult: f64 = match unit {
            "B" => 1.0,
            "KiB" => 1024.0,
            "MiB" => 1024.0_f64.powi(2),
            "GiB" => 1024.0_f64.powi(3),
            "TiB" => 1024.0_f64.powi(4),
            "PiB" => 1024.0_f64.powi(5),
            "KB" => 1000.0,
            "MB" => 1000.0_f64.powi(2),
            "GB" => 1000.0_f64.powi(3),
            "TB" => 1000.0_f64.powi(4),
            "PB" => 1000.0_f64.powi(5),
            _ => {
                return Err(format!(
                    "invalid byte size '{s}': unknown unit '{unit}' (use B, KiB, MiB, GiB, TiB, PiB, KB, MB, GB, TB, PB)"
                ));
            }
        };
        let bytes_f = val * mult;
        if bytes_f > u64::MAX as f64 {
            return Err(format!("invalid byte size '{s}': exceeds u64 range"));
        }
        Ok(Self {
            raw: s,
            bytes: bytes_f.round() as u64,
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
        let s = String::deserialize(deserializer)?;
        Self::parse(s).map_err(de::Error::custom)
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

/// Human-readable duration (e.g., `"500ms"`, `"30s"`, `"5m"`, `"6h"`, `"7d"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DurationSpec {
    raw: String,
    duration: Duration,
}

impl DurationSpec {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        let split_idx = s
            .find(|c: char| !c.is_ascii_digit())
            .ok_or_else(|| format!("invalid duration '{s}': missing unit (ms, s, m, h, d)"))?;
        let (num_str, unit) = s.split_at(split_idx);
        if num_str.is_empty() || num_str.starts_with('0') {
            return Err(format!("invalid duration '{s}': value must be a positive integer"));
        }
        let val: u64 = num_str
            .parse()
            .map_err(|_| format!("invalid duration '{s}': invalid integer"))?;
        let duration = match unit {
            "ms" => Duration::from_millis(val),
            "s" => Duration::from_secs(val),
            "m" => Duration::from_secs(val.checked_mul(60).ok_or("duration overflow")?),
            "h" => Duration::from_secs(val.checked_mul(3600).ok_or("duration overflow")?),
            "d" => Duration::from_secs(val.checked_mul(86_400).ok_or("duration overflow")?),
            _ => {
                return Err(format!(
                    "invalid duration '{s}': unknown unit '{unit}' (use ms, s, m, h, d)"
                ));
            }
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
        let s = String::deserialize(deserializer)?;
        Self::parse(s).map_err(de::Error::custom)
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

/// Reference to an encrypted secret inside Nexus Vault (`vault://<path>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VaultUri(String);

impl VaultUri {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        let rest = s
            .strip_prefix("vault://")
            .ok_or_else(|| format!("invalid VaultUri '{s}': must start with 'vault://'"))?;
        if rest.is_empty()
            || !rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
        {
            return Err(format!("invalid VaultUri '{s}': invalid secret path"));
        }
        Ok(Self(s))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for VaultUri {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(s).map_err(de::Error::custom)
    }
}

impl JsonSchema for VaultUri {
    fn schema_name() -> String {
        "VaultUri".to_string()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        string_schema(
            "Reference to a secret stored in the encrypted Nexus Vault (e.g., 'vault://providers/cloudflare_r2').",
            "^vault://[a-zA-Z0-9._/-]+$",
        )
    }
}

/// Reference to a WASM component, gRPC driver socket, or OCI driver (`wasm://...`, `grpc://...`, `oci://...`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DriverUri(String);

impl DriverUri {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        let rest = s
            .strip_prefix("wasm://")
            .or_else(|| s.strip_prefix("grpc://"))
            .or_else(|| s.strip_prefix("oci://"))
            .ok_or_else(|| {
                format!("invalid DriverUri '{s}': must start with 'wasm://', 'grpc://', or 'oci://'")
            })?;
        if rest.is_empty()
            || !rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'@' | b'/' | b'-'))
        {
            return Err(format!("invalid DriverUri '{s}': invalid driver path"));
        }
        Ok(Self(s))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for DriverUri {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(s).map_err(de::Error::custom)
    }
}

impl JsonSchema for DriverUri {
    fn schema_name() -> String {
        "DriverUri".to_string()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        string_schema(
            "Extension driver URI ('wasm://...', 'grpc://...', or 'oci://...').",
            "^(wasm|grpc|oci)://[a-zA-Z0-9._:@/-]+$",
        )
    }
}

/// Reference to a routing target: `local`, `local.<device>`, or `provider.<id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderRef(String);

impl ProviderRef {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        if s == "local" {
            return Ok(Self(s));
        }
        if let Some(dev) = s.strip_prefix("local.") {
            if !dev.is_empty()
                && dev
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
            {
                return Ok(Self(s));
            }
        }
        if let Some(id) = s.strip_prefix("provider.") {
            if is_valid_identifier(id) {
                return Ok(Self(s));
            }
        }
        Err(format!(
            "invalid ProviderRef '{s}': expected 'local', 'local.<device>', or 'provider.<id>'"
        ))
    }

    pub fn provider_id(&self) -> Option<&str> {
        self.0.strip_prefix("provider.")
    }

    pub fn is_local(&self) -> bool {
        self.0 == "local" || self.0.starts_with("local.")
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProviderRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ProviderRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(s).map_err(de::Error::custom)
    }
}

impl JsonSchema for ProviderRef {
    fn schema_name() -> String {
        "ProviderRef".to_string()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        string_schema(
            "Target backend ('local', 'local.<device>', or 'provider.<id>').",
            "^(local(\\.[a-z0-9_-]+)?|provider\\.[a-z][a-z0-9_-]*)$",
        )
    }
}

/// Reference to a declared offload route (`offload.<id>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OffloadRef(String);

impl OffloadRef {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        match s.strip_prefix("offload.") {
            Some(id) if is_valid_identifier(id) => Ok(Self(s)),
            _ => Err(format!("invalid OffloadRef '{s}': expected 'offload.<id>'")),
        }
    }

    pub fn offload_id(&self) -> &str {
        self.0.strip_prefix("offload.").expect("validated prefix")
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for OffloadRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for OffloadRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(s).map_err(de::Error::custom)
    }
}

impl JsonSchema for OffloadRef {
    fn schema_name() -> String {
        "OffloadRef".to_string()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        string_schema(
            "Reference to an offload route declared in offloads.toml (e.g., 'offload.video_transcode').",
            "^offload\\.[a-z][a-z0-9_-]*$",
        )
    }
}

/// Reference to a Nexus SDN network (`sdn.<id>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NetworkRef(String);

impl NetworkRef {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        match s.strip_prefix("sdn.") {
            Some(id) if is_valid_identifier(id) => Ok(Self(s)),
            _ => Err(format!("invalid NetworkRef '{s}': expected 'sdn.<id>'")),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for NetworkRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(s).map_err(de::Error::custom)
    }
}

impl JsonSchema for NetworkRef {
    fn schema_name() -> String {
        "NetworkRef".to_string()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        string_schema(
            "Reference to a Nexus Linux SDN network (e.g., 'sdn.default').",
            "^sdn\\.[a-z][a-z0-9_-]*$",
        )
    }
}

/// Valid DNS hostname or wildcard domain (e.g., `stream.example.com`, `*.example.com`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Hostname(String);

impl Hostname {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        let trimmed = s.strip_prefix("*.").unwrap_or(&s);
        let labels: Vec<&str> = trimmed.split('.').collect();
        if labels.len() < 2 {
            return Err(format!("invalid hostname '{s}': must contain at least one dot"));
        }
        for label in labels {
            if label.is_empty()
                || label.starts_with('-')
                || label.ends_with('-')
                || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return Err(format!("invalid hostname '{s}': invalid label '{label}'"));
            }
        }
        Ok(Self(s))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Hostname {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Hostname {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(s).map_err(de::Error::custom)
    }
}

impl JsonSchema for Hostname {
    fn schema_name() -> String {
        "Hostname".to_string()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        string_schema(
            "Valid DNS hostname or wildcard domain (e.g., 'stream.example.com', 's3.offload.nexus').",
            "^(\\*\\.)?[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?(\\.[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?)+$",
        )
    }
}

/// Validated absolute guest mount path (must start with `/`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct MountPath(String);

impl MountPath {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        if s.len() >= 2 && s.starts_with('/') {
            Ok(Self(s))
        } else {
            Err(format!("invalid mount path '{s}': must be an absolute path starting with '/'"))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for MountPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for MountPath {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(s).map_err(de::Error::custom)
    }
}

impl JsonSchema for MountPath {
    fn schema_name() -> String {
        "MountPath".to_string()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        string_schema("Absolute guest mount path (e.g., '/media').", "^/.+$")
    }
}

/// Map of guest mount paths (`^/.+$`) to mount specifications.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MountMap<T>(BTreeMap<MountPath, T>);

impl<T> Default for MountMap<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<T> Deref for MountMap<T> {
    type Target = BTreeMap<MountPath, T>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for MountMap<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MountMapVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for MountMapVisitor<T> {
            type Value = MountMap<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a table mapping absolute mount paths to mount specs")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut access: M) -> Result<Self::Value, M::Error> {
                let mut map = BTreeMap::new();
                while let Some((k, v)) = access.next_entry::<String, T>()? {
                    let path = MountPath::parse(k).map_err(de::Error::custom)?;
                    if map.insert(path.clone(), v).is_some() {
                        return Err(de::Error::custom(format!("duplicate mount path '{path}'")));
                    }
                }
                Ok(MountMap(map))
            }
        }

        deserializer.deserialize_map(MountMapVisitor(PhantomData))
    }
}

impl<T: JsonSchema> JsonSchema for MountMap<T> {
    fn schema_name() -> String {
        format!("MountMap_{}", T::schema_name())
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut pattern_props = schemars::Map::new();
        pattern_props.insert("^/.+$".to_string(), generator.subschema_for::<T>());
        Schema::Object(SchemaObject {
            instance_type: Some(InstanceType::Object.into()),
            metadata: Some(Box::new(Metadata {
                description: Some(
                    "Map of guest mount paths (e.g., '/media') to Nexus storage or tiered offload sources."
                        .to_string(),
                ),
                ..Default::default()
            })),
            object: Some(Box::new(ObjectValidation {
                additional_properties: Some(Box::new(Schema::Bool(false))),
                pattern_properties: pattern_props,
                ..Default::default()
            })),
            ..Default::default()
        })
    }
}
