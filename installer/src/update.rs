//! Whether a newer WiiCube is out. The app and the packs it reads belong together, so a newer
//! one comes as a newer installer: this only says so. Without the internet, or if GitHub doesn't
//! answer within a few seconds, nothing is said and this installer's own version is installed.

use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/pumpkinfarmer12/wiicube/releases/latest";
/// Where the player gets it: always this page, whatever the answer says.
pub const PAGE: &str = "https://github.com/pumpkinfarmer12/wiicube/releases/latest";

/// The newer version's number, if there is one.
pub fn newer() -> Option<String> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(5)).user_agent("wiicube-installer").build();
    let text = agent.get(LATEST).set("Accept", "application/vnd.github+json").call().ok()?.into_string().ok()?;
    let body: serde_json::Value = serde_json::from_str(&text).ok()?;
    let tag = body["tag_name"].as_str()?.trim_start_matches('v').to_string();
    (number(&tag)? > number(env!("CARGO_PKG_VERSION"))?).then_some(tag)
}

/// "1.2.3" as something to compare.
fn number(version: &str) -> Option<Vec<u32>> {
    version.split(['.', '-', '+']).take(3).map(|p| p.parse().ok()).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn compares() {
        assert!(super::number("0.10.0") > super::number("0.9.3"));
        assert!(super::number("1.0") > super::number("0.9.9"));
        assert_eq!(super::number("v1"), None);
    }
}
