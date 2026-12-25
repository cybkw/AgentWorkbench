//! Shared Antigravity CLI transcript wire schema and `<USER_REQUEST>` extraction.

use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

pub const TRUNCATED_MESSAGE_NOTICE: &str = "[Antigravity 日志已截断此消息]";
pub const TRUNCATED_REPLY_NOTICE: &str = "[Antigravity 日志已截断此回复]";

pub fn is_safe_session_id(id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    let mut components = Path::new(id).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

pub fn logs_relpath(session_id: &str) -> PathBuf {
    Path::new("brain")
        .join(session_id)
        .join(".system_generated")
        .join("logs")
}

pub fn cli_logs_suffix(session_id: &str) -> PathBuf {
    Path::new("antigravity-cli").join(logs_relpath(session_id))
}

#[derive(Deserialize)]
#[serde(tag = "type")]
pub enum TranscriptRow {
    #[serde(rename = "USER_INPUT")]
    User(TranscriptStep),
    #[serde(rename = "PLANNER_RESPONSE")]
    Planner(TranscriptStep),
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
pub struct TranscriptStep {
    pub step_index: u64,
    #[serde(default)]
    pub created_at: String,
    pub source: String,
    pub status: String,
    pub content: Option<String>,
    #[serde(default)]
    pub truncated_fields: Vec<String>,
    pub tool_calls: Option<Vec<serde::de::IgnoredAny>>,
}

impl TranscriptStep {
    pub fn turn_id(&self) -> String {
        format!("{}:{}", self.step_index, self.created_at)
    }

    pub fn content_is_truncated(&self) -> bool {
        self.truncated_fields.iter().any(|field| field == "content")
    }

    pub fn is_final_planner_reply(&self) -> bool {
        self.source == "MODEL"
            && self.status == "DONE"
            && self.tool_calls.as_ref().is_none_or(Vec::is_empty)
    }

    pub fn matches_prompt(&self, prompt: &str) -> bool {
        if self.status != "DONE" {
            return false;
        }
        self.content.as_deref().is_some_and(|content| {
            // The native transcript can wrap the raw prompt and add metadata.
            if let Some(request) = content
                .strip_prefix("<USER_REQUEST>\r\n")
                .or_else(|| content.strip_prefix("<USER_REQUEST>\n"))
                && (request.strip_prefix(prompt).is_some_and(|suffix| {
                    suffix.starts_with("\n</USER_REQUEST>")
                        || suffix.starts_with("\r\n</USER_REQUEST>")
                }) || (self.content_is_truncated()
                    && !request.is_empty()
                    && prompt.starts_with(request)))
            {
                return true;
            }
            if content.contains("<USER_REQUEST>") {
                let extracted = extract_user_request(content);
                if extracted == prompt
                    || (self.content_is_truncated()
                        && !extracted.is_empty()
                        && prompt.starts_with(&extracted))
                {
                    return true;
                }
            }
            content == prompt
                || (self.content_is_truncated()
                    && !content.is_empty()
                    && prompt.starts_with(content))
        })
    }
}

pub fn extract_user_request(content: &str) -> String {
    let mut blocks = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find("<USER_REQUEST>") {
        let mut after = &rest[start + "<USER_REQUEST>".len()..];
        if let Some(stripped) = after.strip_prefix("\r\n") {
            after = stripped;
        } else if let Some(stripped) = after.strip_prefix('\n') {
            after = stripped;
        }
        let Some(end) = after.find("</USER_REQUEST>") else {
            let trimmed = after.trim();
            if !trimmed.is_empty() {
                blocks.push(trimmed);
            }
            break;
        };
        let mut block = &after[..end];
        if let Some(stripped) = block.strip_suffix("\r\n") {
            block = stripped;
        } else if let Some(stripped) = block.strip_suffix('\n') {
            block = stripped;
        }
        if !block.trim().is_empty() {
            blocks.push(block);
        }
        rest = &after[end + "</USER_REQUEST>".len()..];
    }
    if blocks.is_empty() {
        content.to_owned()
    } else {
        blocks.join("\n\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_session_id_and_extracts_multi_block_requests() {
        assert!(is_safe_session_id("11111111-1111-1111-1111-111111111111"));
        assert!(!is_safe_session_id(""));
        assert!(!is_safe_session_id("../escape"));
        assert!(!is_safe_session_id("a/b"));

        let multi = "<USER_REQUEST>\r\n第一块\r\n</USER_REQUEST>\r\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA><USER_REQUEST>\n第二块\n</USER_REQUEST>";
        assert_eq!(extract_user_request(multi), "第一块\n\n第二块");

        let step = TranscriptStep {
            step_index: 2,
            created_at: "2026-12-24T00:00:00Z".into(),
            source: "USER_EXPLICIT".into(),
            status: "DONE".into(),
            content: Some(multi.into()),
            truncated_fields: Vec::new(),
            tool_calls: None,
        };
        assert!(step.matches_prompt("第一块\n\n第二块"));
        assert_eq!(step.turn_id(), "2:2026-12-24T00:00:00Z");

        let truncated_multi = TranscriptStep {
            step_index: 3,
            created_at: "2026-12-24T00:00:01Z".into(),
            source: "USER_EXPLICIT".into(),
            status: "DONE".into(),
            content: Some("<USER_REQUEST>\n第一块\n</USER_REQUEST><USER_REQUEST>\n第二".into()),
            truncated_fields: vec!["content".into()],
            tool_calls: None,
        };
        assert!(truncated_multi.matches_prompt("第一块\n\n第二块完整内容"));

        let pending = TranscriptStep {
            status: "RUNNING".into(),
            ..truncated_multi
        };
        assert!(!pending.matches_prompt("第一块\n\n第二块完整内容"));

        let reply_done = TranscriptStep {
            step_index: 4,
            created_at: String::new(),
            source: "MODEL".into(),
            status: "DONE".into(),
            content: Some("完成".into()),
            truncated_fields: Vec::new(),
            tool_calls: Some(Vec::new()),
        };
        assert!(reply_done.is_final_planner_reply());
    }
}
