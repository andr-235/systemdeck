use url::Url;

const PROD_ORIGIN: &str = "http://tauri.localhost";
const DEV_ORIGINS: [&str; 2] = ["http://127.0.0.1:1420", "http://localhost:1420"];

pub fn is_allowed_url(url: &Url, allow_dev: bool) -> bool {
    if url.scheme() != "http" {
        return false;
    }
    let origin = url.origin().ascii_serialization();
    if origin == PROD_ORIGIN {
        return true;
    }
    allow_dev && DEV_ORIGINS.contains(&origin.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(raw: &str, allow_dev: bool) -> bool {
        is_allowed_url(&Url::parse(raw).unwrap(), allow_dev)
    }

    #[test]
    fn allows_production_origin_in_both_modes() {
        assert!(allowed("http://tauri.localhost/", false));
        assert!(allowed("http://tauri.localhost/index.html", true));
    }

    #[test]
    fn allows_dev_origin_only_in_dev_mode() {
        assert!(!allowed("http://127.0.0.1:1420/", false));
        assert!(!allowed("http://localhost:1420/", false));
        assert!(allowed("http://127.0.0.1:1420/", true));
        assert!(allowed("http://localhost:1420/", true));
    }

    #[test]
    fn denies_other_origins_ports_and_schemes() {
        for raw in [
            "https://tauri.localhost/",
            "http://tauri.localhost:1420/",
            "http://evil.tauri.localhost/",
            "http://tauri.localhost@evil.example/",
            "http://127.0.0.1:1421/",
            "http://127.0.0.1/",
            "https://example.com/",
            "about:blank",
            "file:///C:/Windows/win.ini",
        ] {
            assert!(!allowed(raw, true), "expected denied: {raw}");
            assert!(!allowed(raw, false), "expected denied in prod: {raw}");
        }
    }
}
