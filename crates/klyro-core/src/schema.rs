use crate::error::KlyroError;
use crate::manifest::{OffloadsManifest, ProvidersManifest, WorkloadsManifest};
use schemars::r#gen::SchemaSettings;
use schemars::JsonSchema;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct SchemaBundle {
    pub providers: Value,
    pub offloads: Value,
    pub workloads: Value,
}

/// `schemars` omits `additionalProperties: false` on flattened internally-tagged enum variants;
/// restore it so Taplo / VS Code flags typos just like `#[serde(deny_unknown_fields)]` does.
fn enforce_strict_enum_variants(val: &mut Value) {
    match val {
        Value::Object(map) => {
            if let Some(Value::Array(variants)) = map.get_mut("oneOf") {
                for vobj in variants.iter_mut().filter_map(Value::as_object_mut) {
                    if vobj.get("type").and_then(Value::as_str) == Some("object")
                        && vobj.contains_key("properties")
                    {
                        vobj.entry("additionalProperties").or_insert(Value::Bool(false));
                    }
                }
            }
            map.values_mut().for_each(enforce_strict_enum_variants);
        }
        Value::Array(arr) => arr.iter_mut().for_each(enforce_strict_enum_variants),
        _ => {}
    }
}

fn generate_draft07<T: JsonSchema>(id: &str, title: &str) -> Result<Value, KlyroError> {
    let mut root = SchemaSettings::draft07()
        .into_generator()
        .into_root_schema_for::<T>();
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

pub fn generate_core_schemas() -> Result<SchemaBundle, KlyroError> {
    Ok(SchemaBundle {
        providers: generate_draft07::<ProvidersManifest>(
            "https://schemas.klyro.dev/v1/providers.schema.json",
            "Klyro Providers Manifest (providers.toml)",
        )?,
        offloads: generate_draft07::<OffloadsManifest>(
            "https://schemas.klyro.dev/v1/offloads.schema.json",
            "Klyro Offloads Manifest (offloads.toml)",
        )?,
        workloads: generate_draft07::<WorkloadsManifest>(
            "https://schemas.klyro.dev/v1/workloads.schema.json",
            "Klyro Workloads Manifest (workloads/*.toml)",
        )?,
    })
}

pub fn merge_plugin_config_schemas(
    providers_schema: &mut Value,
    plugin_schemas: &BTreeMap<String, Value>,
) {
    if plugin_schemas.is_empty() {
        return;
    }

    let mut any_of: Vec<Value> = plugin_schemas
        .iter()
        .map(|(name, schema)| {
            let mut tagged = schema.clone();
            if let Some(obj) = tagged.as_object_mut() {
                obj.entry("title")
                    .or_insert_with(|| Value::String(format!("Plugin Config ({name})")));
            }
            tagged
        })
        .collect();
    any_of.push(json!({ "type": "object", "additionalProperties": true }));
    let composite = json!({ "anyOf": any_of });

    let Some(variants) = providers_schema
        .pointer_mut("/definitions/Provider/oneOf")
        .and_then(Value::as_array_mut)
    else {
        return;
    };

    for variant in variants {
        let extensible = variant
            .pointer("/properties/kind/enum")
            .and_then(Value::as_array)
            .is_some_and(|e| e.iter().any(|v| v == "provisioner" || v == "serverless"));
        if extensible {
            if let Some(props) = variant.get_mut("properties").and_then(Value::as_object_mut) {
                props.insert("config".to_string(), composite.clone());
            }
        }
    }
}

pub fn load_plugin_schemas_dir(dir: &Path) -> Result<BTreeMap<String, Value>, KlyroError> {
    let mut out = BTreeMap::new();
    if !dir.exists() {
        return Ok(out);
    }
    let io_err = |path: &Path| {
        let path = path.to_path_buf();
        move |source| KlyroError::Io { path, source }
    };
    for entry in fs::read_dir(dir).map_err(io_err(dir))? {
        let path = entry.map_err(io_err(dir))?.path();
        let Some(name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".schema.json"))
        else {
            continue;
        };
        if path.is_file() {
            let raw = fs::read_to_string(&path).map_err(io_err(&path))?;
            out.insert(name.to_string(), serde_json::from_str(&raw)?);
        }
    }
    Ok(out)
}

pub fn write_schema_bundle(bundle: &SchemaBundle, out_dir: &Path) -> Result<Vec<String>, KlyroError> {
    fs::create_dir_all(out_dir).map_err(|source| KlyroError::Io {
        path: out_dir.to_path_buf(),
        source,
    })?;

    let files = [
        ("providers.schema.json", &bundle.providers),
        ("offloads.schema.json", &bundle.offloads),
        ("workloads.schema.json", &bundle.workloads),
    ];

    files
        .into_iter()
        .map(|(name, value)| {
            let dest = out_dir.join(name);
            let mut pretty = serde_json::to_string_pretty(value)?;
            pretty.push('\n');
            fs::write(&dest, pretty).map_err(|source| KlyroError::Io {
                path: dest.clone(),
                source,
            })?;
            Ok(dest.display().to_string())
        })
        .collect()
}
