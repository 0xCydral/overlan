//! Which addresses the updater may talk to.
//!
//! The updater runs as `LocalSystem`, so it contacts nothing but the
//! Overlan release repository and the GitHub hosts that serve its assets.

use crate::{Error, UpdateChannel, Version};

/// A repository releases are published in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Repository {
    /// `Jchnc/overlan`, read by 0.22 and later.
    #[default]
    Overlan,
    /// `Jchnc/overlan-releases`, read by 0.21 and earlier. Only the release
    /// that moves those apps to [`Repository::Overlan`] is published there.
    Legacy,
}

impl Repository {
    /// Prefix of every installer URL a manifest in this repository may name.
    const fn download_prefix(self) -> &'static str {
        match self {
            Self::Overlan => "https://github.com/Jchnc/overlan/releases/download/",
            Self::Legacy => "https://github.com/Jchnc/overlan-releases/releases/download/",
        }
    }
}

/// The installer URL of release `version` with file name `file`.
#[must_use]
pub fn installer_url(version: Version, file: &str) -> String {
    UpdateChannel::Stable.installer_url(version, file)
}

impl UpdateChannel {
    /// The versioned release asset, never the rolling feed pointer.
    #[must_use]
    pub fn installer_url(self, version: Version, file: &str) -> String {
        self.installer_url_in(Repository::Overlan, version, file)
    }

    /// The versioned release asset in `repository`.
    #[must_use]
    pub fn installer_url_in(self, repository: Repository, version: Version, file: &str) -> String {
        let suffix = match self {
            Self::Stable => "",
            Self::Nightly => "-nightly",
        };
        format!("{}v{version}{suffix}/{file}", repository.download_prefix())
    }
}

/// Checks that `url` is `https://github.com/<repository>/releases/download/
/// v<version>/<file>.exe` (the tag ends in `-nightly` for the Nightly
/// channel, and only for it) with a plain file name: no query, fragment,
/// extra segments or escapes. Binding the tag to the manifest version stops
/// a manifest for one release from pointing at another's file.
pub(crate) fn check_installer_url(
    url: &str,
    version: Version,
    channel: UpdateChannel,
    repository: Repository,
) -> Result<(), Error> {
    let refuse = || Error::Url(url.chars().take(120).collect());
    let rest = url
        .strip_prefix(repository.download_prefix())
        .ok_or_else(refuse)?;
    let (_, file) = rest.split_once('/').ok_or_else(refuse)?;
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    let file_ok = !file.is_empty()
        && file.len() <= 64
        && !file.starts_with('.')
        && file.chars().all(plain)
        && file.to_ascii_lowercase().ends_with(".exe");
    if file_ok && url == channel.installer_url_in(repository, version, file) {
        Ok(())
    } else {
        Err(refuse())
    }
}

/// Splits `scheme://host/...` into its scheme and lowercase host. Refuses
/// user info, ports, backslashes and hosts with unusual characters, so the
/// answer cannot differ from what the HTTP client would connect to.
#[must_use]
pub fn origin(url: &str) -> Option<(&'static str, String)> {
    let (scheme, rest): (&'static str, &str) = if let Some(rest) = url.strip_prefix("https://") {
        ("https", rest)
    } else {
        ("http", url.strip_prefix("http://")?)
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let valid = !authority.is_empty()
        && authority.len() <= 253
        && authority
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    valid.then(|| (scheme, authority.to_ascii_lowercase()))
}

/// Hosts the updater may contact: GitHub and the hosts GitHub serves
/// release assets from.
#[must_use]
pub fn allowed_host(host: &str) -> bool {
    const SUFFIX: &str = ".githubusercontent.com";
    host == "github.com" || (host.len() > SUFFIX.len() && host.ends_with(SUFFIX))
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: Version = Version::new(0, 2, 0);

    #[test]
    fn accepts_the_release_asset_of_the_same_version() {
        let url = installer_url(V, "Overlan-Setup.exe");
        assert!(
            check_installer_url(&url, V, UpdateChannel::Stable, Repository::Overlan).is_ok(),
            "{url}"
        );
    }

    #[test]
    fn nightly_uses_a_fixed_pointer_and_only_a_versioned_installer() {
        let channel = UpdateChannel::Nightly;
        assert_eq!(
            channel.manifest_url(),
            "https://github.com/Jchnc/overlan/releases/download/nightly/latest.json"
        );
        assert_eq!(UpdateChannel::default().manifest_url(), crate::MANIFEST_URL);
        let url = channel.installer_url(V, "Overlan-Setup.exe");
        assert!(check_installer_url(&url, V, channel, Repository::Overlan).is_ok());
        assert!(check_installer_url(&url, V, UpdateChannel::Stable, Repository::Overlan).is_err());
        for bad in [
            url.replace("v0.2.0-nightly", "nightly"),
            url.replace("v0.2.0", "v0.3.0"),
            url.replace("github.com", "example.org"),
            format!("{url}?x=1"),
        ] {
            assert!(check_installer_url(&bad, V, channel, Repository::Overlan).is_err());
        }
    }

    #[test]
    fn refuses_other_hosts_repositories_and_tags() {
        let base = "https://github.com/Jchnc/overlan/releases/download";
        let bad = [
            "https://evil.example/Jchnc/overlan/releases/download/v0.2.0/Overlan-Setup.exe".to_owned(),
            "https://github.com.evil.example/Jchnc/overlan/releases/download/v0.2.0/Overlan-Setup.exe"
                .to_owned(),
            "https://github.com/Jchnc/other/releases/download/v0.2.0/Overlan-Setup.exe".to_owned(),
            "https://github.com/jchnc/overlan/releases/download/v0.2.0/Overlan-Setup.exe".to_owned(),
            // The old repository: only a manifest published there names it.
            "https://github.com/Jchnc/overlan-releases/releases/download/v0.2.0/Overlan-Setup.exe".to_owned(),
            "https://github.com/Jchnc/overlan-releases-x/releases/download/v0.2.0/Overlan-Setup.exe"
                .to_owned(),
            format!("{base}/v0.2.0/Overlan-Setup.exe").replace("https", "http"),
            format!("{base}/v0.1.0/Overlan-Setup.exe"),
            format!("{base}/0.2.0/Overlan-Setup.exe"),
            format!("{base}/v0.2.0/Overlan-Setup.exe?x=1"),
            format!("{base}/v0.2.0/Overlan-Setup.exe#x"),
            format!("{base}/v0.2.0/../v0.1.0/Overlan-Setup.exe"),
            format!("{base}/v0.2.0/sub/Overlan-Setup.exe"),
            format!("{base}/v0.2.0/Overlan-Setup.exe%00"),
            format!("{base}/v0.2.0/Overlan Setup.exe"),
            format!("{base}/v0.2.0/Overlan-Setup.zip"),
            format!("{base}/v0.2.0/"),
            format!("{base}/v0.2.0"),
            "https://github.com/Jchnc/overlan/releases/latest/download/Overlan-Setup.exe".to_owned(),
            String::new(),
        ];
        for url in bad {
            for channel in [UpdateChannel::Stable, UpdateChannel::Nightly] {
                assert!(
                    check_installer_url(&url, V, channel, Repository::Overlan).is_err(),
                    "{url} was accepted"
                );
            }
        }
    }

    #[test]
    fn the_old_repository_is_only_read_for_the_release_that_moves_apps_over() {
        for channel in [UpdateChannel::Stable, UpdateChannel::Nightly] {
            let url = channel.installer_url_in(Repository::Legacy, V, "Overlan-Setup.exe");
            assert!(url.starts_with("https://github.com/Jchnc/overlan-releases/releases/download/v0.2.0"));
            assert!(check_installer_url(&url, V, channel, Repository::Legacy).is_ok());
            assert!(check_installer_url(&url, V, channel, Repository::Overlan).is_err());
            let current = channel.installer_url(V, "Overlan-Setup.exe");
            assert!(check_installer_url(&current, V, channel, Repository::Legacy).is_err());
        }
    }

    #[test]
    fn origin_is_strict() {
        assert_eq!(
            origin("https://GitHub.com/a/b"),
            Some(("https", "github.com".into()))
        );
        assert_eq!(origin("http://127.0.0.1:80/x"), None);
        assert_eq!(origin("https://github.com:443/x"), None);
        assert_eq!(origin("https://user@github.com/x"), None);
        assert_eq!(origin("https://github.com\\@evil.example/"), None);
        assert_eq!(origin("https:///x"), None);
        assert_eq!(origin("ftp://github.com/x"), None);
        assert_eq!(
            origin("https://github.com?x"),
            Some(("https", "github.com".into()))
        );
    }

    #[test]
    fn only_github_hosts_are_allowed() {
        assert!(allowed_host("github.com"));
        assert!(allowed_host("objects.githubusercontent.com"));
        assert!(allowed_host("release-assets.githubusercontent.com"));
        assert!(!allowed_host("githubusercontent.com"));
        assert!(!allowed_host("evilgithubusercontent.com"));
        assert!(!allowed_host("github.com.evil.example"));
        assert!(!allowed_host("api.github.com"));
        assert!(!allowed_host(""));
    }
}
