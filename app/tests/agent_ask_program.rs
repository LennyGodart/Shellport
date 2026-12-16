//! The agent program opens its question window with the installed Shellport,
//! started as `--agent-ask --mcp`. That must reach the window program and not
//! the agent program, and a question it cannot read must end it at once,
//! without a window.

use std::io::Write;
use std::process::{Command, Stdio};

fn run(input: &str) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_shellport"))
        .args(["--agent-ask", "--mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start shellport");
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn agent_ask_comes_before_mcp() {
    // the agent program would answer this ping and end with 0
    let out = run("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n");
    assert_eq!(out.status.code(), Some(2), "stdout: {}", String::from_utf8_lossy(&out.stdout));
    assert!(out.stdout.is_empty());
}

#[test]
fn a_question_it_cannot_read_ends_it_without_a_window() {
    for input in ["", "not json\n", "{\"host\":\"web\",\"what\":\"  \"}\n"] {
        let out = run(input);
        assert_eq!(out.status.code(), Some(2), "input {input:?}");
        assert!(out.stdout.is_empty(), "input {input:?}");
    }
}
