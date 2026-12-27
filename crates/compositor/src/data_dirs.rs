use std::path::PathBuf;

#[expect(
    clippy::redundant_pub_crate,
    reason = "unreachable_pub requires crate visibility for this shared internal function"
)]
pub(crate) fn directories() -> Vec<PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    let root = std::env::var_os("TEHUTI_TEST_DATA_ROOT").map_or_else(|| PathBuf::from("/"), PathBuf::from);
    let system = std::env::var_os("XDG_DATA_DIRS")
        .filter(|value| !value.is_empty())
        .map_or_else(
            || vec![root.join("usr/local/share"), root.join("usr/share")],
            |value| std::env::split_paths(&value).collect(),
        );
    let packages = home
        .as_ref()
        .map(|data| data.join("flatpak/exports/share"))
        .into_iter()
        .chain([
            root.join("var/lib/flatpak/exports/share"),
            root.join("var/lib/snapd/desktop"),
        ]);
    ordered(home, system, packages)
}

fn ordered(
    user: Option<PathBuf>,
    system: Vec<PathBuf>,
    packages: impl IntoIterator<Item = PathBuf>,
) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    for directory in user.into_iter().chain(system).chain(packages) {
        if !directory.as_os_str().is_empty() && !directories.contains(&directory) {
            directories.push(directory);
        }
    }
    directories
}
