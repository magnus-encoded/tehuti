#[cfg(test)]
mod update_restart {
    use tehuti_core::update::{Outcome, ReleaseInfo, UpdateState};

    fn release(installed: Option<&str>) -> ReleaseInfo {
        ReleaseInfo {
            installed: installed.map(str::to_owned),
            previous: Some("v0.148.1".into()),
            available: Some("v0.149.0".into()),
        }
    }

    #[test]
    fn restart_is_ready_after_an_install_when_the_start_had_no_version() {
        let mut state = UpdateState::default();
        state.set_info(release(None));
        assert!(!state.restart_ready());
        state.set_info(release(None));
        state.finish(Outcome::Updated {
            installed: Some("v0.149.0".into()),
            previous: Some("v0.148.2".into()),
        });
        state.set_info(release(Some("v0.149.0")));
        assert!(
            state.restart_ready(),
            "the installed binary is not the one running"
        );
    }

    #[test]
    fn restart_waits_while_an_update_or_rollback_runs() {
        let mut state = UpdateState::default();
        state.set_info(release(Some("v0.148.2")));
        state.finish(Outcome::Updated {
            installed: Some("v0.149.0".into()),
            previous: Some("v0.148.2".into()),
        });
        assert!(state.restart_ready());
        assert!(state.start_running());
        assert!(!state.restart_ready(), "the binaries are still being swapped");
        state.finish(Outcome::RolledBack {
            installed: Some("v0.148.2".into()),
            previous: Some("v0.149.0".into()),
        });
        assert!(!state.restart_ready(), "the running version is installed again");
    }
}
