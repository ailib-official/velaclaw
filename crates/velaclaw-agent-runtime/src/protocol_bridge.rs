//! Bridge VelaClaw `ChatMessage` history to ai-lib OpenAI-native wire shapes.
//! 将 tool-loop 内的 native assistant JSON + role=tool 转为协议层可编码的消息。

use crate::provider::{ChatMessage, ToolCall};
use serde_json::Value;

/// Convert velaclaw native assistant envelope (`build_native_assistant_history`) to OpenAI
/// `tool_calls` array entries for outbound requests.
pub fn openai_tool_calls_from_velaclaw_native(calls: &[ToolCall]) -> Vec<Value> {
    calls
        .iter()
        .map(|tc| {
            let args = arguments_json_string(&tc.arguments);
            serde_json::json!({
                "id": tc.id,
                "type": "function",
                "function": {
                    "name": tc.name,
                    "arguments": args,
                }
            })
        })
        .collect()
}

fn arguments_json_string(raw: &str) -> String {
    if serde_json::from_str::<Value>(raw).is_ok() {
        raw.to_string()
    } else {
        serde_json::json!({ "command": raw }).to_string()
    }
}

fn try_parse_velaclaw_native_assistant(content: &str) -> Option<(Option<String>, Vec<ToolCall>)> {
    let value: Value = serde_json::from_str(content).ok()?;
    let raw_calls = value.get("tool_calls")?.as_array()?;
    if raw_calls.is_empty() {
        return None;
    }
    let text = match value.get("content") {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Null) | None => None,
        Some(other) => Some(other.to_string()),
    };
    let mut tool_calls = Vec::with_capacity(raw_calls.len());
    for tc in raw_calls {
        let id = tc.get("id")?.as_str()?.to_string();
        let name = tc.get("name")?.as_str()?.to_string();
        let arguments = match tc.get("arguments") {
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => "{}".into(),
        };
        tool_calls.push(ToolCall {
            id,
            name,
            arguments,
        });
    }
    Some((text, tool_calls))
}

/// Map tool-loop `ChatMessage` frames to ai-lib `Message` with OpenAI-native tool history.
pub fn chat_messages_to_ai_lib(messages: &[ChatMessage]) -> Vec<ai_lib_rust::Message> {
    messages
        .iter()
        .map(|m| match m.role.as_str() {
            "system" => ai_lib_rust::Message::system(&m.content),
            "assistant" => {
                if let Some((text, calls)) = try_parse_velaclaw_native_assistant(&m.content) {
                    let wire = openai_tool_calls_from_velaclaw_native(&calls);
                    ai_lib_rust::Message::assistant_with_tool_calls(text, wire)
                } else {
                    ai_lib_rust::Message::assistant(&m.content)
                }
            }
            "tool" => {
                if let Some(id) = m.tool_call_id.as_deref().filter(|s| !s.is_empty()) {
                    ai_lib_rust::Message::tool(id, &m.content)
                } else {
                    // Legacy JSON body from NativeToolDispatcher without tool_call_id field.
                    if let Ok(value) = serde_json::from_str::<Value>(&m.content) {
                        if let (Some(id), Some(content)) = (
                            value.get("tool_call_id").and_then(|v| v.as_str()),
                            value.get("content").and_then(|v| v.as_str()),
                        ) {
                            return ai_lib_rust::Message::tool(id, content);
                        }
                    }
                    ai_lib_rust::Message::user(format!("[Tool result] {}", m.content))
                }
            }
            _ => ai_lib_rust::Message::user(&m.content),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loop_parse::build_native_assistant_history;
    use ai_lib_rust::drivers::{OpenAiDriver, ProviderDriver};
    use ai_lib_rust::types::message::MessageRole;

    #[test]
    fn native_assistant_and_tool_roundtrip_openai_wire() {
        let native_calls = vec![ToolCall {
            id: "call_1".into(),
            name: "shell".into(),
            arguments: r#"{"command":"uname -n"}"#.into(),
        }];
        let assistant_body = build_native_assistant_history("", &native_calls);
        let frames = vec![
            ChatMessage::user("必须用 shell 工具执行 uname -n"),
            ChatMessage::assistant(assistant_body),
            ChatMessage::tool_with_call_id("call_1", "alex-S8"),
        ];
        let ai_messages = chat_messages_to_ai_lib(&frames);
        assert_eq!(ai_messages.len(), 3);
        assert_eq!(ai_messages[1].role, MessageRole::Assistant);
        assert!(ai_messages[1]
            .assistant_tool_calls
            .as_ref()
            .is_some_and(|t| !t.is_empty()));
        assert_eq!(ai_messages[2].role, MessageRole::Tool);
        assert_eq!(ai_messages[2].tool_call_id.as_deref(), Some("call_1"));

        let driver = OpenAiDriver::new("openai", vec![]);
        let req = driver
            .build_request(
                &ai_messages,
                "nvidia/nemotron-3-ultra-550b-a55b",
                None,
                None,
                false,
                None,
            )
            .unwrap();
        let wire = &req.body["messages"];
        assert_eq!(wire[1]["tool_calls"][0]["function"]["name"], "shell");
        assert_eq!(wire[2]["role"], "tool");
        assert_eq!(wire[2]["content"], "alex-S8");
    }
}
