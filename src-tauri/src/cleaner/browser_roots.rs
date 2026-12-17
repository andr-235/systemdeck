use crate::cleaner::contracts::{CleanupBrowser, CleanupCacheKind, CleanupCategory};
use crate::cleaner::paths::join_cleaner_path;
use crate::cleaner::rules::{CleanupFileRule, CleanupRule};
use crate::cleaner::system_roots::{Env, env_dir, local_app_data_dir};
use crate::cleaner::walker::{CleanerDirEntry, CleanerFs, error_code, is_missing_code};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCacheRoot {
    pub browser: CleanupBrowser,
    pub profile: String,
    pub cache_kind: CleanupCacheKind,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserDeniedRoot {
    pub root: String,
    pub code: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BrowserDiscovery {
    pub roots: Vec<BrowserCacheRoot>,
    pub denied: Vec<BrowserDeniedRoot>,
    pub env_missing: bool,
}

/** Discovery did not run (rules provided in tests): no denials and no broken env. */
pub fn empty_browser_discovery() -> BrowserDiscovery {
    BrowserDiscovery::default()
}

struct DirRead {
    code: Option<i32>,
    missing: bool,
}

fn read_dir(fs: &dyn CleanerFs, path: &str) -> Result<Vec<CleanerDirEntry>, DirRead> {
    fs.read_dir(path).map_err(|error| {
        let code = error_code(&error);
        DirRead {
            code,
            missing: is_missing_code(code),
        }
    })
}

struct BrowserBase {
    browser: CleanupBrowser,
    chromium: bool,
    path: String,
}

fn browser_bases(env: &Env) -> Vec<BrowserBase> {
    let mut bases = Vec::new();
    let local = local_app_data_dir(env);
    let roaming = env_dir(env, "APPDATA");
    if let Some(local) = local {
        bases.push(BrowserBase {
            browser: CleanupBrowser::Chrome,
            chromium: true,
            path: format!("{local}\\Google\\Chrome\\User Data"),
        });
        bases.push(BrowserBase {
            browser: CleanupBrowser::Edge,
            chromium: true,
            path: format!("{local}\\Microsoft\\Edge\\User Data"),
        });
    }
    if let Some(roaming) = roaming {
        bases.push(BrowserBase {
            browser: CleanupBrowser::Firefox,
            chromium: false,
            path: format!("{roaming}\\Mozilla\\Firefox\\Profiles"),
        });
    }
    bases
}

const CHROMIUM_CACHE_KINDS: [CleanupCacheKind; 3] = [
    CleanupCacheKind::Cache,
    CleanupCacheKind::CodeCache,
    CleanupCacheKind::GpuCache,
];

fn cache_kind_name(kind: CleanupCacheKind) -> &'static str {
    match kind {
        CleanupCacheKind::Cache => "Cache",
        CleanupCacheKind::CodeCache => "Code Cache",
        CleanupCacheKind::GpuCache => "GPUCache",
        CleanupCacheKind::Cache2 => "cache2",
    }
}

/** Discover profiles and exact cache dirs; reparse points are never followed. */
pub fn discover_browser_cache_roots(env: &Env, fs: &dyn CleanerFs) -> BrowserDiscovery {
    let mut discovery = BrowserDiscovery {
        roots: Vec::new(),
        denied: Vec::new(),
        env_missing: local_app_data_dir(env).is_none() && env_dir(env, "APPDATA").is_none(),
    };
    for base in browser_bases(env) {
        scan_base(&base, fs, &mut discovery);
    }
    discovery
}

fn scan_base(base: &BrowserBase, fs: &dyn CleanerFs, discovery: &mut BrowserDiscovery) {
    let entries = match read_dir(fs, &base.path) {
        Ok(entries) => entries,
        Err(read) => {
            if !read.missing {
                discovery.denied.push(BrowserDeniedRoot {
                    root: base.path.clone(),
                    code: read.code,
                });
            }
            return;
        }
    };
    for entry in entries {
        if !entry.is_directory || entry.is_symlink || entry.is_reparse_point {
            continue;
        }
        let profile_path = join_cleaner_path(&base.path, &entry.name);
        let profile_entries = match read_dir(fs, &profile_path) {
            Ok(entries) => entries,
            Err(read) => {
                if !read.missing {
                    discovery.denied.push(BrowserDeniedRoot {
                        root: profile_path,
                        code: read.code,
                    });
                }
                continue;
            }
        };
        if base.chromium {
            collect_chromium_cache(
                base.browser,
                &entry.name,
                &profile_path,
                &profile_entries,
                fs,
                discovery,
            );
        } else {
            collect_firefox_cache(&entry.name, &profile_path, &profile_entries, fs, discovery);
        }
    }
}

fn confirm_cache_root(
    fs: &dyn CleanerFs,
    path: String,
    browser: CleanupBrowser,
    profile: String,
    cache_kind: CleanupCacheKind,
    discovery: &mut BrowserDiscovery,
) {
    match read_dir(fs, &path) {
        Ok(_) => discovery.roots.push(BrowserCacheRoot {
            browser,
            profile,
            cache_kind,
            path,
        }),
        Err(read) if !read.missing => discovery.denied.push(BrowserDeniedRoot {
            root: path,
            code: read.code,
        }),
        Err(_) => {}
    }
}

fn has_confirming_file(entries: &[CleanerDirEntry], name: &str) -> bool {
    entries.iter().any(|entry| {
        entry.name == name && entry.is_file && !entry.is_symlink && !entry.is_reparse_point
    })
}

fn collect_chromium_cache(
    browser: CleanupBrowser,
    profile: &str,
    profile_path: &str,
    entries: &[CleanerDirEntry],
    fs: &dyn CleanerFs,
    discovery: &mut BrowserDiscovery,
) {
    if !has_confirming_file(entries, "Preferences") {
        return;
    }
    for cache_kind in CHROMIUM_CACHE_KINDS {
        let name = cache_kind_name(cache_kind);
        let cache = entries.iter().find(|entry| {
            entry.name == name && entry.is_directory && !entry.is_symlink && !entry.is_reparse_point
        });
        if let Some(cache) = cache {
            confirm_cache_root(
                fs,
                join_cleaner_path(profile_path, &cache.name),
                browser,
                profile.to_owned(),
                cache_kind,
                discovery,
            );
        }
    }
}

fn collect_firefox_cache(
    profile: &str,
    profile_path: &str,
    entries: &[CleanerDirEntry],
    fs: &dyn CleanerFs,
    discovery: &mut BrowserDiscovery,
) {
    if !has_confirming_file(entries, "prefs.js") {
        return;
    }
    let cache = entries.iter().find(|entry| {
        entry.name == cache_kind_name(CleanupCacheKind::Cache2)
            && entry.is_directory
            && !entry.is_symlink
            && !entry.is_reparse_point
    });
    if let Some(cache) = cache {
        confirm_cache_root(
            fs,
            join_cleaner_path(profile_path, &cache.name),
            CleanupBrowser::Firefox,
            profile.to_owned(),
            CleanupCacheKind::Cache2,
            discovery,
        );
    }
}

/** Allow rules for discovered cache dirs; no pattern means any file strictly beneath. */
pub fn browser_cache_rules(discovery: &BrowserDiscovery) -> Vec<CleanupRule> {
    discovery
        .roots
        .iter()
        .map(|root| {
            CleanupRule::File(CleanupFileRule {
                category: CleanupCategory::BrowserCache,
                allow_root: root.path.clone(),
                pattern: None,
                min_age_hours: None,
                browser: Some(root.browser),
                profile: Some(root.profile.clone()),
                cache_kind: Some(root.cache_kind),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::test_support::{FakeCleanerFs as FakeFs, dir, file};
    use std::collections::HashMap;
    use std::io;

    fn env() -> Env {
        HashMap::from([
            ("LOCALAPPDATA".to_owned(), "C:\\Local".to_owned()),
            ("APPDATA".to_owned(), "C:\\Roaming".to_owned()),
        ])
    }

    #[test]
    fn discovers_confirmed_chromium_and_firefox_caches_and_filters_reparse() {
        let chrome_base = "C:\\Local\\Google\\Chrome\\User Data";
        let chrome_profile = format!("{chrome_base}\\Default");
        let firefox_base = "C:\\Roaming\\Mozilla\\Firefox\\Profiles";
        let firefox_profile = format!("{firefox_base}\\p1");
        let fs = FakeFs {
            dirs: HashMap::from([
                (
                    chrome_base.to_owned(),
                    Ok(vec![dir("Default"), dir("link")]),
                ),
                (
                    chrome_profile.clone(),
                    Ok(vec![
                        file("Preferences"),
                        dir("Cache"),
                        dir("GPUCache"),
                        CleanerDirEntry {
                            name: "Code Cache".to_owned(),
                            is_directory: true,
                            is_file: false,
                            is_symlink: true,
                            is_reparse_point: true,
                        },
                    ]),
                ),
                (format!("{chrome_profile}\\Cache"), Ok(vec![file("x")])),
                (format!("{chrome_profile}\\GPUCache"), Ok(vec![file("x")])),
                (firefox_base.to_owned(), Ok(vec![dir("p1")])),
                (
                    firefox_profile.clone(),
                    Ok(vec![file("prefs.js"), dir("cache2")]),
                ),
                (format!("{firefox_profile}\\cache2"), Ok(vec![file("x")])),
            ]),
            stats: HashMap::new(),
        };
        let discovery = discover_browser_cache_roots(&env(), &fs);
        assert!(!discovery.env_missing);
        let paths: Vec<&str> = discovery
            .roots
            .iter()
            .map(|root| root.path.as_str())
            .collect();
        assert_eq!(
            paths,
            vec![
                "C:\\Local\\Google\\Chrome\\User Data\\Default\\Cache",
                "C:\\Local\\Google\\Chrome\\User Data\\Default\\GPUCache",
                "C:\\Roaming\\Mozilla\\Firefox\\Profiles\\p1\\cache2",
            ]
        );
        assert_eq!(discovery.roots[0].cache_kind, CleanupCacheKind::Cache);
        assert_eq!(discovery.roots[2].profile, "p1");
        assert_eq!(discovery.roots[2].browser, CleanupBrowser::Firefox);
        let rules = browser_cache_rules(&discovery);
        assert_eq!(rules.len(), 3);
    }

    #[test]
    fn reports_denied_and_missing_env_but_absent_browser_is_not_denied() {
        let mut dirs = HashMap::new();
        dirs.insert(
            "C:\\Local\\Google\\Chrome\\User Data".to_owned(),
            Err(io::Error::from_raw_os_error(5)),
        );
        let fs = FakeFs {
            dirs,
            stats: HashMap::new(),
        };
        let discovery = discover_browser_cache_roots(&env(), &fs);
        assert!(discovery.roots.is_empty());
        assert_eq!(discovery.denied.len(), 1);
        assert_eq!(discovery.denied[0].code, Some(5));
        assert_eq!(
            discovery.denied[0].root,
            "C:\\Local\\Google\\Chrome\\User Data"
        );

        let missing_env = Env::new();
        let missing = discover_browser_cache_roots(&missing_env, &fs);
        assert!(missing.env_missing);
    }
}
