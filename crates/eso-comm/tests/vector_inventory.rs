//! The reference files in `tests/data` are exactly the set the other tests
//! are written against. A file that is added, removed or renamed shows up
//! here, so that no vector sits in the directory without a test.

mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;

use common::{transcript, vector};

/// Every `.hex` case, by the test file that checks it.
const WIRE_VECTORS: [&str; 30] = [
    "ser-bool-false",
    "ser-bool-true",
    "ser-bool-vararray",
    "ser-double",
    "ser-enum",
    "ser-float",
    "ser-int16",
    "ser-int32",
    "ser-int32-neg",
    "ser-int32-vararray",
    "ser-int64",
    "ser-int8",
    "ser-optint32-vararray",
    "ser-optint32-vararray-empty",
    "ser-optint32-vararray-null",
    "ser-optstring-empty",
    "ser-optstring-null",
    "ser-optstring-present",
    "ser-optstring-vararray",
    "ser-string-ascii",
    "ser-string-nonascii",
    "ser-struct-broker-instanceid",
    "ser-struct-displaycontext",
    "ser-struct-displaycontext-null",
    "ser-struct-displaycontext-vararray",
    "ser-uint16",
    "ser-uint32",
    "ser-uint8",
    "ser-uint8-vararray",
    "ser-uuid",
];

const MESSAGE_VECTORS: [&str; 13] = [
    "msg-announce-feature",
    "msg-broker-ack",
    "msg-create-rrstub-keypanel",
    "msg-create-stub-broker",
    "msg-destroy-stub",
    "msg-drop",
    "msg-exit",
    "msg-init",
    "msg-proxy-alive",
    "msg-rrstub-created",
    "msg-set-feature",
    "msg-stub-created",
    "msg-stub-failed",
];

const CALL_VECTORS: [&str; 26] = [
    "call-agent-agentupdate",
    "call-agent-serviceupdate",
    "call-agent-serviceupdate-notregistered",
    "call-audiomanagement-fadetoconnection",
    "call-audiomanagement-releaseconnection",
    "call-audiomanagement-requestconnection",
    "call-audiomanagement-setnotification-all",
    "call-audiomanagement-setvolumelock",
    "call-broker-announce",
    "call-broker-lookupservice",
    "call-broker-registerservice",
    "call-broker-unregisterservice",
    "call-displaymanagement-declarecontexts",
    "call-displaymanagement-getextents",
    "call-displaymanagement-lockdisplay",
    "call-displaymanagement-setnotification-array",
    "call-displaymanagement-setopacity",
    "call-displaymanagement-setposition",
    "call-displaymanagement-switchcontext",
    "call-displaymanagement-unlockdisplay",
    "call-keypanel-clearnotification-all",
    "call-keypanel-clearnotification-array",
    "call-keypanel-setnotification-all",
    "call-keypanel-setnotification-array",
    "call-keypanel-setnotification-one",
    "call-keypanel-setrecognizerlanguage",
];

const NOTE_VECTORS: [&str; 15] = [
    "note-audiomanagement-errorconnection",
    "note-audiomanagement-fadedin",
    "note-audiomanagement-startconnection",
    "note-audiomanagement-stopconnection",
    "note-audiomanagement-updateamavailable",
    "note-displaymanagement-activecontext",
    "note-displaymanagement-getextents",
    "note-displaymanagement-lockdisplayresult",
    "note-displaymanagement-unlockdisplayresult",
    "note-keypanel-asyncexception",
    "note-keypanel-updateencoder",
    "note-keypanel-updategesture",
    "note-keypanel-updategesture-confirm",
    "note-keypanel-updategesture-release",
    "note-keypanel-updatekey",
];

const OTHER_FILES: [&str; 4] = [
    "MANIFEST.tsv",
    "README.md",
    "transcript-broker-link.txt",
    "transcript-two-agents.txt",
];

fn data_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
}

#[test]
fn the_data_directory_holds_exactly_the_tested_files() {
    let mut expected: BTreeSet<String> =
        OTHER_FILES.iter().map(|name| (*name).to_owned()).collect();
    for case in WIRE_VECTORS
        .iter()
        .chain(&MESSAGE_VECTORS)
        .chain(&CALL_VECTORS)
        .chain(&NOTE_VECTORS)
    {
        expected.insert(format!("{case}.hex"));
    }
    let found: BTreeSet<String> = std::fs::read_dir(data_dir())
        .expect("tests/data")
        .map(|entry| {
            entry
                .expect("directory entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(found, expected);
}

#[test]
fn every_vector_parses_and_matches_its_manifest_size() {
    let manifest = std::fs::read_to_string(data_dir().join("MANIFEST.tsv")).expect("MANIFEST.tsv");
    let mut listed = 0;
    for line in manifest.lines().skip(1) {
        let mut columns = line.split('\t');
        let file = columns.next().expect("file column");
        let bytes = columns.next().expect("bytes column");
        let Some(case) = file.strip_suffix(".hex") else {
            continue;
        };
        assert_eq!(
            vector(case).len(),
            bytes.parse::<usize>().expect("byte count"),
            "{case}"
        );
        listed += 1;
    }
    assert_eq!(listed, 84);
}

#[test]
fn every_test_data_file_is_ascii() {
    for entry in std::fs::read_dir(data_dir()).expect("tests/data") {
        let path = entry.expect("directory entry").path();
        let bytes = std::fs::read(&path).expect("readable file");
        assert!(bytes.is_ascii(), "{}", path.display());
    }
}

#[test]
fn transcripts_have_the_recorded_number_of_lines() {
    // 15 frames and two ends of stream; 13 frames.
    let two_agents = transcript("transcript-two-agents.txt");
    assert_eq!(two_agents.len(), 17);
    assert_eq!(
        two_agents
            .iter()
            .filter(|line| line.frame.is_none())
            .count(),
        2
    );
    assert!(two_agents
        .iter()
        .all(|line| matches!((line.from, line.to), (503, 507) | (507, 503))));
    let broker_link = transcript("transcript-broker-link.txt");
    assert_eq!(broker_link.len(), 13);
    assert!(broker_link
        .iter()
        .all(|line| matches!((line.from, line.to), (503, 100) | (100, 503))));
}
