use crate::concerns::json::{js_finite_number, js_truthy};
use crate::concerns::kiro_conversation::{
    CanonicalizeKiroInput, canonicalize_kiro_conversation, kiro_constants, kiro_empty_user_content,
    normalize_kiro_tool_specs,
};
use crate::concerns::kiro_replay::{KiroReplayCache, KiroReplayInput, apply_kiro_session_replay};
use crate::entropy::RequestEntropy;
use crate::request::openai_to_kiro::{
    KiroCredentials, KiroPayloadArgs, KiroRequestOutput, apply_kiro_thinking_override,
    build_kiro_additional_model_request_fields_for_model, build_kiro_payload,
    build_restored_tool_names, build_thinking_system_prefix, format_from_mime,
    merge_consecutive_user_history, resolve_kiro_model_intent, resolve_kiro_thinking_budget,
    resolve_profile_arn, uses_kiro_native_gpt_effort,
};
use crate::session::{
    ResolveSessionOptions, SessionStore, resolve_continuation_id, resolve_session_identity,
};
use serde_json::{Map, Value, json};

const DEFAULT_IMAGE_MIME: &str = "image/png";

struct ClaudeConvertedMessages {
    history: Vec<Value>,
    current_message: Value,
}

fn convert_claude_messages_to_kiro(messages: &[Value], model: &str) -> ClaudeConvertedMessages {
    let mut history: Vec<Value> = Vec::new();
    let mut current_message: Option<Value> = None;

    let mut pending_user_content: Vec<String> = Vec::new();
    let mut pending_assistant_content: Vec<String> = Vec::new();
    let mut pending_tool_results: Vec<Value> = Vec::new();
    let mut pending_images: Vec<Value> = Vec::new();
    let mut current_role: Option<&str> = None;

    let flush_pending = |current_role: Option<&str>,
                         history: &mut Vec<Value>,
                         current_message: &mut Option<Value>,
                         pending_user_content: &mut Vec<String>,
                         pending_assistant_content: &mut Vec<String>,
                         pending_tool_results: &mut Vec<Value>,
                         pending_images: &mut Vec<Value>| {
        if current_role == Some("user") {
            let joined = pending_user_content.join("\n\n");
            let trimmed = joined.trim();
            let content = if trimmed.is_empty() {
                kiro_empty_user_content(!pending_tool_results.is_empty()).to_string()
            } else {
                trimmed.to_string()
            };

            let mut u = Map::new();
            u.insert("content".to_string(), Value::String(content));
            u.insert("modelId".to_string(), Value::String(model.to_string()));
            if !pending_images.is_empty() {
                u.insert(
                    "images".to_string(),
                    Value::Array(std::mem::take(pending_images)),
                );
            }
            if !pending_tool_results.is_empty() {
                u.insert(
                    "userInputMessageContext".to_string(),
                    json!({ "toolResults": std::mem::take(pending_tool_results) }),
                );
            }
            let user_msg = json!({ "userInputMessage": Value::Object(u) });
            history.push(user_msg.clone());
            *current_message = Some(user_msg);
            pending_user_content.clear();
        } else if current_role == Some("assistant") {
            let joined = pending_assistant_content.join("\n\n");
            let trimmed = joined.trim();
            let content = if trimmed.is_empty() {
                "...".to_string()
            } else {
                trimmed.to_string()
            };
            history.push(json!({ "assistantResponseMessage": { "content": content } }));
            pending_assistant_content.clear();
        }
    };

    for msg in messages {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
        if let Some(cur_r) = current_role
            && role != cur_r
        {
            flush_pending(
                current_role,
                &mut history,
                &mut current_message,
                &mut pending_user_content,
                &mut pending_assistant_content,
                &mut pending_tool_results,
                &mut pending_images,
            );
        }
        current_role = Some(role);

        if role == "user" {
            match msg.get("content") {
                Some(Value::String(s)) => {
                    pending_user_content.push(s.clone());
                }
                Some(Value::Array(arr)) => {
                    for block in arr {
                        let b_type = block.get("type").and_then(Value::as_str);
                        if b_type == Some("text") {
                            if let Some(t) = block.get("text").and_then(Value::as_str) {
                                pending_user_content.push(t.to_string());
                            }
                        } else if b_type == Some("image")
                            && let Some(src) = block.get("source")
                            && src.get("type").and_then(Value::as_str) == Some("base64")
                        {
                            let media_type = src
                                .get("media_type")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .unwrap_or(DEFAULT_IMAGE_MIME);
                            let fmt = format_from_mime(media_type);
                            pending_images.push(json!({
                                "format": fmt,
                                "source": { "bytes": src.get("data").cloned().unwrap_or(Value::Null) }
                            }));
                        } else if b_type == Some("tool_result") {
                            let result_content = match block.get("content") {
                                Some(Value::String(s)) => s.clone(),
                                Some(Value::Array(items)) => {
                                    let mut has_image = false;
                                    for c in items {
                                        if c.get("type").and_then(Value::as_str) == Some("image")
                                            && let Some(src) = c.get("source")
                                            && src.get("type").and_then(Value::as_str)
                                                == Some("base64")
                                        {
                                            has_image = true;
                                            let image_type = src
                                                .get("media_type")
                                                .and_then(Value::as_str)
                                                .filter(|s| !s.is_empty())
                                                .unwrap_or(DEFAULT_IMAGE_MIME);
                                            let fmt = format_from_mime(image_type);
                                            pending_images.push(json!({
                                                "format": fmt,
                                                "source": {
                                                    "bytes": src.get("data").cloned().unwrap_or(Value::Null)
                                                }
                                            }));
                                        }
                                    }
                                    let text_joined = items
                                        .iter()
                                        .filter(|c| {
                                            c.get("type").and_then(Value::as_str) == Some("text")
                                        })
                                        .filter_map(|c| c.get("text").and_then(Value::as_str))
                                        .collect::<Vec<_>>()
                                        .join("\n");
                                    if !text_joined.is_empty() {
                                        text_joined
                                    } else if has_image {
                                        "(image attached)".to_string()
                                    } else {
                                        serde_json::to_string(items).unwrap_or_default()
                                    }
                                }
                                Some(other) if js_truthy(other) => {
                                    serde_json::to_string(other).unwrap_or_default()
                                }
                                _ => String::new(),
                            };
                            let status = if block.get("is_error").is_some_and(js_truthy) {
                                "error"
                            } else {
                                "success"
                            };
                            pending_tool_results.push(json!({
                                "toolUseId": block.get("tool_use_id").cloned().unwrap_or(Value::Null),
                                "status": status,
                                "content": [{ "text": result_content }]
                            }));
                        }
                    }
                }
                _ => {}
            }
        } else if role == "assistant" {
            let mut text_content = String::new();
            let mut tool_uses: Vec<Value> = Vec::new();
            match msg.get("content") {
                Some(Value::String(s)) => {
                    text_content = s.clone();
                }
                Some(Value::Array(arr)) => {
                    for block in arr {
                        match block.get("type").and_then(Value::as_str) {
                            Some("text") => {
                                if let Some(t) = block.get("text").and_then(Value::as_str) {
                                    text_content.push_str(t);
                                }
                            }
                            Some("tool_use") => {
                                let input = block
                                    .get("input")
                                    .filter(|v| js_truthy(v))
                                    .cloned()
                                    .unwrap_or_else(|| json!({}));
                                tool_uses.push(json!({
                                    "toolUseId": block.get("id").cloned().unwrap_or(Value::Null),
                                    "name": block.get("name").cloned().unwrap_or(Value::Null),
                                    "input": input
                                }));
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }

            if !text_content.is_empty() {
                pending_assistant_content.push(text_content);
            }

            if !tool_uses.is_empty() {
                flush_pending(
                    current_role,
                    &mut history,
                    &mut current_message,
                    &mut pending_user_content,
                    &mut pending_assistant_content,
                    &mut pending_tool_results,
                    &mut pending_images,
                );
                if let Some(last_asst) = history
                    .last_mut()
                    .and_then(|m| m.get_mut("assistantResponseMessage"))
                    .and_then(Value::as_object_mut)
                {
                    last_asst.insert("toolUses".to_string(), Value::Array(tool_uses));
                }
                current_role = None;
            }
        }
    }

    if current_role.is_some() {
        flush_pending(
            current_role,
            &mut history,
            &mut current_message,
            &mut pending_user_content,
            &mut pending_assistant_content,
            &mut pending_tool_results,
            &mut pending_images,
        );
    }

    if let Some(pos) = history
        .iter()
        .rposition(|item| item.get("userInputMessage").is_some_and(js_truthy))
    {
        current_message = Some(history.remove(pos));
    }

    for item in &mut history {
        if let Some(u) = item
            .get_mut("userInputMessage")
            .and_then(Value::as_object_mut)
        {
            if u.get("userInputMessageContext")
                .and_then(Value::as_object)
                .is_some_and(Map::is_empty)
            {
                u.remove("userInputMessageContext");
            }
            if !u.get("modelId").is_some_and(js_truthy) {
                u.insert("modelId".to_string(), Value::String(model.to_string()));
            }
        }
    }

    let merged_history = merge_consecutive_user_history(history);
    let final_current = current_message.unwrap_or_else(|| {
        json!({
            "userInputMessage": {
                "content": "",
                "modelId": model
            }
        })
    });

    ClaudeConvertedMessages {
        history: merged_history,
        current_message: final_current,
    }
}

fn extract_claude_system_text(system: Option<&Value>) -> String {
    match system {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|item| match item {
                Value::String(s) if !s.is_empty() => Some(s.as_str()),
                Value::Object(obj) => obj
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Port of `claudeToKiroRequest` (`open-sse/translator/request/claude-to-kiro.js`).
pub fn claude_to_kiro_request(
    model: &str,
    body: &Value,
    stream: bool,
    credentials: Option<&KiroCredentials>,
    entropy: &mut RequestEntropy,
) -> KiroRequestOutput {
    let mut dummy_replay = KiroReplayCache::new();
    claude_to_kiro_request_inner(
        model,
        body,
        stream,
        credentials,
        entropy,
        None,
        &mut dummy_replay,
        true,
    )
}

/// Same as `claude_to_kiro_request`, using caller-provided `SessionStore` and `KiroReplayCache`.
pub fn claude_to_kiro_request_with_stores(
    model: &str,
    body: &Value,
    stream: bool,
    credentials: Option<&KiroCredentials>,
    entropy: &mut RequestEntropy,
    session_store: &mut SessionStore,
    replay_cache: &mut KiroReplayCache,
) -> KiroRequestOutput {
    claude_to_kiro_request_inner(
        model,
        body,
        stream,
        credentials,
        entropy,
        Some(session_store),
        replay_cache,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn claude_to_kiro_request_inner(
    model: &str,
    body: &Value,
    _stream: bool,
    credentials: Option<&KiroCredentials>,
    entropy: &mut RequestEntropy,
    session_store: Option<&mut SessionStore>,
    replay_cache: &mut KiroReplayCache,
    use_global_stores: bool,
) -> KiroRequestOutput {
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let tools = body
        .get("tools")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let max_tokens = body
        .get("max_tokens")
        .filter(|v| js_truthy(v))
        .and_then(js_finite_number)
        .map(|n| n as i64)
        .filter(|&n| n != 0)
        .unwrap_or(32000);
    let temperature = body.get("temperature");
    let top_p = body.get("top_p");

    let model_intent = resolve_kiro_model_intent(model);
    let upstream_model = model_intent.upstream.clone();
    let thinking_body = apply_kiro_thinking_override(body, model_intent.thinking_override.as_ref());
    let raw_headers = credentials.and_then(|c| c.raw_headers.as_ref());
    let thinking_budget =
        resolve_kiro_thinking_budget(&thinking_body, raw_headers, &model_intent.model);
    let additional_fields =
        build_kiro_additional_model_request_fields_for_model(&thinking_body, &upstream_model);
    let uses_native_gpt_effort = uses_kiro_native_gpt_effort(&thinking_body, &upstream_model);

    let norm_tools = normalize_kiro_tool_specs(tools);
    let converted = convert_claude_messages_to_kiro(messages, &upstream_model);
    let profile_arn = resolve_profile_arn(credentials);

    let timestamp = entropy.now_iso();
    let mut system_prompt_parts: Vec<String> = Vec::new();
    if let Some(budget) = thinking_budget
        && !uses_native_gpt_effort
    {
        system_prompt_parts.push(build_thinking_system_prefix(budget));
    }
    if model_intent.agentic {
        system_prompt_parts.push(kiro_constants().kiro_agentic_system_prompt.clone());
    }
    let system_instruction = extract_claude_system_text(body.get("system"));
    if !system_instruction.is_empty() {
        system_prompt_parts.push(system_instruction);
    }
    let system_prompt = system_prompt_parts
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let current_time_context = format!("[Context: Current time is {timestamp}]");
    let content_prefix = [system_prompt.as_str(), current_time_context.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");

    let connection_id = credentials.and_then(|c| c.connection_id.as_deref());
    let conversation_id = if let Some(sid) = credentials.and_then(|c| c.resolved_session_id.as_deref()) {
        sid.to_string()
    } else {
        let session_opts = ResolveSessionOptions {
            headers: raw_headers,
            body: Some(body),
            connection_id,
            workspace_id: None,
            scope: "kiro",
        };
        let session_identity = if let Some(store) = session_store {
            let id = store.resolve_session_identity(&session_opts, entropy);
            let _continuation_id = store.resolve_continuation_id(
                Some(&id.session_id),
                connection_id,
                "kiro",
                id.ephemeral,
                entropy,
            );
            id
        } else {
            let id = resolve_session_identity(&session_opts, entropy);
            let _continuation_id = resolve_continuation_id(
                Some(&id.session_id),
                connection_id,
                "kiro",
                id.ephemeral,
                entropy,
            );
            id
        };
        session_identity.session_id
    };

    let replay_input = KiroReplayInput {
        conversation_id: Some(conversation_id.clone()),
        connection_id: connection_id.map(str::to_string),
        model_id: upstream_model.clone(),
        system_prompt,
        content_prefix,
        current_content_prefix: current_time_context,
        history: converted.history,
        current_message: Some(converted.current_message),
    };
    let now_ms = entropy.now_millis();
    let replay = if use_global_stores {
        apply_kiro_session_replay(replay_input, now_ms)
    } else {
        replay_cache.apply(replay_input, now_ms)
    };

    let canonical = canonicalize_kiro_conversation(CanonicalizeKiroInput {
        history: &replay.history,
        current_message: Some(&replay.current_message),
        model_id: &upstream_model,
        tool_specs: &norm_tools.specs,
        name_map: &norm_tools.name_map,
    });

    let tool_name_entries = build_restored_tool_names(&norm_tools.name_entries);
    if !canonical.valid {
        return KiroRequestOutput {
            payload: None,
            kiro_upstream_model: upstream_model,
            tool_name_entries,
        };
    }

    let payload = build_kiro_payload(KiroPayloadArgs {
        conversation_id,
        upstream_model: &upstream_model,
        canonical_history: canonical.history,
        canonical_current: canonical.current_message,
        profile_arn: &profile_arn,
        additional_fields,
        max_tokens,
        temperature,
        top_p,
        context_before_images: true,
    });

    KiroRequestOutput {
        payload: Some(payload),
        kiro_upstream_model: upstream_model,
        tool_name_entries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::openai_to_kiro::KiroProviderSpecificData;
    use serde_json::json;

    #[test]
    fn claude_to_kiro_omits_system_prompt_injects_prefix_and_handles_tool_images_and_auth() {
        let mut entropy = RequestEntropy::default();
        entropy.now_iso = Some("2026-11-30T10:00:00.000Z".to_string());
        entropy.uuid_seed = Some(7);
        let mut session_store = SessionStore::new();
        let mut replay_cache = KiroReplayCache::new();

        let creds = KiroCredentials {
            raw_headers: Some(json!({ "x-session-id": "sess-c2k-1" })),
            connection_id: Some("conn-c2k".to_string()),
            provider_specific_data: Some(KiroProviderSpecificData {
                auth_method: Some("google".to_string()),
                profile_arn: None,
            }),
            ..Default::default()
        };

        let body = json!({
            "max_tokens": 8192,
            "system": "System directive",
            "output_config": { "effort": "low" },
            "tools": [
                { "name": "mcp__fs__read", "description": "Read", "input_schema": { "type": "object", "properties": {} } },
                { "name": "bad.tool", "description": "Bad", "input_schema": { "type": "object", "properties": {} } }
            ],
            "messages": [
                { "role": "user", "content": "Inspect" },
                { "role": "assistant", "content": [{ "type": "tool_use", "id": "tu_1", "name": "bad.tool", "input": {} }] },
                {
                    "role": "user",
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "tu_1",
                            "is_error": true,
                            "content": [
                                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "IMGDATA" } }
                            ]
                        }
                    ]
                }
            ]
        });

        let out = claude_to_kiro_request_with_stores(
            "claude-sonnet-4.5-agentic",
            &body,
            true,
            Some(&creds),
            &mut entropy,
            &mut session_store,
            &mut replay_cache,
        );

        assert_eq!(out.kiro_upstream_model, "claude-sonnet-4.5");
        assert_eq!(
            out.tool_name_entries,
            vec![("bad_tool".to_string(), "bad.tool".to_string())]
        );

        let payload = out.payload.expect("payload");
        // Live JS claude-to-kiro.js intentionally omits top-level systemPrompt
        assert!(payload.get("systemPrompt").is_none());
        assert_eq!(
            payload["profileArn"],
            json!("arn:aws:codewhisperer:us-east-1:699475941385:profile/EHGA3GRVQMUK")
        );
        assert_eq!(payload["inferenceConfig"]["maxTokens"], json!(8192));

        let hist0 = &payload["conversationState"]["history"][0]["userInputMessage"]["content"];
        let hist0_str = hist0.as_str().unwrap_or("");
        assert!(hist0_str.contains("<max_thinking_length>1024</max_thinking_length>"));
        assert!(hist0_str.contains("CHUNKED WRITE PROTOCOL"));
        assert!(hist0_str.contains("System directive"));
        assert!(hist0_str.contains("[Context: Current time is 2026-11-30T10:00:00.000Z]"));

        let cur = &payload["conversationState"]["currentMessage"]["userInputMessage"];
        assert_eq!(cur["images"][0]["format"], json!("png"));
        assert_eq!(cur["images"][0]["source"]["bytes"], json!("IMGDATA"));
        let tool_res = &cur["userInputMessageContext"]["toolResults"][0];
        assert_eq!(tool_res["status"], json!("error"));
        assert_eq!(tool_res["content"][0]["text"], json!("(image attached)"));
    }

    #[test]
    fn claude_to_kiro_replays_msg0_and_handles_array_system_interleaved_header_and_tool_placeholder()
     {
        let mut entropy = RequestEntropy::default();
        entropy.now_iso = Some("2026-11-30T10:00:00.000Z".to_string());
        entropy.uuid_seed = Some(13);
        let mut session_store = SessionStore::new();
        let mut replay_cache = KiroReplayCache::new();

        let creds = KiroCredentials {
            raw_headers: Some(json!({
                "x-session-id": "sess-c2k-replay",
                "anthropic-beta": "interleaved-thinking-2025-05-14"
            })),
            connection_id: Some("conn-1".to_string()),
            provider_specific_data: None,
            ..Default::default()
        };

        let first = claude_to_kiro_request_with_stores(
            "claude-sonnet-4.5",
            &json!({
                "system": [{ "type": "text", "text": "Part A" }, { "type": "text", "text": "Part B" }],
                "messages": [{ "role": "user", "content": "first" }]
            }),
            true,
            Some(&creds),
            &mut entropy,
            &mut session_store,
            &mut replay_cache,
        )
        .payload
        .expect("first payload");

        let first_content =
            first["conversationState"]["currentMessage"]["userInputMessage"]["content"]
                .as_str()
                .unwrap_or("")
                .to_string();
        assert!(first_content.contains("<thinking_mode>enabled</thinking_mode>"));
        assert!(first_content.contains("Part A\nPart B"));

        // Second turn advances time, still replays exact frozen msg0 into history[0]
        entropy.now_iso = Some("2026-11-30T11:00:00.000Z".to_string());
        let second = claude_to_kiro_request_with_stores(
            "claude-sonnet-4.5",
            &json!({
                "system": [{ "type": "text", "text": "Part A" }, { "type": "text", "text": "Part B" }],
                "tools": [{ "name": "get_weather", "input_schema": { "type": "object", "properties": {} } }],
                "messages": [
                    { "role": "user", "content": "first" },
                    { "role": "assistant", "content": [{ "type": "tool_use", "id": "tu_1", "name": "get_weather", "input": {} }] },
                    { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "tu_1", "content": "32C" }] }
                ]
            }),
            true,
            Some(&creds),
            &mut entropy,
            &mut session_store,
            &mut replay_cache,
        )
        .payload
        .expect("second payload");

        assert_eq!(
            second["conversationState"]["history"][0]["userInputMessage"]["content"],
            json!(first_content)
        );
        let second_cur =
            second["conversationState"]["currentMessage"]["userInputMessage"]["content"]
                .as_str()
                .unwrap_or("");
        assert!(second_cur.contains("2026-11-30T11:00:00.000Z"));
        assert!(second_cur.contains("Tool results provided."));
    }
}
