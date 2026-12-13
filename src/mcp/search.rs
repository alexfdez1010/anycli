use std::collections::HashMap;

use serde_json::Value;

use crate::search::engine::{BM25FInvertedIndex, FieldSpec, IndexDocument};
use crate::types::mcp::{CachedTool, ToolCatalogIndex, ToolSearchHit};

fn extract_params_text(input_schema: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(props) = input_schema.get("properties").and_then(Value::as_object) {
        for (prop_name, prop_schema) in props {
            parts.push(prop_name.clone());
            if let Some(desc) = prop_schema.get("description").and_then(Value::as_str) {
                if !desc.trim().is_empty() {
                    parts.push(desc.trim().to_string());
                }
            }
        }
    }
    parts.join(" ")
}

fn extract_required_params(input_schema: &Value) -> Vec<String> {
    input_schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

pub fn search_tools(
    index: &ToolCatalogIndex,
    query: &str,
    server_filter: Option<&str>,
    limit: usize,
) -> Vec<ToolSearchHit> {
    if limit == 0 || query.trim().is_empty() {
        return Vec::new();
    }

    let mut docs = Vec::new();
    let mut meta_by_ref: HashMap<String, (&str, &CachedTool)> = HashMap::new();

    for (server_name, snapshot) in &index.servers {
        if let Some(filter) = server_filter {
            if server_name != filter {
                continue;
            }
        }

        for tool in &snapshot.tools {
            let tool_ref = format!("{server_name}/{}", tool.name);
            let description = tool.description.as_deref().unwrap_or("").to_string();
            let params_text = extract_params_text(&tool.input_schema);

            docs.push(IndexDocument {
                id: tool_ref.clone(),
                primary_name: tool_ref.clone(),
                fields: vec![
                    tool.name.clone(),
                    server_name.clone(),
                    description,
                    params_text,
                ],
            });
            meta_by_ref.insert(tool_ref, (server_name.as_str(), tool));
        }
    }

    if docs.is_empty() {
        return Vec::new();
    }

    let field_specs = vec![
        FieldSpec {
            name: "tool_name".to_string(),
            weight: 6.0,
            b: 0.5,
        },
        FieldSpec {
            name: "server_name".to_string(),
            weight: 3.0,
            b: 0.4,
        },
        FieldSpec {
            name: "description".to_string(),
            weight: 2.5,
            b: 0.6,
        },
        FieldSpec {
            name: "params".to_string(),
            weight: 1.8,
            b: 0.6,
        },
    ];

    let bm25 = BM25FInvertedIndex::build(field_specs, &docs);
    let hits = bm25.search(query, limit);

    hits.into_iter()
        .filter_map(|hit| {
            let (server_name, tool) = meta_by_ref.get(&hit.id)?;
            Some(ToolSearchHit {
                tool_ref: hit.id,
                server: (*server_name).to_string(),
                tool: tool.name.clone(),
                description: tool.description.clone().unwrap_or_default(),
                required_params: extract_required_params(&tool.input_schema),
                score: hit.score,
            })
        })
        .collect()
}
