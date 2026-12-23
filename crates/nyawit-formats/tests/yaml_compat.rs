//! YAML format compatibility after replacing the deprecated `serde_yaml`
//! with the maintained `serde_yaml_bw` fork.
//!
//! The contract these tests pin: files Bruno and earlier Nyawit API
//! versions wrote stay readable with the same values, and what Nyawit API
//! writes stays plain YAML that re-reads to the same value (so Bruno can
//! read it back). Two deliberate tightenings are pinned too: duplicate
//! mapping keys and custom tags are errors instead of being silently
//! resolved — Bruno's own YAML parser rejects duplicate keys as well.

use serde_json::{Value, json};

fn parse(text: &str) -> Value {
    serde_yaml_bw::from_str(text).expect("valid YAML")
}

#[test]
fn every_sample_collection_file_round_trips() {
    fn collect(dir: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, files);
            } else if path.extension().is_some_and(|ext| ext == "yml") {
                files.push(path);
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Sampel");
    let mut files = Vec::new();
    collect(&root, &mut files);
    assert!(files.len() > 50, "the sample corpus is present");
    for file in &files {
        let text = std::fs::read_to_string(file).expect("sample reads");
        let value: Value = serde_yaml_bw::from_str(&text)
            .unwrap_or_else(|e| panic!("{} no longer parses: {e}", file.display()));
        let written = serde_yaml_bw::to_string(&value).expect("serializes");
        let back: Value = serde_yaml_bw::from_str(&written)
            .unwrap_or_else(|e| panic!("{} rewrite does not parse: {e}", file.display()));
        assert_eq!(back, value, "{} changed value on rewrite", file.display());
        let rewritten = serde_yaml_bw::to_string(&back).expect("serializes");
        assert_eq!(
            rewritten,
            written,
            "{} rewrite is not byte-stable",
            file.display()
        );
    }
}

#[test]
fn scalar_resolution_matches_the_old_parser() {
    // YAML 1.2 core schema, as `serde_yaml` resolved it: only true/false
    // are booleans, `yes`/`on` stay strings, timestamps stay strings,
    // leading-zero numbers stay strings, 0o/0x are numbers.
    let value = parse(
        "a: 1\nb: yes\nc: on\nd: true\ne: ~\nf: null\ng: 0o17\nh: 0x1F\n\
         i: 1_000\nj: 1.50\nk: 2026-12-23\nl: '0123'\nm: 0123\nn: .inf\n",
    );
    assert_eq!(
        value,
        json!({
            "a": 1, "b": "yes", "c": "on", "d": true, "e": null, "f": null,
            "g": 15, "h": 31, "i": "1_000", "j": 1.5, "k": "2026-12-23",
            "l": "0123", "m": "0123", "n": null,
        })
    );
}

#[test]
fn anchors_aliases_and_merge_keys_read_as_before() {
    let value = parse(
        "base: &b {x: 1, y: 2}\n\
         copy: *b\n\
         derived:\n  <<: *b\n  y: 3\n",
    );
    assert_eq!(value["copy"], json!({"x": 1, "y": 2}));
    // The merge key is not expanded, exactly as the old parser left it:
    // Bruno files Nyawit API wrote never contain `<<`, and a hand-written
    // one keeps its literal shape instead of changing meaning.
    assert_eq!(value["derived"]["<<"], json!({"x": 1, "y": 2}));
    assert_eq!(value["derived"]["y"], json!(3));
}

#[test]
fn duplicate_keys_and_custom_tags_are_errors() {
    assert!(
        serde_yaml_bw::from_str::<Value>("a: 1\na: 2\n").is_err(),
        "duplicate keys are refused instead of last-wins"
    );
    assert!(
        serde_yaml_bw::from_str::<Value>("a: !custom hi\n").is_err(),
        "custom tags are refused"
    );
    assert!(
        serde_yaml_bw::from_str::<Value>("a: &a {self: *a}\n").is_err(),
        "recursive aliases are refused"
    );
}

#[test]
fn strings_that_look_like_other_scalars_round_trip() {
    let value = json!({
        "name": "x: y",
        "yes": "yes",
        "numstr": "0123",
        "nullstr": "null",
        "tpl": "{{token}}",
        "url": "https://example.com/?a=1&b=2",
        "hash": "#comment",
        "lead": " leading",
        "empty": "",
        "multi": "line one\nline two",
        "unicode": "sawit 🌴 hutan",
        "star": "*alias",
        "amp": "&anchor",
    });
    let written = serde_yaml_bw::to_string(&value).expect("serializes");
    assert_eq!(parse(&written), value, "written form:\n{written}");
}

#[test]
fn a_bruno_shaped_request_reads_and_round_trips() {
    let text = "\
info:
  name: Echo GET
  type: http
  seq: 3
http:
  method: GET
  url: '{{url}}echo'
  auth: inherit
  headers:
    - name: Accept
      value: application/json
  body:
    type: json
    data: '{\"id\": 1}'
settings:
  encodeUrl: true
  timeout: 0
";
    let value = parse(text);
    assert_eq!(value["info"]["name"], json!("Echo GET"));
    assert_eq!(value["http"]["url"], json!("{{url}}echo"));
    assert_eq!(
        value["http"]["headers"][0]["value"],
        json!("application/json")
    );
    let written = serde_yaml_bw::to_string(&value).expect("serializes");
    assert_eq!(parse(&written), value);
}

#[test]
fn a_large_document_stays_within_the_parser_budget() {
    // The replacement parser pre-scans with a resource budget; a big but
    // ordinary collection document must not trip it.
    let mut text = String::new();
    for i in 0..5_000 {
        text.push_str(&format!(
            "- name: request-{i}\n  method: GET\n  url: https://example.com/{i}\n"
        ));
    }
    let value = parse(&text);
    assert_eq!(value.as_array().map(Vec::len), Some(5_000));
}
