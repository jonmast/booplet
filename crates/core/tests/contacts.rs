//! The provisioning read client against a loopback HTTP server.
//!
//! These are the wire shapes the dialog depends on: the capabilities call, the
//! contact list, and identifier resolution. They run against a throwaway
//! `127.0.0.1` listener (never a real bridge), which is also the rule the
//! write-build tests follow for `create_dm`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use booplet_core::contacts::{ContactsClient, ContactsError, ProvisioningTarget};

/// One recorded request: method, target (path + query) and headers (lower-case
/// names).
#[derive(Debug, Clone)]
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

/// A loopback server that answers `responses` in order, then stops. A request
/// it never answers fails the client's timeout rather than hanging the test.
struct MockProvisioning {
    base: String,
    seen: Arc<Mutex<Vec<Recorded>>>,
}

impl MockProvisioning {
    fn start(responses: Vec<(u16, &'static str)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let base = format!(
            "http://{}/_matrix/provision",
            listener.local_addr().expect("local addr")
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        std::thread::spawn(move || {
            for (status, body) in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                if let Some(request) = read_request(&mut stream) {
                    recorded.lock().expect("seen lock").push(request);
                }
                respond(&mut stream, status, body);
            }
        });
        Self { base, seen }
    }

    fn target(&self, login: Option<&str>) -> ProvisioningTarget {
        ProvisioningTarget::new(
            self.base.clone(),
            "@me:beeper.com",
            login.map(str::to_owned),
        )
    }

    fn seen(&self) -> Vec<Recorded> {
        self.seen.lock().expect("seen lock").clone()
    }
}

/// Read one HTTP/1.1 request off `stream`, including its body.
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
    let reason = match status {
        200 => "OK",
        201 => "Created",
        404 => "Not Found",
        _ => "Error",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

#[tokio::test]
async fn contacts_and_resolve_are_reads_with_the_session_identity() {
    let server = MockProvisioning::start(vec![
        (
            200,
            r#"{"resolve_identifier":{"create_dm":true,"lookup_phone":true,"contact_list":true}}"#,
        ),
        (
            200,
            r#"{"contacts":[{"id":"1@s.whatsapp.net","name":"Jane Doe","identifiers":["+14155550123"],"mxid":"@whatsapp_1:beeper.com","dm_room_mxid":"!dm:beeper.com"}]}"#,
        ),
        (
            200,
            r#"{"id":"2@s.whatsapp.net","name":"Sam","mxid":"@whatsapp_2:beeper.com"}"#,
        ),
        (
            404,
            r#"{"errcode":"M_NOT_FOUND","error":"Identifier not found"}"#,
        ),
    ]);

    let client = ContactsClient::new(server.target(Some("4")), "secret-token").expect("client");

    let caps = client.capabilities().await.expect("capabilities");
    assert!(caps.resolve_identifier.contact_list);
    assert!(caps.resolve_identifier.lookup_phone);

    let contacts = client.contacts().await.expect("contacts");
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].display_name(), "Jane Doe");
    assert_eq!(contacts[0].existing_dm(), Some("!dm:beeper.com"));

    let resolved = client.resolve("+14155550123").await.expect("resolve");
    assert_eq!(resolved.as_ref().map(|c| c.name.as_str()), Some("Sam"));
    assert_eq!(
        resolved.as_ref().and_then(|c| c.existing_dm()),
        None,
        "a new contact has no DM yet"
    );

    assert_eq!(
        client.resolve("nobody").await,
        Err(ContactsError::NotFound),
        "bridgev2's M_NOT_FOUND is 'nobody by that identifier'"
    );

    let seen = server.seen();
    assert_eq!(seen.len(), 4);
    assert_eq!(seen[0].method, "GET");
    assert_eq!(
        seen[0].target,
        "/_matrix/provision/v3/capabilities?user_id=%40me%3Abeeper.com&login_id=4"
    );
    assert_eq!(
        seen[0].header("authorization"),
        Some("Bearer secret-token"),
        "the session token is the bearer bridgev2 validates"
    );
    assert_eq!(
        seen[1].target,
        "/_matrix/provision/v3/contacts?user_id=%40me%3Abeeper.com&login_id=4"
    );
    assert_eq!(
        seen[2].target,
        "/_matrix/provision/v3/resolve_identifier/%2B14155550123?user_id=%40me%3Abeeper.com&login_id=4",
        "a phone number's + is encoded as a path segment, not left raw"
    );
    assert_eq!(seen[2].method, "GET");
    assert!(
        seen.iter().all(|r| !r.target.contains("create_dm")),
        "the read client must never call the create endpoint"
    );
}

#[tokio::test]
async fn an_unconfigured_bridge_is_a_reason_not_a_panic() {
    // A closed port: the client must report the failed connection, which the
    // dialog shows as its reason line.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!(
        "http://{}/_matrix/provision",
        listener.local_addr().expect("addr")
    );
    drop(listener);
    let client = ContactsClient::new(ProvisioningTarget::new(base, "@me:beeper.com", None), "t")
        .expect("client");
    let error = client.capabilities().await.expect_err("no listener");
    assert!(
        matches!(error, ContactsError::Http(_)),
        "expected a transport error, got {error:?}"
    );
    assert!(!error.reason().is_empty());
}
