pub fn local(path: &std::path::Path) -> opensoft_open_profiler_catalog::LocalStore {
    opensoft_open_profiler_catalog::LocalStore::new(
        path,
        &path.join("claude"),
        &path.join("codex"),
        "managed",
    )
}
