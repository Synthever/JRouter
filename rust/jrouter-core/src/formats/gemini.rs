use crate::capabilities::is_gemini4_model;
use crate::concerns::json::{js_truthy, safe_parse_json};
use crate::entropy::RequestEntropy;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

static CONSTANTS_JSON: &str = include_str!("../../data/constants.json");

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", default)]
pub(crate) struct ThinkingSignatures {
    pub default_thinking_ag_signature: String,
    pub default_thinking_gemini_cli_signature: String,
    pub default_thinking_vertex_signature: String,
}

static THINKING_SIGNATURES: OnceLock<ThinkingSignatures> = OnceLock::new();

pub(crate) fn thinking_signatures() -> &'static ThinkingSignatures {
    THINKING_SIGNATURES.get_or_init(|| serde_json::from_str(CONSTANTS_JSON).unwrap_or_default())
}

pub const UNSUPPORTED_SCHEMA_CONSTRAINTS: &[&str] = &[
    // Basic constraints (not supported by Gemini API)
    "minLength",
    "maxLength",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "minItems",
    "maxItems",
    "format",
    "multipleOf",
    // Array keywords the Gemini schema proto has no field for
    "uniqueItems",
    "contains",
    // 2020-12 keywords with no Gemini equivalent
    "unevaluatedProperties",
    "unevaluatedItems",
    "contentSchema",
    // Tuple-array keywords; converted to items first, leftovers stripped
    "prefixItems",
    "additionalItems",
    // Claude rejects these in VALIDATED mode
    "default",
    "examples",
    // JSON Schema meta keywords
    "$schema",
    "$defs",
    "definitions",
    "const",
    "$ref",
    "$comment",
    // Annotation keywords (rejected by Gemini/Antigravity)
    "deprecated",
    "readOnly",
    "writeOnly",
    // Object validation keywords (not supported)
    "additionalProperties",
    "propertyNames",
    "patternProperties",
    "enumDescriptions",
    // Complex schema keywords (handled by flattenAnyOfOneOf/mergeAllOf)
    "anyOf",
    "oneOf",
    "allOf",
    "not",
    // Dependency keywords (not supported)
    "dependencies",
    "dependentSchemas",
    "dependentRequired",
    // Other unsupported keywords
    "title",
    "optional",
    "if",
    "then",
    "else",
    "contentMediaType",
    "contentEncoding",
    // UI/Styling properties (from Cursor tools - NOT JSON Schema standard)
    "cornerRadius",
    "fillColor",
    "fontFamily",
    "fontSize",
    "fontWeight",
    "gap",
    "padding",
    "strokeColor",
    "strokeThickness",
    "textColor",
    // Non-standard annotation/error keywords used by some MCP tool schemas (#4283)
    "errorMessage",
    "errorMessages",
    "x-errorMessage",
    "x-errorMessages",
    "markdownDescription",
    "x-intellij-html-description",
    "x-taplo-info",
    "x-taplo",
    "doNotSuggest",
    "suggestSortText",
    "minProperties",
    "maxProperties",
];

pub fn default_safety_settings() -> Value {
    json!([
        { "category": "HARM_CATEGORY_HATE_SPEECH", "threshold": "OFF" },
        { "category": "HARM_CATEGORY_DANGEROUS_CONTENT", "threshold": "OFF" },
        { "category": "HARM_CATEGORY_SEXUALLY_EXPLICIT", "threshold": "OFF" },
        { "category": "HARM_CATEGORY_HARASSMENT", "threshold": "OFF" },
        { "category": "HARM_CATEGORY_CIVIC_INTEGRITY", "threshold": "OFF" }
    ])
}

fn parse_data_url_parts(url: &str) -> Option<(&str, &str)> {
    if !url.starts_with("data:") {
        return None;
    }
    let comma_idx = url.find(',')?;
    let mime_part = url.get(5..comma_idx)?;
    let data = url.get(comma_idx + 1..)?;
    let mime_type = mime_part.split(';').next().unwrap_or("");
    Some((mime_type, data))
}

/// Port of `convertOpenAIContentToParts` (`open-sse/translator/formats/gemini.js`).
pub fn convert_openai_content_to_parts(content: &Value) -> Vec<Value> {
    let mut parts = Vec::new();

    if let Some(s) = content.as_str() {
        parts.push(json!({ "text": s }));
        return parts;
    }

    let Some(items) = content.as_array() else {
        return parts;
    };

    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let b_type = obj.get("type").and_then(Value::as_str);
        match b_type {
            Some("text") => {
                if let Some(t) = obj.get("text") {
                    parts.push(json!({ "text": t }));
                } else {
                    parts.push(json!({}));
                }
            }
            Some("image_url") => {
                if let Some(url) = obj
                    .get("image_url")
                    .and_then(|iu| iu.get("url"))
                    .and_then(Value::as_str)
                {
                    if let Some((mime_type, data)) = parse_data_url_parts(url) {
                        parts.push(json!({
                            "inlineData": { "mime_type": mime_type, "data": data }
                        }));
                    } else if url.starts_with("http://") || url.starts_with("https://") {
                        parts.push(json!({
                            "fileData": { "fileUri": url, "mimeType": "image/*" }
                        }));
                    }
                }
            }
            Some("input_audio") => {
                if let Some(ia) = obj.get("input_audio").and_then(Value::as_object)
                    && let Some(data) = ia.get("data")
                    && js_truthy(data)
                {
                    let format = ia
                        .get("format")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("wav");
                    let mime_type = if format == "mp3" {
                        "audio/mpeg".to_string()
                    } else {
                        format!("audio/{format}")
                    };
                    parts.push(json!({
                        "inlineData": { "mime_type": mime_type, "data": data }
                    }));
                }
            }
            Some("audio_url") => {
                if let Some(url) = obj
                    .get("audio_url")
                    .and_then(|au| au.get("url"))
                    .and_then(Value::as_str)
                    && let Some((mime_type, data)) = parse_data_url_parts(url)
                {
                    parts.push(json!({
                        "inlineData": { "mime_type": mime_type, "data": data }
                    }));
                }
            }
            Some("file") => {
                if let Some(url) = obj
                    .get("file")
                    .and_then(|f| f.get("file_data"))
                    .and_then(Value::as_str)
                    && let Some((mime_type, data)) = parse_data_url_parts(url)
                {
                    parts.push(json!({
                        "inlineData": { "mime_type": mime_type, "data": data }
                    }));
                }
            }
            _ => {}
        }
    }

    parts
}

/// Port of `extractTextContent` (`open-sse/translator/formats/gemini.js`).
pub fn extract_text_content(content: &Value, separator: &str) -> String {
    if let Some(s) = content.as_str() {
        return s.to_string();
    }
    if let Some(arr) = content.as_array() {
        return arr
            .iter()
            .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
            .map(|c| c.get("text").and_then(Value::as_str).unwrap_or(""))
            .collect::<Vec<_>>()
            .join(separator);
    }
    String::new()
}

pub fn try_parse_json(input: &Value) -> Value {
    safe_parse_json(input, Value::Null)
}

pub fn generate_request_id(entropy: &mut RequestEntropy) -> String {
    format!("agent-{}", entropy.next_uuid())
}

pub fn generate_session_id(entropy: &mut RequestEntropy) -> String {
    format!("{}{}", entropy.next_uuid(), entropy.now_millis())
}

pub fn generate_project_id(entropy: &mut RequestEntropy) -> String {
    const ADJECTIVES: [&str; 5] = ["useful", "bright", "swift", "calm", "bold"];
    const NOUNS: [&str; 5] = ["fuze", "wave", "spark", "flow", "core"];
    let hex = entropy.next_random_hex(4);
    let b0 = u8::from_str_radix(hex.get(0..2).unwrap_or("00"), 16).unwrap_or(0) as usize;
    let b1 = u8::from_str_radix(hex.get(2..4).unwrap_or("00"), 16).unwrap_or(0) as usize;
    let adj = ADJECTIVES[b0 % ADJECTIVES.len()];
    let noun = NOUNS[b1 % NOUNS.len()];
    let short_uuid: String = entropy.next_uuid().chars().take(5).collect();
    format!("{adj}-{noun}-{short_uuid}")
}

fn for_each_child_mut<F>(val: &mut Value, mut f: F)
where
    F: FnMut(&mut Value),
{
    match val {
        Value::Object(map) => {
            for child in map.values_mut() {
                if child.is_object() || child.is_array() {
                    f(child);
                }
            }
        }
        Value::Array(arr) => {
            for child in arr.iter_mut() {
                if child.is_object() || child.is_array() {
                    f(child);
                }
            }
        }
        _ => {}
    }
}

fn convert_const_to_enum(val: &mut Value) {
    if let Value::Object(map) = val
        && let Some(const_val) = map.get("const").cloned()
        && !map.get("enum").is_some_and(js_truthy)
    {
        map.insert("enum".to_string(), Value::Array(vec![const_val]));
        map.remove("const");
    }
    for_each_child_mut(val, convert_const_to_enum);
}

fn js_value_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_string(),
        Value::Array(arr) => arr
            .iter()
            .map(js_value_to_string)
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn convert_enum_values_to_strings(val: &mut Value) {
    if let Value::Object(map) = val
        && let Some(enum_arr) = map.get("enum").and_then(Value::as_array)
    {
        let converted: Vec<Value> = enum_arr
            .iter()
            .map(|v| Value::String(js_value_to_string(v)))
            .collect();
        map.insert("enum".to_string(), Value::Array(converted));
        if !map.get("type").is_some_and(js_truthy) {
            map.insert("type".to_string(), Value::String("string".to_string()));
        }
    }
    for_each_child_mut(val, convert_enum_values_to_strings);
}

fn merge_all_of(val: &mut Value) {
    if let Value::Object(map) = val
        && let Some(all_of) = map.get("allOf").and_then(Value::as_array).cloned()
    {
        let mut merged_props: Option<Map<String, Value>> = None;
        let mut merged_req: Option<Vec<Value>> = None;

        for item in &all_of {
            if let Some(props) = item.get("properties").and_then(Value::as_object) {
                let target = merged_props.get_or_insert_with(Map::new);
                for (k, v) in props {
                    target.insert(k.clone(), v.clone());
                }
            }
            if let Some(reqs) = item.get("required").and_then(Value::as_array) {
                let target = merged_req.get_or_insert_with(Vec::new);
                for req in reqs {
                    if !target.contains(req) {
                        target.push(req.clone());
                    }
                }
            }
        }

        map.remove("allOf");
        if let Some(mp) = merged_props {
            let mut combined = map
                .get("properties")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            for (k, v) in mp {
                combined.insert(k, v);
            }
            map.insert("properties".to_string(), Value::Object(combined));
        }
        if let Some(mr) = merged_req {
            let mut combined = map
                .get("required")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            combined.extend(mr);
            map.insert("required".to_string(), Value::Array(combined));
        }
    }
    for_each_child_mut(val, merge_all_of);
}

fn convert_prefix_items(val: &mut Value) {
    if let Value::Object(map) = val
        && let Some(prefix_items) = map.get("prefixItems").and_then(Value::as_array)
        && !prefix_items.is_empty()
    {
        let variants: Vec<Value> = prefix_items
            .iter()
            .filter(|s| js_truthy(s) && s.get("type").and_then(Value::as_str) != Some("null"))
            .cloned()
            .collect();
        if !map.get("items").is_some_and(js_truthy) {
            if variants.len() == 1 {
                map.insert("items".to_string(), variants[0].clone());
            } else if variants.len() > 1 {
                map.insert("items".to_string(), json!({ "anyOf": variants }));
            }
        }
        map.remove("prefixItems");
    }
    for_each_child_mut(val, convert_prefix_items);
}

fn select_best(items: &[&Value]) -> usize {
    let mut best_idx = 0usize;
    let mut best_score = -1i32;

    for (i, item) in items.iter().enumerate() {
        let mut score = 0i32;
        let t = item.get("type").and_then(Value::as_str);
        if t == Some("object") || item.get("properties").is_some_and(js_truthy) {
            score = 3;
        } else if t == Some("array") || item.get("items").is_some_and(js_truthy) {
            score = 2;
        } else if t.is_some_and(|s| !s.is_empty() && s != "null") {
            score = 1;
        }

        if score > best_score {
            best_score = score;
            best_idx = i;
        }
    }

    best_idx
}

fn flatten_combinator_key(map: &mut Map<String, Value>, key: &str) {
    let Some(arr) = map.get(key).and_then(Value::as_array) else {
        return;
    };
    if arr.is_empty() {
        return;
    }
    let non_null: Vec<&Value> = arr
        .iter()
        .filter(|s| js_truthy(s) && s.get("type").and_then(Value::as_str) != Some("null"))
        .collect();
    if non_null.is_empty() {
        return;
    }
    let best_idx = select_best(&non_null);
    let selected = non_null[best_idx].clone();
    map.remove(key);
    if let Value::Object(sel_map) = selected {
        for (k, v) in sel_map {
            map.insert(k, v);
        }
    }
}

fn flatten_any_of_one_of(val: &mut Value) {
    if let Value::Object(map) = val {
        flatten_combinator_key(map, "anyOf");
        flatten_combinator_key(map, "oneOf");
    }
    for_each_child_mut(val, flatten_any_of_one_of);
}

fn flatten_type_arrays(val: &mut Value) {
    if let Value::Object(map) = val
        && let Some(types) = map.get("type").and_then(Value::as_array)
    {
        let chosen = types
            .iter()
            .find(|t| t.as_str() != Some("null"))
            .cloned()
            .unwrap_or_else(|| Value::String("string".to_string()));
        map.insert("type".to_string(), chosen);
    }
    for_each_child_mut(val, flatten_type_arrays);
}

fn ensure_object_type(val: &mut Value) {
    if let Value::Object(map) = val {
        if map.get("properties").is_some_and(js_truthy) && !map.get("type").is_some_and(js_truthy) {
            map.insert("type".to_string(), Value::String("object".to_string()));
        }
        for (key, v) in map.iter_mut() {
            if !(v.is_object() || v.is_array()) {
                continue;
            }
            if key == "properties"
                && let Value::Object(props) = v
            {
                for sub in props.values_mut() {
                    if sub.is_object() || sub.is_array() {
                        ensure_object_type(sub);
                    }
                }
            } else {
                ensure_object_type(v);
            }
        }
    } else if let Value::Array(arr) = val {
        for item in arr.iter_mut() {
            if item.is_object() || item.is_array() {
                ensure_object_type(item);
            }
        }
    }
}

fn ensure_array_items(val: &mut Value) {
    if let Value::Object(map) = val
        && map.get("type").and_then(Value::as_str) == Some("array")
        && !map.get("items").is_some_and(js_truthy)
    {
        map.insert("items".to_string(), json!({ "type": "string" }));
    }
    for_each_child_mut(val, ensure_array_items);
}

fn is_unsupported_keyword(key: &str) -> bool {
    key.starts_with("x-") || UNSUPPORTED_SCHEMA_CONSTRAINTS.contains(&key)
}

fn remove_unsupported_keywords(val: &mut Value) {
    match val {
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                if item.is_object() || item.is_array() {
                    remove_unsupported_keywords(item);
                }
            }
        }
        Value::Object(map) => {
            map.retain(|k, _| !is_unsupported_keyword(k));
            for v in map.values_mut() {
                if v.is_object() || v.is_array() {
                    remove_unsupported_keywords(v);
                }
            }
        }
        _ => {}
    }
}

fn cleanup_required(val: &mut Value) {
    if let Value::Object(map) = val
        && let Some(req_arr) = map.get("required").and_then(Value::as_array)
        && let Some(props) = map.get("properties").and_then(Value::as_object)
    {
        let valid_required: Vec<Value> = req_arr
            .iter()
            .filter(|field| {
                let key = match field {
                    Value::String(s) => s.clone(),
                    other => js_value_to_string(other),
                };
                props.contains_key(&key)
            })
            .cloned()
            .collect();
        if valid_required.is_empty() {
            map.remove("required");
        } else {
            map.insert("required".to_string(), Value::Array(valid_required));
        }
    }
    for_each_child_mut(val, cleanup_required);
}

fn reason_placeholder_properties() -> Map<String, Value> {
    let mut props = Map::new();
    props.insert(
        "reason".to_string(),
        json!({
            "type": "string",
            "description": "Brief explanation of why you are calling this tool"
        }),
    );
    props
}

fn add_placeholders(val: &mut Value) {
    if let Value::Object(map) = val {
        if map.is_empty() {
            map.insert("type".to_string(), Value::String("object".to_string()));
            map.insert(
                "properties".to_string(),
                Value::Object(reason_placeholder_properties()),
            );
            map.insert(
                "required".to_string(),
                Value::Array(vec![Value::String("reason".to_string())]),
            );
            return;
        }

        if map.get("type").and_then(Value::as_str) == Some("object") {
            let empty_props = !map
                .get("properties")
                .and_then(Value::as_object)
                .is_some_and(|p| !p.is_empty());
            if empty_props {
                map.insert(
                    "properties".to_string(),
                    Value::Object(reason_placeholder_properties()),
                );
                map.insert(
                    "required".to_string(),
                    Value::Array(vec![Value::String("reason".to_string())]),
                );
            }
        }
    }
    for_each_child_mut(val, add_placeholders);
}

/// Port of `cleanJSONSchemaForAntigravity` (`open-sse/translator/formats/gemini.js`).
/// Non-object / null inputs pass through unchanged without panicking.
pub fn clean_json_schema_for_antigravity(schema: &mut Value) {
    if !schema.is_object() {
        return;
    }

    // Phase 1: Convert and prepare
    convert_const_to_enum(schema);
    convert_enum_values_to_strings(schema);

    // Phase 2: Flatten complex structures
    merge_all_of(schema);
    convert_prefix_items(schema);
    flatten_any_of_one_of(schema);
    flatten_type_arrays(schema);

    // Phase 2.5: Infer missing type=object when properties exist & array items fallback
    ensure_object_type(schema);
    ensure_array_items(schema);

    // Phase 3: Remove all unsupported keywords at ALL levels
    remove_unsupported_keywords(schema);

    // Phase 4: Cleanup required fields recursively
    cleanup_required(schema);

    // Phase 5: Add placeholder for empty object schemas
    add_placeholders(schema);
}

/// Port of `sanitizeFunctionResponsePayload` (`open-sse/translator/formats/gemini.js`).
pub fn sanitize_function_response_payload(value: &Value) -> Value {
    match value {
        Value::Array(arr) => {
            Value::Array(arr.iter().map(sanitize_function_response_payload).collect())
        }
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                let renamed = if k == "$ref" { "_ref" } else { k.as_str() };
                out.insert(renamed.to_string(), sanitize_function_response_payload(v));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn sanitize_function_response_part(part: &Value) -> Value {
    let Some(response) = part
        .get("functionResponse")
        .and_then(|fr| fr.get("response"))
        .filter(|r| r.is_object())
    else {
        return part.clone();
    };
    let mut cloned = part.clone();
    if let Some(fr_obj) = cloned
        .get_mut("functionResponse")
        .and_then(Value::as_object_mut)
    {
        fr_obj.insert(
            "response".to_string(),
            sanitize_function_response_payload(response),
        );
    }
    cloned
}

fn move_function_responses_last(parts: Vec<Value>) -> Vec<Value> {
    let has_fr = parts
        .iter()
        .any(|p| p.get("functionResponse").is_some_and(js_truthy));
    if !has_fr {
        return parts;
    }
    let mut non_fr = Vec::with_capacity(parts.len());
    let mut fr = Vec::new();
    for p in parts {
        if p.get("functionResponse").is_some_and(js_truthy) {
            fr.push(p);
        } else {
            non_fr.push(p);
        }
    }
    non_fr.extend(fr);
    non_fr
}

/// Port of `normalizeGeminiContents` (`open-sse/translator/formats/gemini.js`).
pub fn normalize_gemini_contents(contents: &[Value], model: Option<&str>) -> Vec<Value> {
    let fr_last = model.is_some_and(is_gemini4_model);
    let mut out: Vec<Value> = Vec::new();

    for c in contents {
        let Some(role) = c
            .get("role")
            .and_then(Value::as_str)
            .filter(|r| !r.is_empty())
        else {
            continue;
        };
        let Some(raw_parts) = c.get("parts").and_then(Value::as_array) else {
            continue;
        };
        let parts: Vec<Value> = raw_parts
            .iter()
            .filter(|p| p.as_object().is_some_and(|m| !m.is_empty()))
            .map(sanitize_function_response_part)
            .collect();
        if parts.is_empty() {
            continue;
        }

        let same_role = out
            .last()
            .and_then(|last| last.get("role"))
            .and_then(Value::as_str)
            == Some(role);
        if same_role {
            if let Some(last) = out.last_mut()
                && let Some(last_parts) = last.get_mut("parts").and_then(Value::as_array_mut)
            {
                last_parts.extend(parts);
                if fr_last {
                    let reordered = move_function_responses_last(std::mem::take(last_parts));
                    *last_parts = reordered;
                }
            }
        } else {
            let mut next = c.clone();
            if let Some(obj) = next.as_object_mut() {
                obj.insert("parts".to_string(), Value::Array(parts));
            }
            out.push(next);
        }
    }

    if !out.is_empty() && out[0].get("role").and_then(Value::as_str) != Some("user") {
        out.insert(0, json!({ "role": "user", "parts": [{ "text": "..." }] }));
    }

    if let Some(last) = out.last()
        && last.get("role").and_then(Value::as_str) == Some("model")
    {
        let fn_calls: Vec<&Value> = last
            .get("parts")
            .and_then(Value::as_array)
            .map(|parts| {
                parts
                    .iter()
                    .filter(|p| p.get("functionCall").is_some_and(js_truthy))
                    .collect()
            })
            .unwrap_or_default();

        if !fn_calls.is_empty() {
            let mut responses = Vec::with_capacity(fn_calls.len());
            for p in fn_calls {
                let call = p.get("functionCall");
                let name = call
                    .and_then(|c| c.get("name"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("tool");
                let mut fr = Map::new();
                fr.insert("name".to_string(), Value::String(name.to_string()));
                fr.insert("response".to_string(), json!({ "result": "Continue." }));
                if let Some(id) = call.and_then(|c| c.get("id")).filter(|v| js_truthy(v)) {
                    fr.insert("id".to_string(), id.clone());
                }
                responses.push(json!({ "functionResponse": Value::Object(fr) }));
            }
            out.push(json!({ "role": "user", "parts": responses }));
        } else {
            out.push(json!({ "role": "user", "parts": [{ "text": "Continue." }] }));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn clean_schema_empty_object_gets_reason_placeholder() {
        let mut s = json!({});
        clean_json_schema_for_antigravity(&mut s);
        assert_eq!(
            s,
            json!({
                "type": "object",
                "properties": {
                    "reason": {
                        "type": "string",
                        "description": "Brief explanation of why you are calling this tool"
                    }
                },
                "required": ["reason"]
            })
        );
    }

    #[test]
    fn clean_schema_handles_nested_combinators_refs_and_required_pruning() {
        let mut s = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$defs": { "Ref": { "type": "string" } },
            "allOf": [
                {
                    "properties": {
                        "mode": { "const": 42 },
                        "tuple": {
                            "type": "array",
                            "prefixItems": [{ "type": "string" }, { "type": "integer" }]
                        },
                        "choice": {
                            "anyOf": [
                                { "type": "null" },
                                {
                                    "type": "object",
                                    "properties": {
                                        "nested_ref": { "$ref": "#/$defs/Ref" }
                                    },
                                    "x-custom": true,
                                    "errorMessage": "bad"
                                }
                            ]
                        },
                        "one": {
                            "oneOf": [
                                { "type": "null" },
                                { "type": "number", "minimum": 0 }
                            ]
                        }
                    },
                    "required": ["mode", "missing_field"]
                }
            ],
            "additionalProperties": false
        });

        clean_json_schema_for_antigravity(&mut s);

        assert!(s.get("$schema").is_none());
        assert!(s.get("$defs").is_none());
        assert!(s.get("additionalProperties").is_none());
        assert_eq!(s["type"], json!("object"));
        assert_eq!(s["required"], json!(["mode"]));
        assert_eq!(
            s["properties"]["mode"],
            json!({ "enum": ["42"], "type": "string" })
        );
        assert_eq!(
            s["properties"]["tuple"],
            json!({ "type": "array", "items": { "type": "string" } })
        );
        assert_eq!(
            s["properties"]["choice"],
            json!({
                "type": "object",
                "properties": {
                    "nested_ref": {
                        "type": "object",
                        "properties": {
                            "reason": {
                                "type": "string",
                                "description": "Brief explanation of why you are calling this tool"
                            }
                        },
                        "required": ["reason"]
                    }
                }
            })
        );
        assert_eq!(
            s["properties"]["one"],
            json!({ "type": "number", "minimum": 0 })
        );
    }

    #[test]
    fn clean_schema_non_object_and_null_passthrough_without_panic() {
        let mut null_val = Value::Null;
        clean_json_schema_for_antigravity(&mut null_val);
        assert_eq!(null_val, Value::Null);

        let mut str_val = json!("hello");
        clean_json_schema_for_antigravity(&mut str_val);
        assert_eq!(str_val, json!("hello"));

        let mut arr_val = json!([1, 2]);
        clean_json_schema_for_antigravity(&mut arr_val);
        assert_eq!(arr_val, json!([1, 2]));
    }

    #[test]
    fn clean_schema_handles_type_arrays_property_named_properties_and_empty_array_items() {
        let mut s = json!({
            "type": ["object", "null"],
            "properties": {
                "properties": { "type": "string" },
                "arr": { "type": "array" },
                "empty_obj": { "type": "object", "properties": {} },
                "tagged": {
                    "type": "array",
                    "items": { "type": "string", "errorMessage": "invalid", "markdownDescription": "md" }
                }
            },
            "required": ["ghost"]
        });

        clean_json_schema_for_antigravity(&mut s);

        assert_eq!(s["type"], json!("object"));
        assert!(s.get("required").is_none());
        assert!(s["properties"].get("type").is_none());
        assert_eq!(
            s["properties"]["arr"],
            json!({ "type": "array", "items": { "type": "string" } })
        );
        assert_eq!(
            s["properties"]["empty_obj"],
            json!({
                "type": "object",
                "properties": {
                    "reason": {
                        "type": "string",
                        "description": "Brief explanation of why you are calling this tool"
                    }
                },
                "required": ["reason"]
            })
        );
        assert_eq!(
            s["properties"]["tagged"]["items"],
            json!({ "type": "string" })
        );
    }

    #[test]
    fn convert_openai_content_and_normalize_contents_match_js() {
        let parts = convert_openai_content_to_parts(&json!([
            { "type": "text", "text": "look" },
            { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAA" } },
            { "type": "image_url", "image_url": { "url": "https://example.com/a.png" } },
            { "type": "input_audio", "input_audio": { "data": "BBB", "format": "mp3" } }
        ]));
        assert_eq!(parts.len(), 4);
        assert_eq!(
            parts[1],
            json!({ "inlineData": { "mime_type": "image/png", "data": "AAA" } })
        );
        assert_eq!(
            parts[2],
            json!({ "fileData": { "fileUri": "https://example.com/a.png", "mimeType": "image/*" } })
        );
        assert_eq!(
            parts[3],
            json!({ "inlineData": { "mime_type": "audio/mpeg", "data": "BBB" } })
        );

        let contents = vec![
            json!({ "role": "model", "parts": [{ "functionCall": { "id": "c1", "name": "f" } }] }),
        ];
        let norm = normalize_gemini_contents(&contents, Some("gemini-4-hydrogen"));
        assert_eq!(norm.len(), 3);
        assert_eq!(
            norm[0],
            json!({ "role": "user", "parts": [{ "text": "..." }] })
        );
        assert_eq!(
            norm[2],
            json!({
                "role": "user",
                "parts": [{ "functionResponse": { "id": "c1", "name": "f", "response": { "result": "Continue." } } }]
            })
        );

        // Gemini 4 reorders merged user turn so functionResponse parts are last (#4802)
        let merged = vec![
            json!({ "role": "user", "parts": [{ "functionResponse": { "name": "t", "response": { "$ref": "#/$defs/X" } } }] }),
            json!({ "role": "user", "parts": [{ "text": "follow up" }] }),
        ];
        let norm_g4 = normalize_gemini_contents(&merged, Some("gemini-4-hydrogen"));
        assert_eq!(norm_g4.len(), 1);
        assert_eq!(norm_g4[0]["parts"][0], json!({ "text": "follow up" }));
        assert_eq!(
            norm_g4[0]["parts"][1]["functionResponse"]["response"],
            json!({ "_ref": "#/$defs/X" })
        );
    }
}
