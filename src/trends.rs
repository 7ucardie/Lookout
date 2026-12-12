//! How fast a disk fills: Lookout keeps a sample of each disk's use every ten minutes in a small file
//! next to its list, and estimates from the last days when it will be full. Only numbers it already
//! showed; nothing is asked for this.

use std::path::PathBuf;

/// One sample: when (Unix seconds), how much was used and the size, in bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub at: i64,
    pub used: f64,
    pub total: f64,
}

/// `<target>\t<mount>\t<at>\t<used>\t<total>` lines.
pub fn parse(text: &str) -> Vec<(String, String, Sample)> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let [target, mount, at, used, total] = f.as_slice() else {
                return None;
            };
            Some((
                target.to_string(),
                mount.to_string(),
                Sample {
                    at: at.parse().ok()?,
                    used: used.parse().ok()?,
                    total: total.parse().ok()?,
                },
            ))
        })
        .collect()
}

pub fn line(target: &str, mount: &str, s: Sample) -> String {
    format!(
        "{target}\t{mount}\t{}\t{:.0}\t{:.0}\n",
        s.at, s.used, s.total
    )
}

/// Days until full from a least-squares line through the samples of the last two weeks, or None
/// when it is not filling, or there is too little to say (under a day of samples).
pub fn days_to_full(samples: &[Sample], now: i64) -> Option<f64> {
    let recent: Vec<&Sample> = samples
        .iter()
        .filter(|s| now - s.at <= 14 * 86_400)
        .collect();
    let (first, last) = (recent.first()?, recent.last()?);
    if last.at - first.at < 86_400 || recent.len() < 3 {
        return None;
    }
    let n = recent.len() as f64;
    let mx = recent.iter().map(|s| s.at as f64).sum::<f64>() / n;
    let my = recent.iter().map(|s| s.used).sum::<f64>() / n;
    let (mut num, mut den) = (0.0, 0.0);
    for s in &recent {
        num += (s.at as f64 - mx) * (s.used - my);
        den += (s.at as f64 - mx).powi(2);
    }
    let per_sec = num / den;
    if per_sec <= 0.0 || den == 0.0 {
        return None;
    }
    let left = (last.total - last.used).max(0.0);
    Some(left / per_sec / 86_400.0)
}

pub fn words(days: f64) -> String {
    match days {
        d if d < 1.0 => "within a day".into(),
        d if d < 60.0 => format!("in about {d:.0} days"),
        _ => "not soon".into(),
    }
}

pub fn file() -> Option<PathBuf> {
    crate::targets::dir().map(|d| d.join("disk-history"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_reads_back() {
        let s = Sample {
            at: 100,
            used: 5e9,
            total: 1e10,
        };
        let text = line("devbox", "/", s) + "broken line\n";
        assert_eq!(parse(&text), vec![("devbox".into(), "/".into(), s)]);
    }

    #[test]
    fn a_disk_that_fills_gets_a_date() {
        let day = 86_400;
        // 1 GB a day on a 100 GB disk with 80 GB used: about 20 days.
        let samples: Vec<Sample> = (0..5)
            .map(|i| Sample {
                at: i * day,
                used: 76e9 + i as f64 * 1e9,
                total: 100e9,
            })
            .collect();
        let d = days_to_full(&samples, 4 * day).unwrap();
        assert!((d - 20.0).abs() < 0.01, "{d}");
        assert_eq!(words(d), "in about 20 days");
        let flat: Vec<Sample> = samples
            .iter()
            .map(|s| Sample { used: 50e9, ..*s })
            .collect();
        assert_eq!(days_to_full(&flat, 4 * day), None);
        assert_eq!(days_to_full(&samples[..2], day), None);
        assert_eq!(words(0.5), "within a day");
    }
}
