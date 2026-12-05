#[cfg(test)]
mod tests {
    //! The Record opt-in is separate from ordinary button mappings.
    use tehuti_protocol::parse_context;

    #[test]
    fn record_requires_force_and_a_valid_app_alternative() {
        for (pad, message) in [
            (
                "record_action = { keys = 'ctrl+shift+d' }\npush_to_talk = ['paddle_1']",
                "force = true",
            ),
            (
                "record_action = { keys = 'ctrl+shift+d', force = true }",
                "explicit pad.push_to_talk",
            ),
            (
                "record_action = { keys = 'ctrl+shift+d', force = true }\npush_to_talk = ['record', 'select']",
                "cannot contain Record",
            ),
            (
                "record_action = { keys = 'ctrl+shift+d', force = true }\npush_to_talk = []",
                "needs buttons",
            ),
            (
                "record_action = { keys = 'ctrl+shift+d', force = true }\npush_to_talk = ['south']",
                "single pad.push_to_talk",
            ),
        ] {
            let source = format!("app_id = 'fixture'\n[pad]\n{pad}");
            assert!(parse_context(&source).unwrap_err().contains(message));
        }
        assert!(
            parse_context("app_id = 'fixture'\n[buttons]\nrecord = { key = 'd' }")
                .unwrap_err()
                .contains("buttons.record is reserved")
        );
    }

    #[test]
    fn record_action_and_its_alternative_are_visible_in_the_app_ticker() {
        use tehuti_core::{
            Level,
            ticker::{self, PadFamily},
        };
        let context = parse_context("app_id = 'fixture'\n[pad]\nrecord_action = { keys = 'ctrl+shift+d', force = true }\npush_to_talk = ['paddle_1']").unwrap();
        let shown: Vec<_> = ticker::entries(&[context], Some("fixture"), PadFamily::Letters, Level::App)
            .iter()
            .map(|entry| entry.text(|_| true))
            .collect();
        assert!(
            shown
                .iter()
                .any(|entry| entry.contains("Ctrl") && entry.contains("Shift") && entry.contains("[D]")),
            "{shown:?}"
        );
        assert!(shown.iter().any(|entry| entry == "P1 -> 🎤"), "{shown:?}");
    }
}
