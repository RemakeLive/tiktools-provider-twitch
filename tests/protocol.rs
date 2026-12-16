use serde_json::{json, Value};
use std::io::{Read, Write};
use std::process::{Command, Stdio};

fn frame(reader: &mut impl Read) -> Value {
    let mut header = [0; 4];
    reader.read_exact(&mut header).unwrap();
    let mut bytes = vec![0; u32::from_be_bytes(header) as usize];
    reader.read_exact(&mut bytes).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn handshake_and_invalid_channel_work_offline() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tiktools-provider-twitch"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = child.stdout.as_mut().unwrap();
    assert_eq!(
        frame(output),
        json!({"kind":"hello","id":"org.remakelive.twitch","protocol":1})
    );
    let request =
        json!({"command":"subscribe","stream":"stream-1","channel":"bad channel"}).to_string();
    let input = child.stdin.as_mut().unwrap();
    input
        .write_all(&(request.len() as u32).to_be_bytes())
        .unwrap();
    input.write_all(request.as_bytes()).unwrap();
    assert_eq!(frame(output)["kind"], "failure");
    assert!(child.wait().unwrap().success());
}
