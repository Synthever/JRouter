use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

/// Optional deterministic entropy overrides for testing and `rust-anything` diffing.
/// When fields are `None`, real wall-clock timestamps and random UUIDs are generated.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct RequestEntropy {
    #[serde(alias = "nowIso")]
    pub now_iso: Option<String>,
    #[serde(alias = "uuidSeed")]
    pub uuid_seed: Option<u64>,
    #[serde(alias = "randomHex")]
    pub random_hex: Option<String>,
    #[serde(skip)]
    uuid_counter: u64,
    #[serde(skip)]
    hex_counter: u64,
}

impl RequestEntropy {
    pub fn next_uuid(&mut self) -> String {
        let Some(seed) = self.uuid_seed else {
            return uuid::Uuid::new_v4().to_string();
        };
        let count = self.uuid_counter;
        self.uuid_counter = self.uuid_counter.wrapping_add(1);
        let input = format!("uuid:{seed}:{count}");
        let hash: [u8; 32] = Sha256::digest(input.as_bytes()).into();
        let mut bytes = [
            hash[0], hash[1], hash[2], hash[3], hash[4], hash[5], hash[6], hash[7], hash[8],
            hash[9], hash[10], hash[11], hash[12], hash[13], hash[14], hash[15],
        ];
        // Set UUIDv4 version (4) and RFC 4122 variant (10xx).
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        uuid::Uuid::from_bytes(bytes).to_string()
    }

    pub fn now_iso(&self) -> String {
        if let Some(ref iso) = self.now_iso {
            return iso.clone();
        }
        format_system_time_iso(SystemTime::now())
    }

    /// Epoch milliseconds matching JS `Date.now()`, deterministic when `now_iso` is set.
    pub fn now_millis(&self) -> u64 {
        if let Some(ref iso) = self.now_iso
            && let Some(ms) = parse_iso_millis(iso)
        {
            return ms;
        }
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }

    /// Generate `hex_len` lowercase hex characters (deterministic when `random_hex` or `uuid_seed` is set).
    pub fn next_random_hex(&mut self, hex_len: usize) -> String {
        if hex_len == 0 {
            return String::new();
        }
        if let Some(ref preset) = self.random_hex
            && !preset.is_empty()
        {
            return preset.chars().cycle().take(hex_len).collect();
        }
        let mut out = String::with_capacity(hex_len);
        while out.chars().count() < hex_len {
            let chunk = if let Some(seed) = self.uuid_seed {
                let count = self.hex_counter;
                self.hex_counter = self.hex_counter.wrapping_add(1);
                let hash: [u8; 32] =
                    Sha256::digest(format!("hex:{seed}:{count}").as_bytes()).into();
                encode_hex(&hash)
            } else {
                let u = uuid::Uuid::new_v4();
                encode_hex(u.as_bytes())
            };
            out.push_str(&chunk);
        }
        out.chars().take(hex_len).collect()
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(char::from(HEX[(b >> 4) as usize]));
        s.push(char::from(HEX[(b & 0x0f) as usize]));
    }
    s
}

/// Format `SystemTime` as `YYYY-MM-DDTHH:MM:SS.sssZ` (matching JS `Date.prototype.toISOString()`).
pub fn format_system_time_iso(time: SystemTime) -> String {
    let dur = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_secs = dur.as_secs() as i64;
    let millis = dur.subsec_millis();
    format_epoch_iso(total_secs, millis)
}

fn format_epoch_iso(total_secs: i64, millis: u32) -> String {
    let days = total_secs.div_euclid(86_400);
    let rem_secs = total_secs.rem_euclid(86_400);
    let hour = rem_secs / 3600;
    let minute = (rem_secs % 3600) / 60;
    let second = rem_secs % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

// Howard Hinnant's civil_from_days algorithm (epoch 1970-01-01).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

// Inverse of civil_from_days: days since 1970-01-01.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_iso_millis(iso: &str) -> Option<u64> {
    // Expect YYYY-MM-DDTHH:MM:SS(.sss)?Z
    let s = iso.trim().strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut dp = date.split('-');
    let year: i64 = dp.next()?.parse().ok()?;
    let month: i64 = dp.next()?.parse().ok()?;
    let day: i64 = dp.next()?.parse().ok()?;
    if dp.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (hms, ms_str) = match time.split_once('.') {
        Some((h, m)) => (h, Some(m)),
        None => (time, None),
    };
    let mut tp = hms.split(':');
    let hour: i64 = tp.next()?.parse().ok()?;
    let min: i64 = tp.next()?.parse().ok()?;
    let sec: i64 = tp.next()?.parse().ok()?;
    if tp.next().is_some()
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&min)
        || !(0..=59).contains(&sec)
    {
        return None;
    }
    let millis: i64 = match ms_str {
        Some(m) => {
            let trimmed: String = m.chars().take(3).collect();
            let val: i64 = trimmed.parse().ok()?;
            match trimmed.len() {
                1 => val * 100,
                2 => val * 10,
                3 => val,
                _ => return None,
            }
        }
        None => 0,
    };
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3600 + min * 60 + sec;
    if secs < 0 {
        return None;
    }
    Some(
        (secs as u64)
            .saturating_mul(1000)
            .saturating_add(millis as u64),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_uuid_and_iso_when_seeded() {
        let mut e = RequestEntropy {
            now_iso: Some("2026-11-30T10:00:00.000Z".to_string()),
            uuid_seed: Some(42),
            random_hex: Some("deadbeef".to_string()),
            ..Default::default()
        };
        assert_eq!(e.now_iso(), "2026-11-30T10:00:00.000Z");
        let u1 = e.next_uuid();
        let u2 = e.next_uuid();
        assert_ne!(u1, u2);
        assert_eq!(u1.len(), 36);
        assert_eq!(&u1[14..15], "4");

        let mut e2 = RequestEntropy {
            uuid_seed: Some(42),
            ..Default::default()
        };
        assert_eq!(e2.next_uuid(), u1);
        assert_eq!(e2.next_uuid(), u2);
        assert_eq!(e.next_random_hex(6), "deadbe");
    }

    #[test]
    fn epoch_iso_formatting() {
        assert_eq!(format_epoch_iso(0, 0), "1970-01-01T00:00:00.000Z");
        // 2026-11-30T12:34:56.789Z = 1796042096
        assert_eq!(
            format_epoch_iso(1_796_042_096, 789),
            "2026-11-30T12:34:56.789Z"
        );
        let e = RequestEntropy {
            now_iso: Some("2026-11-30T12:34:56.789Z".to_string()),
            ..Default::default()
        };
        assert_eq!(e.now_millis(), 1_796_042_096_789);
    }

    #[test]
    fn default_entropy_produces_valid_iso_and_uuid() {
        let mut e = RequestEntropy::default();
        let iso = e.now_iso();
        assert!(iso.ends_with('Z'));
        assert_eq!(iso.len(), 24);
        let u = e.next_uuid();
        assert_eq!(u.len(), 36);
    }
}
