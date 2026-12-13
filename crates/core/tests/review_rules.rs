#[cfg(test)]
mod review_rules {
    const FOUNDRYKIT_REVIEW_RULES_WORD_CAP: usize = 300;

    #[test]
    fn review_rules_fit_foundrykits_word_cap() {
        let review_rules = include_str!("../../../REVIEW.md");
        let words = review_rules.split_whitespace().count();
        assert!(
            words <= FOUNDRYKIT_REVIEW_RULES_WORD_CAP,
            "REVIEW.md has {words} words; `foundrykit check review-rules` (FK302) caps it at {FOUNDRYKIT_REVIEW_RULES_WORD_CAP}"
        );
    }
}
