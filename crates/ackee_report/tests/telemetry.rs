//! Opt-in telemetry, in a process of its own: its state is process-wide.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use ackee_report::{Consent, Settings};

/// A listener that accepts each POST with 200 and hands over its body.
fn listener() -> (String, mpsc::Receiver<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://127.0.0.1:{}/ingest",
        listener.local_addr().unwrap().port()
    );
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let line = line.trim_end();
                if line.is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
            let _ = sender.send(body);
        }
    });
    (url, receiver)
}

fn queued(dir: &std::path::Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(dir.join("queue.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn telemetry_is_collected_only_with_consent_and_sent_the_next_time() {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ackee-telemetry");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("telemetry");
    ackee_report::install(Settings {
        dir: root.join("crashes"),
        ..Settings::default()
    });
    ackee_report::set_game("Telemetry Test", Some("0.9"));
    let (url, batches) = listener();
    ackee_report::enable_telemetry(&dir, Some(&url));

    // Without consent nothing is recorded, not even a file.
    for _ in 0..5 {
        ackee_report::telemetry_frame();
    }
    ackee_report::telemetry_scene_loaded("levels/one.ron", Duration::from_millis(120));
    assert!(
        !dir.exists(),
        "nothing is collected before the player agrees"
    );

    // With it: the session's start, frames, a scene load and the session's end.
    ackee_report::set_telemetry_consent(Consent::Granted);
    let mut drawn = Vec::new();
    for _ in 0..20 {
        ackee_report::telemetry_frame();
        drawn.push(std::time::Instant::now());
        std::thread::sleep(Duration::from_millis(10));
    }
    ackee_report::telemetry_scene_loaded("levels/two.ron", Duration::from_millis(250));
    ackee_report::end_telemetry_session();
    let events = queued(&dir);
    let kinds: Vec<&str> = events
        .iter()
        .map(|e| e["event"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["session_start", "scene_load", "session_end"]);
    let install = events[0]["install_id"].as_str().unwrap().to_owned();
    assert_eq!(install.len(), 32);
    assert!(events.iter().all(|e| e["install_id"] == install.as_str()));
    assert_eq!(events[0]["game"]["name"], "Telemetry Test");
    assert_eq!(events[1]["scene"], "levels/two.ron");
    assert_eq!(events[1]["load_ms"], 250.0);
    let end = &events[2];
    assert_eq!(end["frames"], 19, "twenty calls, nineteen frame times");
    let p50 = end["frame_time_ms"]["p50"].as_f64().unwrap();
    // Against the frames as they were: a busy machine sleeps far past the 10 ms asked for.
    let mut took: Vec<f64> = drawn
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).as_secs_f64() * 1000.0)
        .collect();
    took.sort_by(f64::total_cmp);
    let median = took[took.len() / 2];
    assert!(p50 >= 9.0, "{p50} ms");
    assert!(
        (p50 / median - 1.0).abs() < 0.25,
        "{p50} ms, where the median frame took {median} ms"
    );
    assert!(end["fps"]["p50"].as_f64().unwrap() > 0.0);
    // This session's events are not sent by this session.
    assert!(batches.recv_timeout(Duration::from_millis(500)).is_err());

    // The next start: what earlier sessions queued goes as one batch and leaves the queue.
    let earlier = std::fs::read_to_string(dir.join("queue.jsonl"))
        .unwrap()
        .replace(
            events[0]["session_id"].as_str().unwrap(),
            "an-earlier-session",
        );
    std::fs::write(dir.join("queue.jsonl"), earlier).unwrap();
    assert_eq!(ackee_report::send_queued(&url, &dir).unwrap(), 3);
    let batch: serde_json::Value =
        serde_json::from_slice(&batches.recv_timeout(Duration::from_secs(10)).unwrap()).unwrap();
    assert_eq!(batch["schema"], ackee_report::TELEMETRY_SCHEMA);
    assert_eq!(batch["events"].as_array().unwrap().len(), 3);
    assert!(queued(&dir).is_empty(), "sent events leave the queue");

    // Withdrawing consent deletes the queue and the install id.
    ackee_report::telemetry_scene_loaded("levels/three.ron", Duration::from_millis(1));
    ackee_report::set_telemetry_consent(Consent::Refused);
    assert!(!dir.join("queue.jsonl").exists());
    assert!(!dir.join("install_id").exists());
}
