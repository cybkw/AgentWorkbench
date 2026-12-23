use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};

use super::journal;

const TRANSCRIPT_BLOCK_SIZE: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(tag = "type")]
enum TranscriptRow {
    #[serde(rename = "USER_INPUT")]
    User(Step),
    #[serde(rename = "PLANNER_RESPONSE")]
    Planner(Step),
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Step {
    step_index: u64,
    created_at: String,
    source: String,
    status: String,
    content: Option<String>,
    #[serde(default)]
    truncated_fields: Vec<String>,
    tool_calls: Option<Vec<serde::de::IgnoredAny>>,
}

impl Step {
    fn id(&self) -> String {
        format!("{}:{}", self.step_index, self.created_at)
    }

    fn content_is_truncated(&self) -> bool {
        self.truncated_fields.iter().any(|field| field == "content")
    }

    fn matches_prompt(&self, prompt: &str) -> bool {
        if self.status != "DONE" {
            return false;
        }
        self.content.as_deref().is_some_and(|content| {
            // The native transcript can wrap the raw prompt and add metadata.
            if let Some(request) = content
                .strip_prefix("<USER_REQUEST>\r\n")
                .or_else(|| content.strip_prefix("<USER_REQUEST>\n"))
            {
                return request.strip_prefix(prompt).is_some_and(|suffix| {
                    suffix.starts_with("\n</USER_REQUEST>")
                        || suffix.starts_with("\r\n</USER_REQUEST>")
                }) || (self.content_is_truncated()
                    && !request.is_empty()
                    && prompt.starts_with(request));
            }
            content == prompt
                || (self.content_is_truncated()
                    && !content.is_empty()
                    && prompt.starts_with(content))
        })
    }
}

pub(super) fn capture(
    root: &Path,
    cwd: &str,
    payload: &Value,
) -> Result<Option<journal::Record>, String> {
    let stop = match payload["hookEventName"].as_str() {
        Some("PreInvocation") => false,
        Some("Stop") => true,
        _ => return Ok(None),
    };
    let Some(session) = payload["conversationId"].as_str() else {
        return Err("Antigravity hook is missing its conversation ID.".into());
    };
    let Some(path) = payload["transcriptPath"].as_str().map(Path::new) else {
        return Err("Antigravity hook is missing its transcript path.".into());
    };
    let Some(prompt) = payload["lastUserInput"]
        .as_str()
        .filter(|prompt| !prompt.trim().is_empty())
    else {
        return Ok(None);
    };

    // Workspace hooks are shared with the Antigravity app and IDE. Only record
    // the CLI transcript for the active conversation.
    let Some(dir) = path.parent() else {
        return Ok(None);
    };
    let expected = Path::new("antigravity-cli")
        .join("brain")
        .join(session)
        .join(".system_generated")
        .join("logs");
    if !path.is_absolute()
        || Path::new(session)
            .file_name()
            .and_then(|name| name.to_str())
            != Some(session)
        || !dir.ends_with(expected)
        || !matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("transcript_full.jsonl" | "transcript.jsonl")
        )
    {
        return Ok(None);
    }
    let Some((user, assistant)) = latest_turn(path)
        .map_err(|error| format!("cannot read Antigravity CLI transcript: {error}"))?
        .filter(|(user, _)| user.matches_prompt(prompt))
    else {
        return Ok(None);
    };

    let turn = user.id();
    crate::prompt_trail::publish("agy", session, &turn, prompt, false);
    let captured = journal::capture(
        root,
        "agy",
        &json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": session,
            "cwd": cwd,
            "turn_id": turn,
            "prompt": prompt,
        }),
    )?;
    if !stop
        || payload["continuationActive"] == true
        || !matches!(
            payload["terminationReason"].as_str(),
            Some("NO_TOOL_CALL" | "model_stop")
        )
    {
        return Ok(captured);
    }
    let Some(assistant) = assistant
        .filter(|step| step.status == "DONE" && step.tool_calls.as_ref().is_none_or(Vec::is_empty))
    else {
        return Ok(captured);
    };
    let Some(text) = assistant
        .content
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    else {
        return Ok(captured);
    };
    let text = if assistant.content_is_truncated() {
        format!("{text}\n\n[Antigravity 日志已截断此回复]")
    } else {
        text.to_owned()
    };
    let reply = journal::capture(
        root,
        "agy",
        &json!({
            "hook_event_name": "Stop",
            "session_id": session,
            "cwd": cwd,
            "turn_id": turn,
            "message_id": assistant.id(),
            "last_assistant_message": text,
        }),
    )?;
    if let Some(record) = &reply {
        crate::prompt_trail::publish("agy", session, &turn, &record.text, true);
    }
    Ok(reply.or(captured))
}

fn latest_turn(path: &Path) -> std::io::Result<Option<(Step, Option<Step>)>> {
    let mut file = File::open(path)?;
    let mut end = file.seek(SeekFrom::End(0))?;
    let mut prefix = Vec::new();
    let mut skip_partial_tail = true;
    let mut assistant = None;
    while end != 0 {
        let start = end.saturating_sub(TRANSCRIPT_BLOCK_SIZE);
        file.seek(SeekFrom::Start(start))?;
        let mut block = vec![0; (end - start) as usize];
        file.read_exact(&mut block)?;
        end = start;
        if skip_partial_tail {
            // Hooks can run while the transcript is appending its final row.
            let Some(newline) = block.iter().rposition(|byte| *byte == b'\n') else {
                continue;
            };
            block.truncate(newline);
            skip_partial_tail = false;
        }
        block.append(&mut prefix);
        let mut lines = block.rsplit(|byte| *byte == b'\n').peekable();
        while let Some(line) = lines.next() {
            if start != 0 && lines.peek().is_none() {
                prefix.extend_from_slice(line);
                break;
            }
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let row: TranscriptRow = serde_json::from_slice(line)
                .map_err(|_| std::io::Error::other("invalid record in the latest turn"))?;
            match row {
                TranscriptRow::User(step) if step.source == "USER_EXPLICIT" => {
                    return Ok(Some((step, assistant)));
                }
                TranscriptRow::Planner(step) if assistant.is_none() && step.source == "MODEL" => {
                    assistant = Some(step);
                }
                _ => {}
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let millis = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis();
            let path = std::env::temp_dir()
                .join(format!("awb-agy-hook-{}-{millis}-{id}", std::process::id()));
            fs::create_dir_all(path.join(".agents-go")).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn pre_invocation_and_stop_deduplicate_link_reply_and_handle_crlf_and_large_transcript() {
        let dir = TestDir::new();
        let session = "11111111-1111-1111-1111-111111111111";
        let logs = dir
            .0
            .join("antigravity-cli")
            .join("brain")
            .join(session)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&logs).unwrap();
        let transcript = logs.join("transcript_full.jsonl");

        // Exceed 64 KiB block boundary with an intermediate step + CRLF blank line + unfinished tail.
        let padding = "x".repeat(70 * 1024);
        let content = format!(
            "{}\r\n\r\n{}\r\n{}\r\n{{\"step_index\":99,\"type\":\"GENERIC\",\"partial",
            json!({
                "step_index": 0,
                "created_at": "2026-12-01T06:00:00Z",
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "status": "DONE",
                "content": "<USER_REQUEST>\r\n多块测试提问\r\n</USER_REQUEST>\r\n<ADDITIONAL_METADATA>t</ADDITIONAL_METADATA>"
            }),
            json!({
                "step_index": 1,
                "created_at": "2026-12-01T06:00:01Z",
                "source": "MODEL",
                "type": "GENERIC",
                "status": "DONE",
                "content": padding
            }),
            json!({
                "step_index": 2,
                "created_at": "2026-12-01T06:00:05Z",
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": "多块测试最终回复"
            })
        );
        fs::write(&transcript, content).unwrap();

        let cwd = dir.0.to_string_lossy().into_owned();
        let pre = capture(
            &dir.0,
            &cwd,
            &json!({
                "hookEventName": "PreInvocation",
                "conversationId": session,
                "transcriptPath": transcript.to_string_lossy(),
                "lastUserInput": "多块测试提问",
            }),
        )
        .unwrap()
        .unwrap();
        assert_eq!(pre.seq, 1);
        assert_eq!(pre.role, "user");

        // Continuation stop must not write assistant reply.
        let cont = capture(
            &dir.0,
            &cwd,
            &json!({
                "hookEventName": "Stop",
                "conversationId": session,
                "transcriptPath": transcript.to_string_lossy(),
                "lastUserInput": "多块测试提问",
                "continuationActive": true,
                "terminationReason": "NO_TOOL_CALL",
            }),
        )
        .unwrap();
        assert!(cont.is_none());

        // Final stop deduplicates user message and writes assistant reply linked to #1.
        let stop = capture(
            &dir.0,
            &cwd,
            &json!({
                "hookEventName": "Stop",
                "conversationId": session,
                "transcriptPath": transcript.to_string_lossy(),
                "lastUserInput": "多块测试提问",
                "continuationActive": false,
                "terminationReason": "NO_TOOL_CALL",
            }),
        )
        .unwrap()
        .unwrap();
        assert_eq!(stop.seq, 2);
        assert_eq!(stop.role, "assistant");
        assert_eq!(stop.reply_to, Some(1));

        // Path traversal conversation IDs are ignored.
        let traversal = capture(
            &dir.0,
            &cwd,
            &json!({
                "hookEventName": "PreInvocation",
                "conversationId": "../escape",
                "transcriptPath": transcript.to_string_lossy(),
                "lastUserInput": "多块测试提问",
            }),
        )
        .unwrap();
        assert!(traversal.is_none());
    }
}
