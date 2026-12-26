//! Bounded regressions for the JSON dependency used by configuration and state
//! parsing. These do not invoke providers or read any real user files.

use serde_json::Value;
use std::collections::BTreeMap;

#[test]
fn nested_private_raw_value_is_rejected_without_recursive_reparsing() {
    // RUSTSEC-2026-0650: axum enables serde_json's raw_value feature. Two tiny
    // layers exercise the guard without a stack-exhaustion payload. The escaped
    // key must not bypass the same check.
    for inner in [
        r#"{"$serde_json::private::RawValue":"1"}"#,
        r#"{"\u0024serde_json::private::RawValue":"1"}"#,
    ] {
        let quoted = serde_json::to_string(inner).unwrap();
        let input = format!(r#"{{"$serde_json::private::RawValue":{quoted}}}"#);
        for error in [
            serde_json::from_str::<Value>(&input).unwrap_err(),
            serde_json::from_slice::<Value>(input.as_bytes()).unwrap_err(),
            serde_json::from_reader::<_, Value>(input.as_bytes()).unwrap_err(),
        ] {
            assert!(error
                .to_string()
                .contains("unsupported nesting of RawValue"));
        }
    }
}

#[test]
fn excessive_ordinary_json_nesting_is_still_rejected() {
    // Just beyond the normal 128-layer limit, not a crash-sized fixture.
    let input = format!("{}0{}", "[".repeat(130), "]".repeat(130));
    for error in [
        serde_json::from_str::<Value>(&input).unwrap_err(),
        serde_json::from_slice::<Value>(input.as_bytes()).unwrap_err(),
        serde_json::from_reader::<_, Value>(input.as_bytes()).unwrap_err(),
    ] {
        assert!(error.to_string().contains("recursion limit exceeded"));
    }
}

#[test]
fn ordinary_json_and_private_token_as_data_remain_unchanged() {
    // A private token after an ordinary first key remains regular object data;
    // a token inside a string must also remain text, not parsed JSON.
    let input = r#"{"label":"休息","$serde_json::private::RawValue":"[[1]]","text":"$serde_json::private::RawValue","nested":[true,null,{"count":2}]}"#;
    for value in [
        serde_json::from_str::<Value>(input).unwrap(),
        serde_json::from_slice::<Value>(input.as_bytes()).unwrap(),
        serde_json::from_reader::<_, Value>(input.as_bytes()).unwrap(),
    ] {
        assert_eq!(value["label"], "休息");
        assert_eq!(value["$serde_json::private::RawValue"], "[[1]]");
        assert_eq!(value["text"], "$serde_json::private::RawValue");
        assert_eq!(
            value["nested"],
            serde_json::json!([true, null, {"count": 2}])
        );
    }
}

#[test]
fn invalid_boolean_map_keys_keep_complete_utf8_error_messages() {
    // RUSTSEC-2026-0659: check two-, three-, and four-byte leading characters,
    // plus ASCII and empty-key controls through each public text input form.
    for key in ["éx", "中文", "🙂x", "yes", ""] {
        let quoted = serde_json::to_string(key).unwrap();
        let input = format!("{{{quoted}:1}}");
        for error in [
            serde_json::from_str::<BTreeMap<bool, u32>>(&input).unwrap_err(),
            serde_json::from_slice::<BTreeMap<bool, u32>>(input.as_bytes()).unwrap_err(),
            serde_json::from_reader::<_, BTreeMap<bool, u32>>(input.as_bytes()).unwrap_err(),
        ] {
            let message = error.to_string();
            // Validate the bytes before other string operations or formatting
            // the error: the vulnerable version could construct invalid UTF-8.
            let valid_message = std::str::from_utf8(message.as_bytes())
                .expect("JSON parse errors must contain valid UTF-8");
            assert!(valid_message.contains(&format!("{key:?}")));
            assert!(valid_message.contains("expected a boolean"));
        }
    }
}

#[test]
fn legitimate_boolean_map_keys_still_parse() {
    let input = r#"{"true":3,"false":5}"#;
    let expected = BTreeMap::from([(true, 3_u32), (false, 5_u32)]);
    for value in [
        serde_json::from_str::<BTreeMap<bool, u32>>(input).unwrap(),
        serde_json::from_slice::<BTreeMap<bool, u32>>(input.as_bytes()).unwrap(),
        serde_json::from_reader::<_, BTreeMap<bool, u32>>(input.as_bytes()).unwrap(),
    ] {
        assert_eq!(value, expected);
    }
}
