use proptest::prelude::*;

pub(super) fn unmapped_phrase(phrases: impl Strategy<Value = String>) -> impl Strategy<Value = String> {
    phrases.prop_filter("the core acts on this phrase without a context", |phrase| {
        tehuti_core::speech_falls_through(&tehuti_core::State::default(), phrase)
    })
}
