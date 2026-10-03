//! Sending reports through the Sentry protocol, against a local listener standing in for
//! Sentry. A process of its own: the crash directory and the consent are process-wide.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::mpsc;

use ackee_report::{Consent, ReportKind, Settings};

/// One request as the listener saw it.
struct Request {
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// A listener that answers each request with `status` and hands it over.
fn listener(status: u16) -> (u16, mpsc::Receiver<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_owned();
            let mut headers = Vec::new();
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                let header = header.trim_end();
                if header.is_empty() {
                    break;
                }
                let (name, value) = header.split_once(':').unwrap();
                headers.push((name.trim().to_owned(), value.trim().to_owned()));
            }
            let length: usize = headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, v)| v.parse().unwrap());
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let answer = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
            );
            stream.write_all(answer.as_bytes()).unwrap();
            let _ = sender.send(Request {
                path,
                headers,
                body,
            });
        }
    });
    (port, receiver)
}

/// The items of an envelope: each header and its payload.
fn items(body: &[u8]) -> (serde_json::Value, Vec<(serde_json::Value, Vec<u8>)>) {
    let newline = body.iter().position(|&b| b == b'\n').unwrap();
    let header = serde_json::from_slice(&body[..newline]).unwrap();
    let mut rest = &body[newline + 1..];
    let mut items = Vec::new();
    while !rest.is_empty() {
        let newline = rest.iter().position(|&b| b == b'\n').unwrap();
        let item: serde_json::Value = serde_json::from_slice(&rest[..newline]).unwrap();
        let length = usize::try_from(item["length"].as_u64().unwrap()).unwrap();
        let payload = rest[newline + 1..newline + 1 + length].to_vec();
        rest = &rest[(newline + 1 + length + 1).min(rest.len())..];
        items.push((item, payload));
    }
    (header, items)
}

#[test]
fn reports_from_earlier_runs_are_sent_with_consent_and_then_deleted() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ackee-report-sending");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ackee_report::install(Settings {
        dir: dir.clone(),
        ..Settings::default()
    }));
    ackee_report::set_game("Sending Test", Some("2.0"));
    // An earlier run's report, with a minidump beside it. This process writes it, so it is
    // moved to a name this process did not write -- which is what a directory an earlier run
    // left is, to this one.
    let written = ackee_report::write_report(ReportKind::DeviceLost, Some("the driver reset"))
        .expect("a report");
    let earlier = dir.join("an-earlier-run");
    std::fs::rename(&written, &earlier).unwrap();
    std::fs::write(earlier.join(ackee_report::MINIDUMP_FILE), b"MDMP fake dump").unwrap();

    // Without consent, nothing goes, whatever the DSN.
    let (port, requests) = listener(200);
    ackee_report::configure_sending(&format!("http://publickey@127.0.0.1:{port}/42")).unwrap();
    assert_eq!(ackee_report::send_pending(), ackee_report::Sent::default());
    ackee_report::set_crash_consent(Consent::Refused);
    assert_eq!(ackee_report::send_pending(), ackee_report::Sent::default());
    assert!(requests.try_recv().is_err());

    // A report this run writes waits for the next start.
    let this_run = ackee_report::write_report(ReportKind::DeviceLost, Some("this run"));

    // With consent: one envelope, accepted, and the report deleted. Setting the consent also
    // starts a background send, which this one may race; between them it goes once.
    ackee_report::set_crash_consent(Consent::Granted);
    let sent = ackee_report::send_pending();
    let request = requests
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("an envelope arrived");
    assert!(sent.failed == 0);
    assert_eq!(request.path, "/api/42/envelope/");
    assert_eq!(
        request.header("content-type"),
        Some("application/x-sentry-envelope")
    );
    assert!(
        request
            .header("x-sentry-auth")
            .is_some_and(|auth| auth.contains("sentry_key=publickey")),
        "{:?}",
        request.headers
    );
    let (header, items) = items(&request.body);
    assert_eq!(header["event_id"].as_str().unwrap().len(), 32);
    let event: serde_json::Value = serde_json::from_slice(&items[0].1).unwrap();
    assert_eq!(items[0].0["type"], "event");
    assert_eq!(event["level"], "fatal");
    assert_eq!(event["release"], "Sending Test@2.0");
    assert_eq!(event["exception"]["values"][0]["type"], "GPU device lost");
    assert_eq!(event["exception"]["values"][0]["value"], "the driver reset");
    let names: Vec<&str> = items[1..]
        .iter()
        .map(|(item, _)| item["filename"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["report.json", "log.txt", "minidump.dmp"]);
    let minidump = &items[3];
    assert_eq!(minidump.0["attachment_type"], "event.minidump");
    assert_eq!(minidump.1, b"MDMP fake dump");

    // Give a background send that raced a moment, then: the earlier report is gone, this
    // run's is not, and no second envelope came.
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(!earlier.exists(), "an accepted report is deleted");
    assert!(
        this_run.is_some_and(|dir| dir.exists()),
        "this run's report waits"
    );
    assert!(requests.try_recv().is_err(), "sent once");
}
