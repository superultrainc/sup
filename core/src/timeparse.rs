//! GitHub sends every time as `2026-01-02T03:04:05Z`; reading that shape by hand
//! skips chrono's general parser, which still handles anything else.

use std::fmt;

use chrono::{DateTime, NaiveDate, Utc};
use serde::de::{Deserializer, Error, Visitor};

fn parse_github(s: &[u8]) -> Option<DateTime<Utc>> {
    let [
        y @ ..,
        b'-',
        m1,
        m2,
        b'-',
        d1,
        d2,
        b'T',
        h1,
        h2,
        b':',
        n1,
        n2,
        b':',
        s1,
        s2,
        b'Z',
    ] = s
    else {
        return None;
    };
    let number = |digits: &[u8]| {
        digits.iter().try_fold(0u32, |n, d| {
            d.is_ascii_digit().then(|| n * 10 + u32::from(d - b'0'))
        })
    };
    let year: &[u8; 4] = y.try_into().ok()?;
    let date = NaiveDate::from_ymd_opt(
        number(year)? as i32,
        number(&[*m1, *m2])?,
        number(&[*d1, *d2])?,
    )?;
    let time = date.and_hms_opt(
        number(&[*h1, *h2])?,
        number(&[*n1, *n2])?,
        number(&[*s1, *s2])?,
    )?;
    Some(time.and_utc())
}

struct TimeVisitor;

impl<'de> Visitor<'de> for TimeVisitor {
    type Value = Option<DateTime<Utc>>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an RFC 3339 time or null")
    }

    fn visit_str<E: Error>(self, s: &str) -> Result<Self::Value, E> {
        match parse_github(s.as_bytes()) {
            Some(t) => Ok(Some(t)),
            None => s.parse().map(Some).map_err(E::custom),
        }
    }

    fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_str(self)
    }
}

pub fn option<'de, D: Deserializer<'de>>(d: D) -> Result<Option<DateTime<Utc>>, D::Error> {
    d.deserialize_option(TimeVisitor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_chrono_on_good_and_bad_times() {
        let good = "2026-02-28T23:59:59Z";
        let mut cases: Vec<String> = [good, "2024-02-29T00:00:00Z", "2026-02-29T00:00:00Z"]
            .map(String::from)
            .into();
        // Every byte replaced, which covers bad digits, separators, ranges and zones.
        for at in 0..good.len() {
            for c in "0123456789-:TZ+. az".chars() {
                let mut s = good.to_string();
                s.replace_range(at..at + 1, c.encode_utf8(&mut [0; 4]));
                cases.push(s);
            }
        }
        for s in cases {
            let want = s.parse::<DateTime<Utc>>().ok();
            if let Some(got) = parse_github(s.as_bytes()) {
                assert_eq!(Some(got), want, "{s}");
            }
        }
        assert!(parse_github(good.as_bytes()).is_some());
    }
}
