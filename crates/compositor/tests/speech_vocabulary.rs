//! Vocabulary discovery uses isolated files, without a model or microphone.
#![cfg(test)]

use tehuti::speech_vocabulary::prompt;
use tehuti_protocol::parse_context;

fn assert_settings_phrases(words: &str) {
    assert!(words.contains("Pop the hood"), "{words}");
    assert!(words.split_whitespace().any(|word| word == "settings"), "{words}");
}

#[test]
fn capture_prompt_includes_settings_phrases() {
    assert_settings_phrases(&prompt(&[], None, ""));
}

#[test]
fn capture_prompt_keeps_settings_phrases_within_the_word_cap() {
    let phrase = vec!["word"; 110].join(" ");
    let long = parse_context(&format!(
        "app_id = '*'\n[buttons]\n[speech]\n'{phrase}' = {{ key = 'enter' }}"
    ))
    .unwrap();
    let words = prompt(&[long], None, "");
    assert_settings_phrases(&words);
    assert_eq!(words.split_whitespace().count(), 100);
}

mod speech_vocabulary {
    use tehuti::speech_vocabulary;
    use tehuti_protocol::parse_context;

    #[test]
    fn remote_prompt_keeps_full_commands_without_bare_verbs() {
        let context = parse_context("app_id = '*'\n[buttons]\n[speech]\n'type' = { text_after = true }\n'Open Orchid' = { key = 'enter' }").unwrap();
        assert_eq!(
            speech_vocabulary::prompt(&[context], None, ""),
            "Pop the hood settings Open Orchid"
        );
    }

    #[test]
    fn prompt_uses_focused_actions_then_global_without_aliases_or_other_contexts() {
        let contexts = vec![
            parse_context("app_id = '*'\n[buttons]\n[speech]\n'Global' = { key = 'enter' }").unwrap(),
            parse_context("app_id = 'game'\nlabel = 'Mimiron'\n[buttons]\n[speech]\n'Yell' = { text = '/y ' }\n'Chat with yell' = { text = '/y ' }").unwrap(),
            parse_context("app_id = 'editor'\n[buttons]\n[speech]\n'Edit' = { key = 'escape' }").unwrap(),
        ];
        assert_eq!(
            speech_vocabulary::prompt(&contexts, Some("game"), ""),
            "Pop the hood settings Chat with yell Global"
        );
        assert_eq!(
            speech_vocabulary::prompt(&contexts, None, ""),
            "Pop the hood settings Global"
        );
        assert_eq!(
            speech_vocabulary::prompt(&contexts, Some("editor"), ""),
            "Pop the hood settings Edit Global"
        );
    }

    #[test]
    fn vocabulary_contains_phrases_user_words_projects_skills_and_desktop_names() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::write(root.join("vocabulary.txt"), "# names\nOrchid\n\nAtlas\nOrchid\n").unwrap();
        std::fs::create_dir_all(root.join("Projects/Bluebird")).unwrap();
        std::fs::write(root.join("Projects/not-a-project"), "").unwrap();
        std::fs::create_dir_all(root.join("skills/review-code")).unwrap();
        std::fs::create_dir_all(root.join("data/applications/tools")).unwrap();
        std::fs::write(root.join("data/applications/tools/browser.desktop"),
            "[Desktop Entry]\nType=Application\nName=Web Navigator\nGenericName=Web Browser\nName[de]=Ignored\n[Desktop Action New]\nName=Ignored Action\n").unwrap();
        let contexts = vec![parse_context("app_id = '*'\n[buttons]\n[speech]\n'Open browser' = { key = 'enter' }\n'Invoke review-code' = { text = '/review-code ' }").unwrap()];
        let words = speech_vocabulary::read(
            &contexts,
            root,
            &root.join("Projects"),
            &[root.join("skills")],
            &[root.join("data")],
        );
        for expected in [
            "Open browser",
            "Orchid",
            "Atlas",
            "Bluebird",
            "review-code",
            "Web Navigator",
            "Web Browser",
        ] {
            assert!(words.iter().any(|word| word == expected), "missing {expected}");
        }
        for excluded in ["not-a-project", "Ignored", "Ignored Action", "# names"] {
            assert!(
                !words.iter().any(|word| word == excluded),
                "unexpected {excluded}"
            );
        }
        assert_eq!(words.iter().filter(|word| *word == "Orchid").count(), 1);
        let empty = speech_vocabulary::read(&[], &root.join("missing"), &root.join("missing"), &[], &[]);
        assert_eq!(empty, Vec::<String>::new());
    }
    #[test]
    fn generic_project_command_resolves_folder_names_and_quotes_the_path() {
        use tehuti_protocol::{Action, Text};
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::create_dir(root.join("Bluebird")).unwrap();
        std::fs::create_dir(root.join("builder's kit")).unwrap();
        let mut contexts = vec![parse_context("app_id = 'terminal'\n[buttons]\n[speech]\n'Work on <project>' = { text = 'cd -- {project}' }").unwrap()];
        speech_vocabulary::configure_projects(&mut contexts, root);
        assert_eq!(
            contexts[0].speech_action("Work on blue bird."),
            Some(Action::Text {
                text: Text::new(format!("cd -- '{}'", root.join("Bluebird").display())).unwrap(),
            })
        );
        assert_eq!(
            contexts[0].speech_action("Work on bluebrd."),
            Some(Action::Text {
                text: Text::new(format!("cd -- '{}'", root.join("Bluebird").display())).unwrap(),
            })
        );
        assert_eq!(
            contexts[0].speech_action("Work on builder's kit."),
            Some(Action::Text {
                text: Text::new(format!(
                    "cd -- '{}'",
                    root.join("builder's kit")
                        .display()
                        .to_string()
                        .replace('\'', "'\\''")
                ))
                .unwrap(),
            })
        );
        assert_eq!(contexts[0].speech_action("Work on missing."), None);
        std::fs::create_dir(root.join("Bluebord")).unwrap();
        speech_vocabulary::configure_projects(&mut contexts, root);
        assert_eq!(contexts[0].speech_action("Work on bluebrd."), None);
    }
}
