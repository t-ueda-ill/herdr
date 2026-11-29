//! The ssh machines the TUI lists beside this one, read from the same saved
//! catalog so another client shows the same machines.

/// One saved machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedMachine {
    pub label: String,
    /// An ssh destination: a `Host` alias, `user@host`, or `ssh://` URI.
    pub target: String,
    pub session: String,
}

fn enabled(profiles: Vec<crate::client::endpoint::SavedSshEndpoint>) -> Vec<SavedMachine> {
    profiles
        .into_iter()
        .filter(|profile| profile.enabled)
        .map(|profile| SavedMachine {
            label: profile.label,
            target: profile.target,
            session: profile.session,
        })
        .collect()
}

/// The enabled machines of the saved catalog; none when there is no
/// catalog yet.
pub fn saved() -> Result<Vec<SavedMachine>, String> {
    crate::client::endpoint::EndpointCatalog::load_profiles().map(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::endpoint::SavedSshEndpoint;

    #[test]
    fn only_enabled_profiles_are_machines() {
        let on = SavedSshEndpoint::new("Build", "ssh://dev@build.example", "agents").unwrap();
        let mut off = SavedSshEndpoint::new("Old", "old-box", "default").unwrap();
        off.enabled = false;
        assert_eq!(
            enabled(vec![on, off]),
            [SavedMachine {
                label: "Build".into(),
                target: "ssh://dev@build.example".into(),
                session: "agents".into(),
            }]
        );
    }
}
