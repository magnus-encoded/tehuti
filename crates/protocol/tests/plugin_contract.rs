//! Examples and rejection rules from the plugin author guide.

#[cfg(test)]
mod contract {

    use tehuti_protocol::{Message, parse_message};

    #[test]
    fn pinned_verbs_reject_unsupported_locales_and_invalid_hints() {
        for entry in [
            serde_json::json!({"word":"orion","locale":"xx"}),
            serde_json::json!({"word":"orion","locale":"en-US"}),
            serde_json::json!({"word":"orion","locale":"EN"}),
            serde_json::json!({"word":"orion","locale":"en","hints":vec!["chat";17]}),
            serde_json::json!({"word":"orion","locale":"en","hints":["bad\0hint"]}),
            serde_json::json!({"word":"two words","locale":"en"}),
            serde_json::json!({"word":"orion","locale":"en","extra":true}),
            serde_json::json!({"word":"orion","hints":[]}),
        ] {
            let notice = serde_json::json!({"jsonrpc":"2.0","method":"verbs","params":{"verbs":[entry]}});
            assert!(
                parse_message(&serde_json::to_vec(&notice).unwrap()).is_err(),
                "{entry}"
            );
            let manifest = serde_json::json!({"kind":"verb","verbs":[entry],"executable":"./verb","app_ids":[],"events":["speech"],"start":"always","permissions":["text"]});
            assert!(
                tehuti_protocol::parse_manifest(&serde_json::to_vec(&manifest).unwrap()).is_err(),
                "{entry}"
            );
        }
        let notice = serde_json::json!({"jsonrpc":"2.0","method":"verbs","params":{"verbs":[{"word":"orion","locale":"en","hints":vec!["chat";16]}]}});
        assert!(parse_message(&serde_json::to_vec(&notice).unwrap()).is_ok());
    }

    #[test]
    fn pinned_verbs_round_trip_in_notices_requests_and_manifests() {
        for value in [
            serde_json::json!({"jsonrpc":"2.0","method":"verbs","params":{"verbs":["ada",{"word":"orion","locale":"en","hints":["chat","channel"]}]}}),
            serde_json::json!({"jsonrpc":"2.0","id":3,"method":"verb","params":{"verb":"orion","locale":"en","text":"chat with say"}}),
            serde_json::json!({"jsonrpc":"2.0","id":3,"method":"verb","params":{"verb":"ada","text":"hello"}}),
        ] {
            let parsed = parse_message(&serde_json::to_vec(&value).unwrap()).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), value);
        }
        let manifest = br#"{"kind":"verb","verbs":["ada",{"word":"orion","locale":"en","hints":["chat"]}],"executable":"./verb","app_ids":[],"events":["speech"],"start":"always","permissions":["text"]}"#;
        assert!(tehuti_protocol::parse_manifest(manifest).is_ok());
    }

    #[test]
    fn every_transcript_line_is_a_valid_protocol_message() {
        let guide = include_str!("../../../docs/protocol/README.md");
        let mut lines = 0;
        for row in guide
            .lines()
            .filter(|line| line.starts_with("| Core →") || line.starts_with("| Plugin →"))
        {
            let source = row.split('`').nth(1).unwrap();
            let _message = parse_message(source.as_bytes()).unwrap();
            lines += 1;
        }
        assert_eq!(lines, 9);
    }

    #[test]
    fn plugin_sequence_actions_validate_step_bounds_at_the_message_boundary() {
        use tehuti_protocol::{MAX_SEQUENCE_STEPS, SequenceSteps};

        for (count, valid) in [(0, false), (1, true), (MAX_SEQUENCE_STEPS, true), (33, false)] {
            let steps = vec![serde_json::json!({"key": "b", "mods": ["ctrl"]}); count];
            let message = serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": [{"type": "sequence", "steps": steps}],
            });
            let bytes = serde_json::to_vec(&message).unwrap();
            let decoded = parse_message(&bytes);
            assert_eq!(decoded.is_ok(), valid, "{count} steps");
            if let Ok(decoded) = decoded {
                assert_eq!(serde_json::to_value(decoded).unwrap(), message);
            }

            let typed_steps = vec![
                tehuti_protocol::SequenceStep::Key {
                    key: tehuti_protocol::KeyName::B,
                    mods: vec![],
                };
                count
            ];
            assert_eq!(SequenceSteps::try_from(typed_steps).is_ok(), valid);
        }
    }

    #[test]
    fn unknown_methods_and_invalid_values_are_rejected() {
        for source in [
            r#"{"jsonrpc":"2.0","id":1,"method":"unknown","params":{}}"#,
            r#"[{"jsonrpc":"2.0","id":1,"result":[]}]"#,
            r#"{"jsonrpc":"2.0","id":"1","result":[]}"#,
            r#"{"jsonrpc":"2.0","id":-1,"result":[]}"#,
            r#"{"jsonrpc":"2.0","id":1.5,"result":[]}"#,
            r#"{"jsonrpc":"2.0","method":"focus","params":{"app_id":null,"title":null}}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":[{"type":"text","text":"\u0000"}]}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":[{"type":"text","text":{"entry":"mail"}}]}"#,
        ] {
            assert!(parse_message(source.as_bytes()).is_err(), "{source}");
        }
    }

    #[test]
    fn error_responses_accept_standard_fields_and_reject_invalid_shapes() {
        for source in [
            r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32601,"message":"unknown"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":42,"message":"","data":{"detail":null}}}"#,
        ] {
            let message = parse_message(source.as_bytes()).unwrap();
            assert!(matches!(message, Message::Error(_)));
            assert_eq!(
                parse_message(&serde_json::to_vec(&message).unwrap()).unwrap(),
                message
            );
        }
        for source in [
            r#"{"jsonrpc":"2.0","id":1,"result":[],"error":{"code":-32601,"message":"unknown"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":1.5,"message":"unknown"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":1}}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":1,"message":"unknown","extra":true}}"#,
        ] {
            assert!(parse_message(source.as_bytes()).is_err(), "{source}");
        }
    }

    #[test]
    fn empty_text_and_unsigned_integer_ids_are_valid() {
        for source in [
            r#"{"jsonrpc":"2.0","id":18446744073709551615,"result":[{"type":"text","text":""}]}"#,
            r#"{"jsonrpc":"2.0","id":null,"method":"actions","params":{"actions":[]}}"#,
        ] {
            assert!(parse_message(source.as_bytes()).is_ok(), "{source}");
        }
        assert!(matches!(
            parse_message(br#"{"jsonrpc":"2.0","id":0,"result":[]}"#).unwrap(),
            Message::Response(_)
        ));
    }

    #[test]
    fn pad_overrides_and_status_are_notices_with_checked_values() {
        for line in [
            r#"{"jsonrpc":"2.0","method":"pad_overrides","params":{"overrides":[{"button":"south","held":["left_bumper"]}]}}"#,
            r#"{"jsonrpc":"2.0","method":"pad_overrides","params":{"overrides":[]}}"#,
            r#"{"jsonrpc":"2.0","method":"status","params":{"text":"Guild"}}"#,
            r#"{"jsonrpc":"2.0","method":"status","params":{"text":null}}"#,
        ] {
            assert!(parse_message(line.as_bytes()).is_ok(), "{line}");
        }
        let many = format!(
            r#"{{"jsonrpc":"2.0","method":"pad_overrides","params":{{"overrides":[{}]}}}}"#,
            vec![r#"{"button":"east"}"#; 65].join(",")
        );
        let long = format!(
            r#"{{"jsonrpc":"2.0","method":"status","params":{{"text":"{}"}}}}"#,
            "x".repeat(33)
        );
        for line in [
            r#"{"jsonrpc":"2.0","method":"pad_overrides","params":{"overrides":[{"button":"guide"}]}}"#,
            r#"{"jsonrpc":"2.0","method":"pad_overrides","params":{"overrides":[{"button":"east","held":["record"]}]}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"pad_overrides","params":{"overrides":[]}}"#,
            r#"{"jsonrpc":"2.0","method":"status","params":{"text":"a\nb"}}"#,
            many.as_str(),
            long.as_str(),
        ] {
            assert!(parse_message(line.as_bytes()).is_err(), "{line}");
        }
    }

    #[test]
    fn invoke_words_are_a_notice_of_slash_command_names() {
        let good = r#"{"jsonrpc":"2.0","method":"invoke.words","params":{"words":["usage","code-review"]}}"#;
        assert!(parse_message(good.as_bytes()).is_ok(), "{good}");
        let many = format!(
            r#"{{"jsonrpc":"2.0","method":"invoke.words","params":{{"words":[{}]}}}}"#,
            vec![r#""word""#; 129].join(",")
        );
        for line in [
            r#"{"jsonrpc":"2.0","method":"invoke.words","params":{"words":["Bad Word"]}}"#,
            r#"{"jsonrpc":"2.0","method":"invoke.words","params":{"words":["a--b"]}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"invoke.words","params":{"words":[]}}"#,
            many.as_str(),
        ] {
            assert!(parse_message(line.as_bytes()).is_err(), "{line}");
        }
    }

    #[test]
    fn speech_language_is_a_notice_of_a_lowercase_language_code() {
        let good = r#"{"jsonrpc":"2.0","method":"speech.language","params":{"language":"no"}}"#;
        assert!(parse_message(good.as_bytes()).is_ok(), "{good}");
        for line in [
            r#"{"jsonrpc":"2.0","method":"speech.language","params":{"language":"No"}}"#,
            r#"{"jsonrpc":"2.0","method":"speech.language","params":{"language":"n"}}"#,
            r#"{"jsonrpc":"2.0","method":"speech.language","params":{"language":"../etc"}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"speech.language","params":{"language":"no"}}"#,
        ] {
            assert!(parse_message(line.as_bytes()).is_err(), "{line}");
        }
    }
}
