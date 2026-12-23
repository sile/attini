//! Integration tests for recording a turn interrupted by SIGINT/SIGTERM.
//!
//! They start the `attini` binary against a tiny local HTTP server that
//! stalls inside a streaming response, send SIGINT to the process once it
//! is waiting in the model call, and check that `conversation.jsonl` ends
//! with an `interrupted_by_signal` record naming the signal and that the
//! process died from the signal itself (so a shell reports it as killed).

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "attini-signal-test-{tag}-{}-{}",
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

/// A one-shot HTTP server that accepts a request and then holds the
/// connection open without finishing the SSE stream.
fn spawn_stalled_server(
    arrived: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let handle = thread::spawn(move || {
        // Set nonblocking so `stop` can end the accept loop.
        listener.set_nonblocking(true).expect("nonblocking");
        let mut conn = None;
        while !stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    conn = Some(stream);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
        let Some(mut stream) = conn else { return };
        // Read the request headers (and body, which curl sends on stdin
        // before waiting for the response).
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
        // Send the response head and an SSE comment, then stall.
        let head =
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(b": waiting\n\n");
        let _ = stream.flush();
        arrived.store(true, Ordering::SeqCst);
        // Hold the connection until the test tells us to stop or the
        // client goes away (the write below fails once closed).
        let mut ticks = 0;
        while !stop.load(Ordering::SeqCst) && ticks < 600 {
            thread::sleep(Duration::from_millis(50));
            ticks += 1;
            if stream.write_all(b"").is_err() {
                break;
            }
        }
    });
    (format!("http://{addr}"), handle)
}

fn wait_for_file(path: &std::path::Path, timeout: Duration) -> Option<String> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(text) = std::fs::read_to_string(path)
            && text.contains("invocation_start")
        {
            return Some(text);
        }
        thread::sleep(Duration::from_millis(20));
    }
    None
}

#[test]
fn sigint_during_model_call_records_interrupted_by_signal_and_dies_by_signal() {
    let dir = TempDir::new("sigint-model");
    let arrived = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let (base_url, server) = spawn_stalled_server(arrived.clone(), stop.clone());

    let mut child = Command::new(env!("CARGO_BIN_EXE_attini"))
        .current_dir(&dir.0)
        .arg("tell")
        .arg("hello")
        .env("DEEPSEEK_BASE_URL", &base_url)
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("ATTINI_STATUS_LINE", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn attini");

    let conversation = dir.0.join(".attini/main/conversation.jsonl");
    assert!(
        wait_for_file(&conversation, Duration::from_secs(10)).is_some(),
        "invocation_start was not written"
    );

    // Wait until curl has connected and the server has answered, so the
    // child is definitely inside the model call.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !arrived.load(Ordering::SeqCst) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        arrived.load(Ordering::SeqCst),
        "model request never arrived"
    );

    let pid = child.id() as libc::pid_t;
    unsafe {
        libc::kill(pid, libc::SIGINT);
    }

    let status = child.wait().expect("wait");
    stop.store(true, Ordering::SeqCst);
    let _ = server.join();

    assert_eq!(
        status.signal(),
        Some(libc::SIGINT),
        "process must die from SIGINT, got {status:?}"
    );
    let text = std::fs::read_to_string(&conversation).expect("read conversation");
    let last = text.lines().last().expect("last line");
    assert!(
        last.contains("\"reason\":\"interrupted_by_signal\""),
        "last record: {last}"
    );
    assert!(
        last.contains("\"signal\":\"SIGINT\""),
        "last record: {last}"
    );
    assert!(
        !text.contains("\"kind\":\"assistant\""),
        "no assistant record for a partial reply: {text}"
    );
}

/// A one-shot HTTP server that answers with a complete SSE stream whose
/// assistant message calls the `command` tool with `sleep`.
fn spawn_command_call_server(script: &'static str) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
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
        // The inner JSON object the model would return as the `arguments`
        // string of the tool call, then the escaped copy that goes into
        // the SSE chunk's string field.
        let arguments_json = format!("{{\"argv\":[\"sh\",\"-c\",\"{}\"]}}", script);
        let arguments_escaped = arguments_json.replace('\\', "\\\\").replace('"', "\\\"");
        let chunk_content = "data: {\"choices\":[{\"delta\":{\"content\":\"running\"}}]}\n\n";
        let chunk_tool = format!(
            "data: {{\"choices\":[{{\"delta\":{{\"tool_calls\":[{{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{{\"name\":\"command\",\"arguments\":\"{}\"}}}}]}}}}]}}\n\n",
            arguments_escaped
        );
        let head =
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(chunk_content.as_bytes());
        let _ = stream.write_all(chunk_tool.as_bytes());
        let _ = stream.write_all(b"data: [DONE]\n\n");
        let _ = stream.flush();
    });
    (format!("http://{addr}"), handle)
}

#[test]
fn sigint_during_tool_child_kills_child_records_result_and_ends_interrupted() {
    let dir = TempDir::new("sigint-tool");
    let (base_url, server) = spawn_command_call_server("echo child-started; sleep 30");
    // Pre-approve the command so the tool runs without waiting for a human.
    let perms_dir = dir.0.join(".attini/main");
    std::fs::create_dir_all(&perms_dir).expect("perms dir");
    std::fs::write(
        perms_dir.join("permissions.jsonl"),
        "{\"type\":\"command\",\"allow\":true,\"args_prefix\":[\"sh\"]}\n",
    )
    .expect("write permissions");

    let mut child = Command::new(env!("CARGO_BIN_EXE_attini"))
        .current_dir(&dir.0)
        .arg("tell")
        .arg("hello")
        .env("DEEPSEEK_BASE_URL", &base_url)
        .env("DEEPSEEK_API_KEY", "test-key")
        .env("ATTINI_STATUS_LINE", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn attini");

    // Wait until the child output has appeared in stderr, which means the
    // `sh -c` tool child is running (and sleeping).
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = std::fs::read_to_string(dir.0.join(".attini/main/conversation.jsonl"))
            .unwrap_or_default();
        if text.contains("child-started") {
            break;
        }
        assert!(Instant::now() < deadline, "tool child never started");
        thread::sleep(Duration::from_millis(20));
    }

    let pid = child.id() as libc::pid_t;
    unsafe {
        libc::kill(pid, libc::SIGINT);
    }

    let status = child.wait().expect("wait");
    let _ = server.join();
    assert_eq!(
        status.signal(),
        Some(libc::SIGINT),
        "process must die from SIGINT, got {status:?}"
    );
    let text = std::fs::read_to_string(dir.0.join(".attini/main/conversation.jsonl"))
        .expect("read conversation");
    let last = text.lines().last().expect("last line");
    assert!(
        last.contains("\"reason\":\"interrupted_by_signal\""),
        "last record: {last}"
    );
    // The tool result for the interrupted child is recorded before the end.
    assert!(
        text.contains("\"kind\":\"tool\"") && text.contains("child-started"),
        "tool result with child output should be recorded: {text}"
    );
}
