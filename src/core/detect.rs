//! Stack detection in existing projects.
//!
//! Used by `skap clone` to pick a sensible template when a `.skap.toml`
//! is not present in the cloned repository, and by `skap doctor` to
//! sanity-check registered projects.
//!
//! The order of checks matters – more specific signals are tested first.

use std::path::Path;

use crate::core::docker::has_compose;

/// Return the name of the closest matching built-in template, or `None`
/// if no recognisable stack was detected.
pub fn detect_stack(path: &Path) -> Option<&'static str> {
    // Next.js – distinctive config files.
    if path.join("next.config.js").exists()
        || path.join("next.config.ts").exists()
        || path.join("next.config.mjs").exists()
    {
        return Some("next");
    }

    // Vite-based React / Vue / Svelte.
    if path.join("vite.config.ts").exists() || path.join("vite.config.js").exists() {
        // Try to differentiate by package.json content if present.
        if let Ok(pkg) = std::fs::read_to_string(path.join("package.json")) {
            if pkg.contains("\"vue\"") {
                return Some("vue");
            }
            if pkg.contains("\"svelte\"") {
                return Some("svelte");
            }
        }
        return Some("react");
    }

    if path.join("nuxt.config.ts").exists() || path.join("nuxt.config.js").exists() {
        return Some("vue");
    }
    if path.join("svelte.config.js").exists() {
        return Some("svelte");
    }

    // Python.
    if path.join("requirements.txt").exists() || path.join("pyproject.toml").exists() {
        if path.join("manage.py").exists() {
            return Some("django");
        }
        return Some("fastapi");
    }

    // Rust.
    if path.join("Cargo.toml").exists() {
        // If a `Dockerfile` exists assume axum-style server, else CLI.
        if path.join("Dockerfile").exists() {
            return Some("axum");
        }
        return Some("rust-cli");
    }

    // Go.
    if path.join("go.mod").exists() {
        if path.join("Dockerfile").exists() {
            return Some("go-api");
        }
        return Some("go-cli");
    }

    // Plain Node project.
    if path.join("package.json").exists() {
        return Some("express");
    }

    // Last resort: just docker.
    if has_compose(path) {
        return Some("docker-only");
    }

    None
}
