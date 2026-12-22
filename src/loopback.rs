use super::*;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use tokio_tungstenite::{accept_async, tungstenite::Message};

// Only the test executable can substitute the endpoint. Keep the real SDK's
// framed stdio and EOF handling in the child process.
#[tokio::test]
#[ignore = "child of guest_lifecycle"]
async fn child() {
    let address: std::net::SocketAddr = std::env::var("TEST_IRC_ADDR").unwrap().parse().unwrap();
    assert!(address.ip().is_loopback());
    let url = format!("ws://{address}");
    println!("BEGIN_FRAMES");
    serve(ID, async |session, request| {
        session
            .subscribe(request, async |s, stream, channel| {
                subscribe_at(s, stream, channel, &url).await
            })
            .await
    })
    .await
    .unwrap();
}

struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn frame(reader: &mut impl Read) -> Value {
    let mut header = [0; 4];
    reader.read_exact(&mut header).unwrap();
    let size = u32::from_be_bytes(header) as usize;
    assert!(size <= tiktools_provider_sdk::api::frame::MAX_BYTES);
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn guest_lifecycle() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut child = Guard(
            Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "loopback::child", "--nocapture"])
                .env("TEST_IRC_ADDR", listener.local_addr().unwrap().to_string())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut input = child.0.stdin.take().unwrap();
        let request = json!({"command":"subscribe","stream":"guest","channel":"#Room"}).to_string();
        input
            .write_all(&(request.len() as u32).to_be_bytes())
            .unwrap();
        input.write_all(request.as_bytes()).unwrap();
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(tcp).await.unwrap();
        for prefix in ["CAP REQ :", "NICK justinfan", "JOIN #room\r\n"] {
            let msg = ws.next().await.unwrap().unwrap();
            assert!(msg.to_text().unwrap().starts_with(prefix));
        }
        ws.send(Message::text(concat!(
            "@room-id=123 :tmi.twitch.tv ROOMSTATE #room\r\n",
            "@id=event1;user-id=42;display-name=Alice :alice!alice@host PRIVMSG #room :hello\r\n",
            "PING :fixture\r\n"
        )))
        .await
        .unwrap();
        assert_eq!(
            ws.next().await.unwrap().unwrap(),
            Message::text("PONG :fixture\r\n")
        );
        drop(input);
        while child.0.try_wait().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(child.0.wait().unwrap().success());
        let mut bytes = Vec::new();
        child
            .0
            .stdout
            .take()
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        let marker = b"BEGIN_FRAMES\n";
        let start = bytes
            .windows(marker.len())
            .position(|w| w == marker)
            .unwrap()
            + marker.len();
        let mut reader = &bytes[start..];
        assert_eq!(frame(&mut reader)["kind"], "hello");
        let opened = frame(&mut reader);
        let session = &opened["batch"]["messages"][0];
        assert_eq!(session["kind"], "session_start", "{opened}");
        assert_eq!(session["channel"]["roomId"], "123");
        let chat = frame(&mut reader);
        let message = &chat["batch"]["messages"][0];
        assert_eq!(message["stream"], "guest");
        assert_eq!(message["event"]["sourceEventId"], "event1");
        assert_eq!(message["event"]["payload"]["comment"], "hello");
        assert_eq!(message["event"]["user"]["id"], "42");
        assert!(!reader.starts_with(&[0]));
    })
    .await
    .expect("provider must close on host EOF while IRC is idle");
}
