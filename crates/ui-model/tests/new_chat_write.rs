//! The new-chat **write**: `POST /_matrix/provision/v3/create_dm/{identifier}`.
//!
//! This test runs only with `--features live-write` (the module does not exist
//! otherwise) and talks to a throwaway `127.0.0.1` listener — never a bridge,
//! never the account. It pins the wire shape the dialog depends on: the method,
//! the percent-encoded identifier, the `user_id`/`login_id` query, the session
//! bearer, and the `dm_room_mxid` the caller opens.

#![cfg(feature = "live-write")]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use booplet_core::contacts::ProvisioningTarget;
use booplet_ui_model::live_write::create_dm;

#[derive(Debug, Clone, Default)]
struct Recorded {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

impl Recorded {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Recorded> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let mut headers = Vec::new();
    let mut length = 0usize;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).ok()?;
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            let value = value.trim().to_owned();
            if name.eq_ignore_ascii_case("content-length") {
                length = value.parse().unwrap_or(0);
            }
            headers.push((name.to_ascii_lowercase(), value));
        }
    }
    let mut body = vec![0u8; length];
    if length > 0 {
        reader.read_exact(&mut body).ok()?;
    }
    Some(Recorded {
        method,
        target,
        headers,
    })
}

fn respond(stream: &mut TcpStream, status: u16, body: &str) {
    let reason = if status == 201 { "Created" } else { "OK" };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

/// One loopback bridge that answers `responses` in order.
fn mock_bridge(responses: Vec<(u16, &'static str)>) -> (String, Arc<Mutex<Vec<Recorded>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!(
        "http://{}/_matrix/provision",
        listener.local_addr().expect("addr")
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);
    std::thread::spawn(move || {
        for (status, body) in responses {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            if let Some(request) = read_request(&mut stream) {
                recorded.lock().expect("seen").push(request);
            }
            respond(&mut stream, status, body);
        }
    });
    (base, seen)
}

#[tokio::test]
async fn create_dm_posts_the_contact_and_returns_the_room_the_bridge_made() {
    let (base, seen) = mock_bridge(vec![(
        201,
        r#"{"id":"1@s.whatsapp.net","name":"Jane Doe","mxid":"@whatsapp_1:beeper.com","dm_room_mxid":"!new:beeper.com"}"#,
    )]);
    let target = ProvisioningTarget::new(base, "@me:beeper.com", Some("4".into()));
    let room = create_dm(&target, "session-token", "1@s.whatsapp.net")
        .await
        .expect("created");
    assert_eq!(room, "!new:beeper.com", "201 carries the new portal");

    let seen = seen.lock().expect("seen").clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].method, "POST");
    assert_eq!(
        seen[0].target,
        "/_matrix/provision/v3/create_dm/1%40s.whatsapp.net?user_id=%40me%3Abeeper.com&login_id=4",
        "the network id is one encoded path segment"
    );
    assert_eq!(
        seen[0].header("authorization"),
        Some("Bearer session-token")
    );
}

#[tokio::test]
async fn an_existing_dm_answers_200_with_the_same_room() {
    // bridgev2 answers 200 when the portal already existed; the caller must
    // still open the room rather than treating "not created" as a failure.
    let (base, _seen) = mock_bridge(vec![(
        200,
        r#"{"id":"1@s.whatsapp.net","dm_room_mxid":"!old:beeper.com"}"#,
    )]);
    let target = ProvisioningTarget::new(base, "@me:beeper.com", None);
    let room = create_dm(&target, "t", "1@s.whatsapp.net")
        .await
        .expect("existing");
    assert_eq!(room, "!old:beeper.com");
}

#[tokio::test]
async fn a_bridge_refusal_is_a_sentence_not_a_room() {
    let (base, _seen) = mock_bridge(vec![(
        404,
        r#"{"errcode":"M_NOT_FOUND","error":"Identifier not found"}"#,
    )]);
    let target = ProvisioningTarget::new(base, "@me:beeper.com", None);
    let error = create_dm(&target, "t", "nobody")
        .await
        .expect_err("refused");
    assert_eq!(error.to_string(), "Identifier not found");

    let (base, _seen) = mock_bridge(vec![(200, r#"{"id":"x"}"#)]);
    let target = ProvisioningTarget::new(base, "@me:beeper.com", None);
    let error = create_dm(&target, "t", "x").await.expect_err("no room");
    assert!(error.to_string().contains("created no room"), "{error}");
}
