//! Managed block in the Windows hosts file for blocked sites.

pub const BEGIN: &str = "# >>> PC Parent Control blocklist (managed) >>>";
pub const END: &str = "# <<< PC Parent Control blocklist (managed) <<<";

/// Turn "https://www.YouTube.com/watch" into "youtube.com"; None if not a host.
pub fn normalize_site(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_lowercase();
    let s = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(&s);
    let host = s.split(['/', '?', '#', ':']).next().unwrap_or("");
    let host = host.strip_prefix("www.").unwrap_or(host);
    let ok = !host.is_empty()
        && host.contains('.')
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    ok.then(|| host.to_string())
}

/// Hosts lines for the given sites: the domain, "www." and "m." variants.
pub fn managed_block(sites: &[String]) -> String {
    let mut hosts: Vec<String> = sites.iter().filter_map(|s| normalize_site(s)).collect();
    hosts.sort();
    hosts.dedup();
    let mut out = format!("{BEGIN}\r\n");
    for h in hosts {
        for name in [h.clone(), format!("www.{h}"), format!("m.{h}")] {
            out.push_str(&format!("0.0.0.0 {name}\r\n"));
        }
    }
    out.push_str(END);
    out.push_str("\r\n");
    out
}

pub fn strip_managed(content: &str) -> String {
    let mut out = String::new();
    let mut skipping = false;
    for line in content.lines() {
        match line.trim() {
            t if t == BEGIN => skipping = true,
            t if t == END => skipping = false,
            _ if skipping => {}
            _ => {
                out.push_str(line);
                out.push_str("\r\n");
            }
        }
    }
    out
}

/// New hosts content with our block replaced (or removed when `sites` is empty).
pub fn apply(content: &str, sites: &[String]) -> String {
    let mut base = strip_managed(content);
    let has_sites = sites.iter().any(|s| normalize_site(s).is_some());
    if has_sites {
        base.push_str(&managed_block(sites));
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_urls() {
        assert_eq!(normalize_site("https://www.YouTube.com/watch?v=1").as_deref(), Some("youtube.com"));
        assert_eq!(normalize_site("tiktok.com:443").as_deref(), Some("tiktok.com"));
        assert_eq!(normalize_site("localhost"), None);
        assert_eq!(normalize_site("bad host.com"), None);
    }

    #[test]
    fn apply_is_idempotent_and_reversible() {
        let original = "127.0.0.1 localhost\r\n# keep me\r\n";
        let sites = vec!["youtube.com".to_string(), "https://youtube.com/x".to_string()];
        let once = apply(original, &sites);
        let twice = apply(&once, &sites);
        assert_eq!(once, twice);
        assert_eq!(once.matches("0.0.0.0 youtube.com\r\n").count(), 1);
        assert!(once.contains("0.0.0.0 m.youtube.com"));
        assert_eq!(apply(&once, &[]), original);
    }
}
