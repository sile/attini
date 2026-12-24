//! Integration tests for parking a declined first response for approval.
//!
//! A `tell` turn whose first response calls tools without any content is
//! declined: nothing is executed, the calls are written to `pending.json`,
//! and the turn ends `awaiting_approval` (exit 10). There is no retry and no
//! `tools_declined` tool result, so the human can approve the calls with
//! `attini approve` instead of being told to allow a dialog that does not
//! exist.
//!
//! The model is a tiny local HTTP server that answers every request with the
//! same content-less `command` call; the test checks the pending set and the
//! end reason after the first response, and that `attini approve` runs the
//! command.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::thread;
use std::time::Duration;

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "attini-decline-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A server that answers every request with the same content-less `command`
/// tool call (`sh -c 'echo declined-ran'`). The second request (from
/// `attini approve`) gets the same answer, which is enough: the test only
/// checks that the parked command itself ran.
fn spawn_empty_tool_call_server() -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let handle = thread::spawn(move || {
        // Two requests: one from `tell`, one from `approve`.
        for request in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut line = String::new();
            let mut content_length = 0usize;
            if reader.read_line(&mut line).is_ok() {
                while reader.read_line(&mut line).is_ok() && line != "\r\n" {
                    let lower = line.to_ascii_lowercase();
                    if let Some(rest) = lower.strip_prefix("content-length:") {
                        content_length = rest.trim().parse().unwrap_or(0);
                    }
                    line.clear();
                }
                let mut body = vec![0u8; content_length];
                let _ = std::io::Read::read_exact(&mut reader, &mut body);
            }
            let head =
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(head.as_bytes());
            if request == 0 {
                // First request (`attini tell`): a content-less command call,
                // which the decline parks instead of running.
                let arguments_json = "{\"argv\":[\"sh\",\"-c\",\"echo declined-ran\"]}";
                let arguments_escaped = arguments_json.replace('\\', "\\\\").replace('"', "\\\"");
                let chunk_tool = format!(
                    "data: {{\"choices\":[{{\"delta\":{{\"tool_calls\":[{{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{{\"name\":\"command\",\"arguments\":\"{}\"}}}}]}}}}]}}\n\n",
                    arguments_escaped
                );
                let _ = stream.write_all(chunk_tool.as_bytes());
            } else {
                // Second request (`attini approve` after the parked command
                // ran): a plain final answer so the turn completes.
                let chunk_text = "data: {\"choices\":[{\"delta\":{\"content\":\"done\"}}]}\n\n";
                let _ = stream.write_all(chunk_text.as_bytes());
            }
            let _ = stream.write_all(b"data: [DONE]\n\n");
            let _ = stream.flush();
        }
    });
    (format!("http://{addr}"), handle)
}

#[test]
fn declined_first_response_is_parked_and_approve_runs_the_call() {
    let dir = TempDir::new("parked");
    let (base_url, server) = spawn_empty_tool_call_server();

    let output = Command::new(env!("CARGO_BIN_EXE_attini"))
        .current_dir(&dir.0)
        .arg("tell")
        .arg("do the thing")
        .env("DEEPSEEK_BASE_URL", &base_url)
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("ATTINI_STATUS_LINE", "0")
        .output()
        .expect("run attini tell");

    assert_eq!(
        output.status.code(),
        Some(10),
        "a parked turn must exit awaiting_approval (10), got {:?}; stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    let text = std::fs::read_to_string(dir.0.join(".attini/main/conversation.jsonl"))
        .expect("read conversation");
    let last = text.lines().last().expect("last line");
    assert!(
        last.contains("\"reason\":\"awaiting_approval\""),
        "last record: {last}"
    );
    // The decline wrote no `tools_declined` tool result: the call is pending,
    // not rejected.
    assert!(
        !text.contains("tools_declined"),
        "no synthetic decline result should be written: {text}"
    );
    let pending = std::fs::read_to_string(dir.0.join(".attini/main/pending.json"))
        .expect("pending.json must exist");
    assert!(
        pending.contains("echo declined-ran") && pending.contains("\"tool_kind\":\"command\""),
        "pending.json: {pending}"
    );

    // Approving runs the parked command; the result carries its output.
    let output = Command::new(env!("CARGO_BIN_EXE_attini"))
        .current_dir(&dir.0)
        .arg("approve")
        .env("DEEPSEEK_BASE_URL", &base_url)
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("ATTINI_STATUS_LINE", "0")
        .output()
        .expect("run attini approve");
    let _ = server.join();
    let text = std::fs::read_to_string(dir.0.join(".attini/main/conversation.jsonl"))
        .expect("read conversation");
    assert!(
        text.contains("declined-ran"),
        "approved command output should be recorded; status {:?}, stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !dir.0.join(".attini/main/pending.json").exists(),
        "pending.json must be cleared after approve"
    );
}
