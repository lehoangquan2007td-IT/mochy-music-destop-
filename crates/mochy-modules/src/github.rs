//! A GitHub project's link turned into the module zip on its release, the
//! asset with `mochyymodule` in its file name (port of Android
//! `GitHubReleases.kt`, wiki `modules-github`).

use serde_json::Value;

use crate::guard::is_safe_remote_url;

/// What a release asset's name has to contain.
pub const MARKER: &str = "mochyymodule";
/// The biggest module zip taken from a release.
pub const MAX_ZIP_BYTES: u64 = 40 * 1024 * 1024;

/// A project, and the release tag when the link named one (`None` = newest).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub owner: String,
    pub repo: String,
    pub tag: Option<String>,
}

impl Link {
    /// The REST endpoint for the release the link points at.
    pub fn api_url(&self) -> String {
        match &self.tag {
            Some(t) => format!("https://api.github.com/repos/{}/{}/releases/tags/{}", self.owner, self.repo, t),
            None => format!("https://api.github.com/repos/{}/{}/releases/latest", self.owner, self.repo),
        }
    }

    pub fn project_url(&self) -> String {
        format!("https://github.com/{}/{}", self.owner, self.repo)
    }

    pub fn label(&self) -> String {
        format!("github.com/{}/{}", self.owner, self.repo)
    }
}

/// A release's module zip as GitHub lists it. `stamp` changes whenever the
/// file is uploaded again, even under the same tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub asset: String,
    pub url: String,
    pub stamp: String,
    pub size: u64,
}

fn valid_name(s: &str) -> bool {
    (1..=100).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) && s != "." && s != ".."
}

/// `github.com/owner/repo`, with `/releases`, `/releases/latest`,
/// `/releases/tag/v1` or `/tree/…` after it. A file link (`/blob/`, `/raw/`)
/// stays a plain link (`None`).
pub fn parse(link: &str) -> Option<Link> {
    let trimmed = link.trim().trim_end_matches('/');
    let rest = trimmed.strip_prefix("https://").or_else(|| trimmed.strip_prefix("http://")).unwrap_or(trimmed);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    if rest.len() < 11 || !rest[..11].eq_ignore_ascii_case("github.com/") {
        return None;
    }
    let path = rest[11..].split(['?', '#']).next().unwrap_or("");
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    let owner = parts[0];
    let repo = parts[1].strip_suffix(".git").unwrap_or(parts[1]);
    if !valid_name(owner) || !valid_name(repo) {
        return None;
    }
    if parts.get(2).is_some_and(|p| ["blob", "raw", "issues", "pulls", "actions", "wiki"].contains(p)) {
        return None;
    }
    let tag = if parts.get(2) == Some(&"releases") && parts.get(3) == Some(&"tag") {
        parts.get(4).filter(|t| valid_name(t)).map(|t| (*t).to_owned())
    } else {
        None
    };
    Some(Link { owner: owner.to_owned(), repo: repo.to_owned(), tag })
}

/// The release's module zip from the API answer: a `.zip` with
/// `mochyymodule` in its name, an https download link, at most 40 MB. With a
/// debug and a release zip side by side, the release one (this is not a
/// debug Android build).
pub fn pick_asset(release_json: &str) -> Result<Release, PickError> {
    let v: Value = serde_json::from_str(release_json).map_err(|_| PickError::NoModule)?;
    let assets = v.get("assets").and_then(Value::as_array).ok_or(PickError::NoModule)?;
    let zips: Vec<Release> = assets
        .iter()
        .filter_map(|a| {
            let name = a.get("name")?.as_str()?;
            let url = a.get("browser_download_url")?.as_str()?;
            let size = a.get("size").and_then(Value::as_u64).unwrap_or(0);
            let lower = name.to_ascii_lowercase();
            let fits = lower.contains(MARKER) && lower.ends_with(".zip") && is_safe_remote_url(url) && size <= MAX_ZIP_BYTES;
            fits.then(|| Release {
                tag: String::new(),
                asset: name.to_owned(),
                url: url.to_owned(),
                stamp: format!(
                    "{}:{}:{}",
                    a.get("id").and_then(Value::as_u64).unwrap_or(0),
                    a.get("updated_at").and_then(Value::as_str).unwrap_or(""),
                    size
                ),
                size,
            })
        })
        .collect();
    let mut pick = zips.iter().find(|z| !z.asset.to_ascii_lowercase().contains("debug")).or(zips.first()).cloned().ok_or(PickError::NoModule)?;
    let tag = [v.get("tag_name"), v.get("name")].into_iter().flatten().filter_map(Value::as_str).find(|s| !s.trim().is_empty());
    pick.tag = crate::sanitize::clean_text(tag.unwrap_or(&pick.asset), 60, false);
    Ok(pick)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickError {
    /// The release has no zip named `*mochyymodule*.zip`.
    NoModule,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_links_that_work() {
        let newest = Link { owner: "you".into(), repo: "vinyl".into(), tag: None };
        assert_eq!(parse("github.com/you/vinyl"), Some(newest.clone()));
        assert_eq!(parse("https://github.com/you/vinyl/"), Some(newest.clone()));
        assert_eq!(parse("https://www.github.com/you/vinyl.git"), Some(newest.clone()));
        assert_eq!(parse("https://github.com/you/vinyl/releases"), Some(newest.clone()));
        assert_eq!(parse("https://github.com/you/vinyl/releases/latest"), Some(newest.clone()));
        assert_eq!(parse("https://github.com/you/vinyl/tree/main?x=1"), Some(newest));
        assert_eq!(parse("https://github.com/you/vinyl/releases/tag/v1.2").and_then(|l| l.tag), Some("v1.2".into()));
    }

    #[test]
    fn file_links_and_others_stay_plain_links() {
        assert_eq!(parse("https://github.com/you/vinyl/blob/main/manifest.json"), None);
        assert_eq!(parse("https://github.com/you/vinyl/raw/main/manifest.json"), None);
        assert_eq!(parse("https://github.com/you"), None);
        assert_eq!(parse("https://gitlab.com/you/vinyl"), None);
        assert_eq!(parse("https://raw.githubusercontent.com/you/vinyl/main/manifest.json"), None);
        assert_eq!(parse("https://github.com/you/vi$nyl"), None);
        assert_eq!(parse("https://github.com/you/vinyl/releases/tag/.."), Some(Link { owner: "you".into(), repo: "vinyl".into(), tag: None }));
    }

    #[test]
    fn api_urls() {
        let l = parse("github.com/you/vinyl/releases/tag/v1.2").unwrap();
        assert_eq!(l.api_url(), "https://api.github.com/repos/you/vinyl/releases/tags/v1.2");
        assert_eq!(parse("github.com/you/vinyl").unwrap().api_url(), "https://api.github.com/repos/you/vinyl/releases/latest");
    }

    #[test]
    fn picks_the_module_zip() {
        let json = r#"{"tag_name":"v1.3","assets":[
            {"id":1,"name":"source.zip","browser_download_url":"https://github.com/a/b/releases/download/v1.3/source.zip","size":10},
            {"id":2,"name":"vinyl.mochyymodule.tar.gz","browser_download_url":"https://github.com/a/b/releases/download/v1.3/x.tar.gz","size":10},
            {"id":3,"name":"vinyl-debug.mochyymodule.zip","browser_download_url":"https://github.com/a/b/releases/download/v1.3/d.zip","size":10,"updated_at":"t1"},
            {"id":4,"name":"Vinyl.MochyyModule.zip","browser_download_url":"https://github.com/a/b/releases/download/v1.3/r.zip","size":20,"updated_at":"t2"}
        ]}"#;
        let r = pick_asset(json).unwrap();
        assert_eq!(r.asset, "Vinyl.MochyyModule.zip");
        assert_eq!(r.tag, "v1.3");
        assert_eq!(r.stamp, "4:t2:20");
    }

    #[test]
    fn refuses_releases_without_a_module() {
        assert_eq!(pick_asset(r#"{"tag_name":"v1","assets":[{"name":"app.apk","browser_download_url":"https://x.example/a.apk"}]}"#), Err(PickError::NoModule));
        // too big, or served from a blocked host
        assert!(pick_asset(r#"{"assets":[{"name":"a.mochyymodule.zip","browser_download_url":"https://x.example/a.zip","size":99999999999}]}"#).is_err());
        assert!(pick_asset(r#"{"assets":[{"name":"a.mochyymodule.zip","browser_download_url":"https://127.0.0.1/a.zip","size":1}]}"#).is_err());
        assert!(pick_asset("garbage").is_err());
    }
}
