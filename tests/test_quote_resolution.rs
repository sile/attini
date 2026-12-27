//! Integration test for `attini tell --quote PATH`: PATH is a directory whose
//! `.attini/` holds the quoted state (a repository), it is resolved to
//! `.attini/`, and the resolved state directory plus the start of the quoted
//! reply are echoed to stderr before the model runs.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::thread;
use std::time::Duration;

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "attini-quote-test-{tag}-{}-{}",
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

/// One-request server that answers with a plain final text, so the `tell`
/// turn completes without tool calls.
fn spawn_text_server() -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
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
            let chunk = "data: {\"choices\":[{\"delta\":{\"content\":\"done\"}}]}\n\n";
            let _ = stream.write_all(chunk.as_bytes());
            let _ = stream.write_all(b"data: [DONE]\n\n");
            let _ = stream.flush();
        }
    });
    (format!("http://{addr}"), handle)
}

#[test]
fn quote_takes_the_repository_directory_and_echoes_the_head() {
    let root = TempDir::new("root");
    let other = root.0.join("other-repo");
    let state = other.join(".attini");
    std::fs::create_dir_all(&state).expect("create quoted state");
    std::fs::write(
        state.join("conversation.jsonl"),
        concat!(
            r#"{"kind":"user","ts":1,"text":"hi"}"#,
            "\n",
            r#"{"kind":"assistant","ts":2,"content":"the quoted reply first line","tool_calls":[]}"#,
            "\n"
        ),
    )
    .expect("write quoted conversation");
    let work = root.0.join("work");
    std::fs::create_dir_all(&work).expect("create work dir");

    let (base_url, server) = spawn_text_server();
    let output = Command::new(env!("CARGO_BIN_EXE_attini"))
        .current_dir(&work)
        .arg("tell")
        .arg("--quote")
        .arg("../other-repo")
        .arg("continue")
        .env("DEEPSEEK_BASE_URL", &base_url)
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("ATTINI_STATUS_LINE", "0")
        .output()
        .expect("run attini tell");
    let _ = server.join();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert!(
        stderr.contains("quoted ../other-repo/.attini:"),
        "the resolved state directory must be echoed; stderr: {stderr}"
    );
    assert!(
        stderr.contains("the quoted reply first line"),
        "the head of the quote must be echoed; stderr: {stderr}"
    );
    let conversation = std::fs::read_to_string(work.join(".attini/conversation.jsonl"))
        .expect("read work conversation");
    assert!(
        conversation.contains("--- ../other-repo last reply ---"),
        "the prompt header keeps the path as typed: {conversation}"
    );
}
