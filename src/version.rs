//! Version and build identity exposed in the UI and `--version`.
//!
//! `Cargo.toml` supplies the semantic version; `build.rs` supplies the Git
//! revision, the `git describe` label and a source digest for local builds.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VersionInfo<'a> {
    pub package: &'a str,
    pub revision: &'a str,
    pub describe: &'a str,
    pub digest: &'a str,
}

const CURRENT: VersionInfo<'static> = VersionInfo {
    package: env!("CARGO_PKG_VERSION"),
    revision: env!("TEAMS_BUILD_REVISION"),
    describe: env!("TEAMS_BUILD_VERSION"),
    digest: env!("TEAMS_SOURCE_DIGEST"),
};

pub(crate) fn current() -> VersionInfo<'static> {
    CURRENT
}

impl VersionInfo<'_> {
    pub(crate) fn has_commit(&self) -> bool {
        self.revision.len() >= 7
            && self.revision != "unknown"
            && self.revision.bytes().all(|byte| byte.is_ascii_hexdigit())
    }

    pub(crate) fn short_commit(&self) -> String {
        if self.has_commit() {
            self.revision.chars().take(7).collect()
        } else {
            "unknown".into()
        }
    }

    pub(crate) fn short_digest(&self) -> String {
        if self.digest.is_empty() || self.digest == "unknown" {
            "unknown".into()
        } else {
            self.digest.chars().take(8).collect()
        }
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.describe.ends_with("-dirty")
    }

    pub(crate) fn identity(&self) -> String {
        if self.has_commit() {
            self.short_commit()
        } else {
            self.short_digest()
        }
    }

    /// One-line user-facing summary, e.g. `Version 0.1.0 · commit 47a9787`.
    pub(crate) fn ui_line(&self) -> String {
        let mut line = if self.has_commit() {
            format!(
                "{} {} · commit {}",
                crate::i18n::tr("Version"),
                self.package,
                self.short_commit()
            )
        } else {
            format!(
                "{} {} · {} {}",
                crate::i18n::tr("Version"),
                self.package,
                crate::i18n::tr("local build"),
                self.short_digest()
            )
        };
        if self.is_dirty() {
            line.push_str(" · ");
            line.push_str(crate::i18n::tr("local changes"));
        }
        line
    }

    /// Output of `teams-linux-rs --version`.
    pub(crate) fn cli_line(&self) -> String {
        if self.has_commit() {
            format!(
                "teams-linux-rs {} (commit {}, {})",
                self.package,
                self.short_commit(),
                self.describe
            )
        } else {
            format!(
                "teams-linux-rs {} (local build {})",
                self.package,
                self.short_digest()
            )
        }
    }

    /// Complete identity copied from Settings → About for bug reports.
    pub(crate) fn copy_text(&self) -> String {
        format!(
            "Teams Linux {}\nCommit: {}\nBuild: {}\nSource digest: {}",
            self.package, self.revision, self.describe, self.digest
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: VersionInfo<'static> = VersionInfo {
        package: "0.1.0",
        revision: "47a9787abcdef0123456789abcdef0123456789a",
        describe: "v0.1.0-52-g47a9787",
        digest: "0123456789abcdef",
    };

    #[test]
    fn formats_commit_version_and_build_identity() {
        assert!(SAMPLE.has_commit());
        assert_eq!(SAMPLE.short_commit(), "47a9787");
        assert_eq!(SAMPLE.short_digest(), "01234567");
        assert_eq!(
            SAMPLE.cli_line(),
            "teams-linux-rs 0.1.0 (commit 47a9787, v0.1.0-52-g47a9787)"
        );
        assert!(SAMPLE.copy_text().contains("Commit: 47a9787abcdef"));
        assert!(!SAMPLE.is_dirty());
    }

    #[test]
    fn dirty_and_non_git_builds_fall_back_safely() {
        let dirty = VersionInfo {
            describe: "v0.1.0-52-g47a9787-dirty",
            ..SAMPLE
        };
        assert!(dirty.is_dirty());
        let local = VersionInfo {
            revision: "unknown",
            describe: "unknown",
            digest: "abcdef0123456789",
            ..SAMPLE
        };
        assert!(!local.has_commit());
        assert_eq!(local.identity(), "abcdef01");
        assert_eq!(local.cli_line(), "teams-linux-rs 0.1.0 (local build abcdef01)");
        assert!(local.ui_line().contains("0.1.0"));
        assert!(!local.ui_line().contains("commit"));
    }

    #[test]
    fn embedded_build_identity_is_populated() {
        let info = current();
        assert_eq!(info.package, env!("CARGO_PKG_VERSION"));
        assert!(!info.revision.is_empty());
        assert!(!info.describe.is_empty());
        assert_eq!(info.digest.len(), 64);
    }
}
