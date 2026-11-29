//! The HLTV iOS app's User-Agent, with one iOS version kept for a whole run
//! (a real device does not change its version between two requests).

/// `hltv/2.13.2 (org.hltv; build:1; iOS <major>.<minor>.<patch>) Alamofire/4.9.1`
/// where `major` is in `14..=17` and `minor`/`patch` are each in `0..=9`.
pub fn ios_user_agent(major: u8, minor: u8, patch: u8) -> Result<String, String> {
    if !(14..=17).contains(&major) {
        return Err(format!("iOS major version {major} must be in 14..=17"));
    }
    if minor > 9 || patch > 9 {
        return Err(format!(
            "iOS minor ({minor}) and patch ({patch}) must be in 0..=9"
        ));
    }
    Ok(format!(
        "hltv/2.13.2 (org.hltv; build:1; iOS {major}.{minor}.{patch}) Alamofire/4.9.1"
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IosVersion {
    pub major: u8,
    pub minor: u8,
    pub patch: u8,
}

impl IosVersion {
    /// `MAJOR.MINOR.PATCH`, checked against the allowed pattern.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let parts: Vec<&str> = raw.split('.').collect();
        let bad = || format!("invalid iOS version {raw:?}; expected MAJOR.MINOR.PATCH");
        if parts.len() != 3 {
            return Err(bad());
        }
        let n = |s: &str| s.parse::<u8>().map_err(|_| bad());
        let v = Self {
            major: n(parts[0])?,
            minor: n(parts[1])?,
            patch: n(parts[2])?,
        };
        v.user_agent()?;
        Ok(v)
    }

    /// One version from the allowed pattern (major 14..=17, minor and patch
    /// 0..=9), picked from `seed` (the run's start time, say).
    pub fn from_seed(seed: u64) -> Self {
        Self {
            major: 14 + (seed % 4) as u8,
            minor: ((seed / 7) % 10) as u8,
            patch: ((seed / 71) % 10) as u8,
        }
    }

    pub fn user_agent(&self) -> Result<String, String> {
        ios_user_agent(self.major, self.minor, self.patch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_seeded_version_is_allowed() {
        for seed in 0..10_000u64 {
            assert!(IosVersion::from_seed(seed).user_agent().is_ok());
        }
    }

    #[test]
    fn parse_checks_the_pattern() {
        assert_eq!(
            IosVersion::parse("17.2.1").unwrap(),
            IosVersion { major: 17, minor: 2, patch: 1 }
        );
        assert!(IosVersion::parse("18.0.0").is_err());
        assert!(IosVersion::parse("17.2").is_err());
        assert!(IosVersion::parse("17.a.1").is_err());
    }
}
