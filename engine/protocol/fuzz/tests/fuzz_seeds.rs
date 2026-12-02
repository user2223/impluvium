// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! The seed corpus is the checked-in negative and vector corpus.

use impluvium_protocol::limits::MessageKind;
use impluvium_protocol_fuzz::{
    case::Input,
    corpus::{self, MAX_INPUT},
};

#[test]
fn seeds_come_from_the_negative_corpus() {
    let seeds = corpus::all_seeds(MAX_INPUT).expect("seeds");
    let count = |input| seeds.iter().filter(|case| case.input == input).count();
    assert!(
        count(Input::Binary) > 1_500,
        "binary {}",
        count(Input::Binary)
    );
    assert!(count(Input::Json) > 400, "json {}", count(Input::Json));
    assert!(
        count(Input::Envelope) > 30,
        "envelope {}",
        count(Input::Envelope)
    );
    assert!(
        count(Input::Payload) > 10,
        "payload {}",
        count(Input::Payload)
    );
    assert!(count(Input::Text) >= 10);
    assert!(seeds.iter().all(|case| case.payload.len() <= MAX_INPUT));
}

/// For each family named by the plan, one corpus case with inline bytes must
/// arrive in the seed list with the right class, message and bytes.
#[test]
fn every_named_family_reaches_the_seed_list() {
    let seeds = corpus::all_seeds(MAX_INPUT).expect("seeds");
    let index = std::fs::read_to_string(corpus::testdata_dir().join("INDEX.json")).unwrap();
    let index: serde_json::Value = serde_json::from_str(&index).unwrap();
    let mut found: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    let words = ["duplicate", "truncat", "oneof", "alias", "wrong", "unknown"];
    for group in index["groups"].as_array().unwrap() {
        let file = group["file"].as_str().unwrap();
        if !(file.starts_with("profile-") || file == "diagnostic-profile.json") {
            continue;
        }
        let text = std::fs::read_to_string(corpus::testdata_dir().join(file)).unwrap();
        let shard: serde_json::Value = serde_json::from_str(&text).unwrap();
        for case in shard["cases"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let input = &case["input"];
            let Some(kind) = input["message"].as_str().and_then(MessageKind::from_name) else {
                continue;
            };
            for (key, class) in [("wireHex", Input::Binary), ("rawJsonHex", Input::Json)] {
                let Some(bytes) = input[key].as_str().map(|h| hex::decode(h).unwrap()) else {
                    continue;
                };
                for word in words.iter().filter(|word| id.contains(**word)) {
                    assert!(
                        seeds
                            .iter()
                            .any(|s| s.input == class && s.kind == kind && s.payload == bytes),
                        "{id} is missing from the seed list"
                    );
                    *found.entry(*word).or_default() += 1;
                }
            }
        }
    }
    for word in words {
        assert!(
            found.get(word).copied().unwrap_or(0) > 0,
            "no inline corpus case named like {word}"
        );
    }
}

#[test]
fn the_input_bound_applies_to_every_seed() {
    let seeds = corpus::all_seeds(1).expect("seeds");
    assert!(!seeds.is_empty());
    assert!(seeds.iter().all(|case| case.payload.len() <= 1));
}
