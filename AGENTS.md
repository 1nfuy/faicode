# AGENTS.md

- Read SPEC.md before a task. One requirement at a time.
- Done = cargo test green. Not green — fix it yourself, don't call a human.
- DO NOT EDIT: SPEC.md, AGENTS.md, src/theme.rs. Do not weaken or delete existing tests (`#[cfg(test)]` modules in src/*.rs) without explicit user permission; adding new tests is allowed.
- No unwrap/expect outside tests. No blocking IO in async (filesystem/network/process IO); synchronous std::env and current_dir are allowed.
- Colors only in src/theme.rs. Cancellation through CancellationToken.
- If a requirement is unclear — stop and ask, don't guess.
