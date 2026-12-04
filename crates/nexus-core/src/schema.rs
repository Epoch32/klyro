use crate::error::NexusError;
use crate::manifest::{OffloadsManifest, ProvidersManifest, WorkloadsManifest};
use schemars::r#gen::SchemaSettings;
use schemars::schema::RootSchema;
use schemars::JsonSchema;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Bundle of generated Draft-07 JSON Schemas ready for Taplo / VS Code consumption.
#[derive(Debug, Clone)]
pub struct SchemaBundle {
    pub providers: Value,
    pub offloads: Value,
    pub workloads: Value,
}

/// Ensures internally-tagged `oneOf` enum object variants emit `additionalProperties: false`
/// so Taplo / VS Code flags misspelled keys just like `#[serde(deny_unknown_fields)]` does at runtime.
fn enforce_strict_enum_variants(val: &mut Value) {
    match val {
        Value::Object(map) => {
            if let Some(Value::Array(variants)) = map.get_mut("oneOf") {
                for variant in variants.iter_mut() {
                    if let Some(vobj) = variant.as_object_mut() {
                        if vobj.get("type").and_then(Value::as_str) == Some("object")
                            && vobj.contains_key("properties")
                            && !vobj.contains_key("additionalProperties")
                        {
                            vobj.insert("additionalProperties".to_string(), Value::Bool(false));
                        }
                    }
                }
            }
            for v in map.values_mut() {
                enforce_strict_enum_variants(v);
            }
        }
        Value::Array(arr) => {
            for v in arr.iter_mut() {
                enforce_strict_enum_variants(v);
            }
        }
        _ => {}
    }
}

fn generate_draft07<T: JsonSchema>(id: &str, title: &str) -> Result<Value, NexusError> {
    let settings = SchemaSettings::draft07();
    let generator = settings.into_generator();
    let mut root: RootSchema = generator.into_root_schema_for::<T>();
    root.schema.metadata().title = Some(title.to_string());
    root.schema.metadata().id = Some(id.to_string());
    let mut val = serde_json::to_value(root)?;
    if let Some(obj) = val.as_object_mut() {
        obj.insert(
            "$schema".to_string(),
            Value::String("http://json-schema.org/draft-07/schema#".to_string()),
        );
    }
    enforce_strict_enum_variants(&mut val);
    Ok(val)
}

/// Generates core Draft-07 JSON Schemas directly from the Rust manifest types.
pub fn generate_core_schemas() -> Result<SchemaBundle, NexusError> {
    Ok(SchemaBundle {
        providers: generate_draft07::<ProvidersManifest>(
            "https://schemas.nexus.dev/v1/providers.schema.json",
            "Nexus Providers Manifest (providers.toml)",
        )?,
        offloads: generate_draft07::<OffloadsManifest>(
            "https://schemas.nexus.dev/v1/offloads.schema.json",
            "Nexus Offloads Manifest (offloads.toml)",
        )?,
        workloads: generate_draft07::<WorkloadsManifest>(
            "https://schemas.nexus.dev/v1/workloads.schema.json",
            "Nexus Workloads Manifest (workloads/*.toml)",
        )?,
    })
}

/// Merges installed plugin `config` JSON Schemas (from `plugin-meta::config-schema`) into
/// `providers.schema.json` so editors autocomplete plugin-specific `[provider.<id>.config]` fields.
pub fn merge_plugin_config_schemas(
    providers_schema: &mut Value,
    plugin_schemas: &BTreeMap<String, Value>,
) {
    if plugin_schemas.is_empty() {
        return;
    }

    let mut any_of = Vec::new();
    for (plugin_name, schema) in plugin_schemas {
        let mut tagged = schema.clone();
        if let Some(obj) = tagged.as_object_mut() {
            obj.entry("title".to_string())
                .or_insert_with(|| Value::String(format!("Plugin Config ({plugin_name})")));
        }
        any_of.push(tagged);
    }
    // Always keep a permissive fallback object so unregistered drivers still parse.
    let mut fallback = Map::new();
    fallback.insert("type".to_string(), Value::String("object".to_string()));
    fallback.insert("additionalProperties".to_string(), Value::Bool(true));
    any_of.push(Value::Object(fallback));

    let composite = Value::Object({
        let mut m = Map::new();
        m.insert("anyOf".to_string(), Value::Array(any_of));
        m
    });

    if let Some(variants) = providers_schema
        .get_mut("definitions")
        .and_then(|d| d.get_mut("Provider"))
        .and_then(|p| p.get_mut("oneOf"))
        .and_then(Value::as_array_mut)
    {
        for variant in variants {
            let is_extensible = variant
                .get("properties")
                .and_then(|p| p.get("kind"))
                .and_then(|k| k.get("enum"))
                .and_then(Value::as_array)
                .is_some_and(|vals| {
                    vals.iter()
                        .any(|v| v == "provisioner" || v == "serverless")
                });
            if is_extensible {
                if let Some(props) = variant
                    .get_mut("properties")
                    .and_then(Value::as_object_mut)
                {
                    props.insert("config".to_string(), composite.clone());
                }
            }
        }
    }
}

/// Loads all `*.schema.json` plugin config schemas from a directory (e.g. `.nexus/plugins/`).
pub fn load_plugin_schemas_dir(dir: &Path) -> Result<BTreeMap<String, Value>, NexusError> {
    let mut out = BTreeMap::new();
    if !dir.exists() {
        return Ok(out);
    }
    for entry in fs::read_dir(dir).map_err(|source| NexusError::Io {
        path: dir.to_path_buf(),
        source,
    })? {
        let entry = entry.map_err(|source| NexusError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".schema.json"))
        {
            let raw = fs::read_to_string(&path).map_err(|source| NexusError::Io {
                path: path.clone(),
                source,
            })?;
            let parsed: Value = serde_json::from_str(&raw)?;
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("plugin")
                .trim_end_matches(".schema.json")
                .to_string();
            out.insert(name, parsed);
        }
    }
    Ok(out)
}

/// Writes the schema bundle to disk as pretty-printed JSON files.
pub fn write_schema_bundle(bundle: &SchemaBundle, out_dir: &Path) -> Result<Vec<String>, NexusError> {
    fs::create_dir_all(out_dir).map_err(|source| NexusError::Io {
        path: out_dir.to_path_buf(),
        source,
    })?;

    let files = [
        ("providers.schema.json", &bundle.providers),
        ("offloads.schema.json", &bundle.offloads),
        ("workloads.schema.json", &bundle.workloads),
    ];

    let mut written = Vec::new();
    for (filename, value) in files {
        let dest = out_dir.join(filename);
        let mut pretty = serde_json::to_string_pretty(value)?;
        pretty.push('\n');
        fs::write(&dest, pretty).map_err(|source| NexusError::Io {
            path: dest.clone(),
            source,
        })?;
        written.push(dest.display().to_string());
    }
    Ok(written)
}
