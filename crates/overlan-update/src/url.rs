//! Which addresses the updater may talk to.
//!
//! The updater runs as `LocalSystem`, so it contacts nothing but the
//! Overlan release repository and the GitHub hosts that serve its assets.

use crate::{Error, Version};

/// Prefix of every installer URL a manifest may name.
const DOWNLOAD_PREFIX: &str = "https://github.com/Jchnc/overlan-releases/releases/download/";

/// The installer URL of release `version` with file name `file`.
#[must_use]
pub fn installer_url(version: Version, file: &str) -> String {
    format!("{DOWNLOAD_PREFIX}v{version}/{file}")
}

/// Checks that `url` is `https://github.com/Jchnc/overlan-releases/releases/
/// download/v<version>/<file>.exe` with a plain file name: no query,
/// fragment, extra segments or escapes. Binding the tag to the manifest
/// version stops a manifest for one release from pointing at another's file.
pub(crate) fn check_installer_url(url: &str, version: Version) -> Result<(), Error> {
    let refuse = || Error::Url(url.chars().take(120).collect());
    let rest = url.strip_prefix(DOWNLOAD_PREFIX).ok_or_else(refuse)?;
    let (tag, file) = rest.split_once('/').ok_or_else(refuse)?;
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    let file_ok = !file.is_empty()
        && file.len() <= 64
        && !file.starts_with('.')
        && file.chars().all(plain)
        && file.to_ascii_lowercase().ends_with(".exe");
    if tag == format!("v{version}") && file_ok {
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
        assert!(check_installer_url(&url, V).is_ok(), "{url}");
    }

    #[test]
    fn refuses_other_hosts_repositories_and_tags() {
        let base = "https://github.com/Jchnc/overlan-releases/releases/download";
        let bad = [
            "https://evil.example/Jchnc/overlan-releases/releases/download/v0.2.0/Overlan-Setup.exe".to_owned(),
            "https://github.com.evil.example/Jchnc/overlan-releases/releases/download/v0.2.0/Overlan-Setup.exe"
                .to_owned(),
            "https://github.com/Jchnc/other/releases/download/v0.2.0/Overlan-Setup.exe".to_owned(),
            "https://github.com/jchnc/overlan-releases/releases/download/v0.2.0/Overlan-Setup.exe".to_owned(),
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
            "https://github.com/Jchnc/overlan-releases/releases/latest/download/Overlan-Setup.exe".to_owned(),
            String::new(),
        ];
        for url in bad {
            assert!(check_installer_url(&url, V).is_err(), "{url} was accepted");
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
