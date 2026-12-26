//! Exercise the guide's diagnostic commands without the user's journal or daemon.
#![allow(clippy::unwrap_used)]

use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn report_distinguishes_empty_missing_and_failed_journals() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("journalctl");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_cirrove"))
            .current_dir(dir.path())
            .env("PATH", dir.path())
            .args(["diagnose", "--socket", "absent.sock"])
            .args(args)
            .output()
            .unwrap()
    };
    let preview = || {
        let output = run(&["--stdout", "--since", "15min"]);
        assert!(output.status.success());
        let report = String::from_utf8(output.stdout).unwrap();
        assert!(report.contains("cirroved: not reachable"));
        assert!(report.contains("last 15min"));
        assert!(!report.contains("PRIVATE"));
        report
    };
    let missing = preview();
    assert!(missing.contains("journalctl could not be started"));
    let install = |script: &str| {
        fs::write(&journal, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o700)).unwrap();
    };
    install("echo PRIVATE; echo PRIVATE >&2; exit 1");
    assert!(preview().contains("journalctl could not read the journal"));
    install("exit 0");
    assert!(preview().contains("no journal entries returned"));
    install(
        r#"
        printf '%s\n' "$@" > arguments
        echo 'service available'
    "#,
    );
    let report = preview();
    assert!(report.contains("service available"));
    let args = fs::read_to_string(dir.path().join("arguments")).unwrap();
    assert!(args.contains("--since\n-15min\n"));
    assert!(args.lines().any(|arg| arg == "--no-hostname"));
    let saved = run(&["--since", "15min", "--out", "diagnostic.txt"]);
    assert!(saved.status.success());
    let path = dir.path().join("diagnostic.txt");
    assert_eq!(fs::read_to_string(&path).unwrap(), report);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!run(&["--out", "diagnostic.txt"]).status.success());
    assert_eq!(fs::read_to_string(path).unwrap(), report);
}

fn report_from_service(reply: Option<Vec<u8>>) -> String {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        os::unix::net::UnixListener,
        thread,
    };
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("control");
    let listener = UnixListener::bind(&socket).unwrap();
    let service = thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&peer).read_line(&mut line).unwrap();
        assert_eq!(line, "status\n");
        if let Some(bytes) = reply {
            peer.write_all(&bytes).unwrap();
        } else {
            // Withhold the status until the client reaches its exchange deadline.
            peer.set_read_timeout(Some(std::time::Duration::from_secs(8)))
                .unwrap();
            assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        }
    });
    let output = Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .current_dir(dir.path())
        .env("PATH", dir.path())
        .args(["diagnose", "--socket", "control", "--stdout"])
        .output()
        .unwrap();
    assert!(output.status.success());
    service.join().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("journalctl could not be started"));
    assert!(!text.contains("PRIVATE"));
    text
}

#[test]
fn an_unreadable_reply_is_not_a_missing_service() {
    for reply in [b"".as_slice(), br#"{"active_mounts":"PRIVATE"}"#] {
        let text = report_from_service(Some(reply.to_vec()));
        assert!(text.contains("cirroved: invalid reply"));
        assert!(!text.contains("not reachable"));
    }
}

#[test]
fn a_status_timeout_still_reports_journal_availability() {
    let report = report_from_service(None);
    assert!(report.contains("cirroved: status request timed out"));
    assert!(!report.contains("not reachable"));
}

#[test]
fn only_protocol_mismatch_is_incompatible() {
    let report = |protocol: Option<u32>| {
        let mut reply = serde_json::json!({
            "version":"0.3.8", "milestone":"preview",
            "indexed_feeds":0, "indexed_items":0, "active_mounts":0
        });
        if let Some(version) = protocol {
            reply["protocol_version"] = version.into();
        }
        report_from_service(Some(serde_json::to_vec(&reply).unwrap()))
    };
    let matching = report(Some(1));
    assert!(matching.contains("cirroved: 0.3.8 (status protocol 1)"));
    assert!(!matching.contains("incompatible"));
    for protocol in [None, Some(2)] {
        let text = report(protocol);
        assert!(text.contains("incompatible status protocol"));
        assert!(text.contains("expected 1"));
        assert!(text.contains("indexed_items"));
    }
}

fn bounded_report(script: &str, fixture: &[u8]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("journalctl");
    fs::write(&journal, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&journal, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(dir.path().join("fixture"), fixture).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_cirrove"))
        .current_dir(dir.path())
        .env("PATH", dir.path())
        .args(["diagnose", "--socket", "absent.sock", "--out", "report"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let report = fs::read_to_string(dir.path().join("report")).unwrap();
    assert!(report.contains("cirroved: not reachable"));
    report
}

#[test]
fn journal_limit_includes_exactly_one_mib_and_discards_overflow() {
    let mut bytes = b"service available\n".to_vec();
    bytes.resize(1024 * 1024, b' ');
    let script = "exec /bin/cat fixture";
    assert!(bounded_report(script, &bytes).contains("service available"));
    bytes.push(b'x');
    let report = bounded_report(script, &bytes);
    assert!(report.contains("journal exceeded 1 MiB"));
    assert!(report.contains("--since"));
    assert!(!report.contains("service available"));
}

#[test]
fn journal_limit_covers_wait_after_stdout_closes() {
    let report = bounded_report("echo PRIVATE; exec 1>&-; exec /bin/sleep 8", &[]);
    assert!(report.contains("journalctl timed out"));
    assert!(!report.contains("PRIVATE"));
}

#[test]
fn journal_limit_covers_stalled_read() {
    let report = bounded_report("echo PRIVATE; exec /bin/sleep 8", &[]);
    assert!(report.contains("journalctl timed out"));
    assert!(!report.contains("PRIVATE"));
}

#[test]
fn journal_redaction_preserves_systemd_units_and_sqlite_context_after_paths() {
    let fixture = b"mount /home/alice/Cloud failed for cirroved.service\n\
                    /home/alice/state while opening metadata.db: locked\n\
                    open /home/alice/Letter to LawyerMarker.docx failed\n";
    let report = bounded_report("exec /bin/cat fixture", fixture);
    for gone in ["alice", "Cloud", "Letter", "LawyerMarker"] {
        assert!(
            !report.contains(gone),
            "{gone:?} survived in report:\n{report}"
        );
    }
    for kept in [
        "mount <path> failed for cirroved.service",
        "<path> while opening metadata.db: locked",
        "open <path> failed",
    ] {
        assert!(
            report.contains(kept),
            "{kept:?} missing from report:\n{report}"
        );
    }
}
