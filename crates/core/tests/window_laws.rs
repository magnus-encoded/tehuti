#[cfg(test)]
mod window_laws {
    use proptest::prelude::*;
    use tehuti_core::windows::{Input, Windows};

    proptest! {
        #[test]
        fn membership_follows_arbitrary_lifecycle_sequences(
            events in prop::collection::vec((any::<bool>(), 0_u8..16), 0..300),
        ) {
            let mut windows = Windows::new();
            let mut existing = std::collections::HashSet::new();
            for (mapped, window) in events {
                if mapped {
                    let _inserted = existing.insert(window);
                    windows.step(Input::Map(window));
                } else {
                    let _removed = existing.remove(&window);
                    windows.step(Input::Unmap(window));
                }
                for candidate in 0..16 {
                    prop_assert_eq!(windows.contains(&candidate), existing.contains(&candidate));
                }
            }
        }
    }
}
