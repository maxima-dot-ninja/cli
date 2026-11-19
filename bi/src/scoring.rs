//! The scoring engine. Every factor becomes a number from 0 to 1 before a weight touches it, so
//! no factor can drown the others by its units: 15,000 searches and a KD of 3 weigh in on one scale.

use crate::config::Config;
use crate::run::{round, Mandate};
use serde::{Deserialize, Serialize};

/// How far a claim can be trusted, strongest first.
/// - Verified: bi fetched the page and checked it.
/// - High: a raw number from Ahrefs or Exa.
/// - Medium: a model's judgment, or a check that only matched a phrase.
/// - Low: the data was missing or the check could not run, so a neutral default stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Confidence {
    Verified,
    High,
    Medium,
    Low,
}

impl Confidence {
    pub fn needs_checking(self) -> bool {
        self >= Confidence::Medium
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Trend {
    Growing,
    Flat,
    Falling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Intensity {
    High,
    Medium,
    Low,
}

/// One keyword idea from the seed phase.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keyword {
    pub keyword: String,
    pub volume: u64,
    pub kd: Option<u32>,
    /// USD cents, as Ahrefs sends it.
    pub cpc: Option<u64>,
    /// matching_terms or related_terms.
    pub source: String,
    /// The seed keyword it was expanded from.
    pub seed: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rejected {
    pub keyword: String,
    pub volume: u64,
    pub kd: Option<u32>,
    pub reason: String,
}

/// KD at or above this scores 0.
pub const KD_CEILING: f64 = 20.0;
/// A CPC at or above $5.00 scores 1.
pub const CPC_CEILING_CENTS: f64 = 500.0;
/// Last 12 months against the 12 before them: more than 10% up is growing, more than 10% down is
/// falling. A year against a year cancels out the seasons.
const TREND_BAND: f64 = 0.10;

/// Lower KD is better. A KD of 0 scores 1, and the divisor is a constant, so it never divides by 0.
pub fn norm_kd(kd: u32) -> f64 {
    (KD_CEILING - f64::from(kd).min(KD_CEILING)) / KD_CEILING
}

/// Volume on a log scale against the biggest keyword in the run, so 15,000 searches beat 1,500
/// without making 1,500 worthless.
pub fn norm_volume(volume: u64, max_volume: u64) -> f64 {
    if max_volume == 0 {
        return 0.0;
    }
    ((volume as f64).ln_1p() / (max_volume as f64).ln_1p()).min(1.0)
}

pub fn norm_cpc(cents: u64) -> f64 {
    (cents as f64).min(CPC_CEILING_CENTS) / CPC_CEILING_CENTS
}

pub fn norm_trend(trend: Trend) -> f64 {
    match trend {
        Trend::Growing => 1.0,
        Trend::Flat => 0.5,
        Trend::Falling => 0.0,
    }
}

/// Results on page 1 that are not dead, not a PDF and not behind a gate, out of 10.
pub fn norm_serp(good_results: usize) -> f64 {
    good_results.min(10) as f64 / 10.0
}

/// High-intensity complaints against the keyword with the most of them.
pub fn norm_pain(high_quotes: usize, max_high_quotes: usize) -> f64 {
    if max_high_quotes == 0 {
        return 0.0;
    }
    (high_quotes as f64 / max_high_quotes as f64).min(1.0)
}

/// The six factors of one keyword, each already 0 to 1.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Factors {
    pub volume: f64,
    pub kd: f64,
    pub cpc: f64,
    pub trend: f64,
    pub serp_quality: f64,
    pub pain: f64,
}

impl Factors {
    pub fn score(&self, config: &Config) -> f64 {
        let weighted = [
            (config.weight_volume, self.volume),
            (config.weight_kd, self.kd),
            (config.weight_cpc, self.cpc),
            (config.weight_trend, self.trend),
            (config.weight_serp_quality, self.serp_quality),
            (config.weight_pain, self.pain),
        ];
        round(weighted.iter().map(|(weight, factor)| weight * factor).sum(), 3)
    }

    pub fn rounded(self) -> Self {
        Self {
            volume: round(self.volume, 3),
            kd: round(self.kd, 3),
            cpc: round(self.cpc, 3),
            trend: round(self.trend, 3),
            serp_quality: round(self.serp_quality, 3),
            pain: round(self.pain, 3),
        }
    }
}

/// The year-over-year label for a monthly history, oldest month first, and how sure it is.
pub fn trend(volumes: &[u64]) -> (Trend, Confidence) {
    if volumes.len() < 13 {
        return (Trend::Flat, Confidence::Low);
    }
    let split = volumes.len() - 12;
    let recent = mean(&volumes[split..]);
    let prior = mean(&volumes[split.saturating_sub(12)..split]);
    let confidence = if split >= 12 { Confidence::High } else { Confidence::Medium };
    if prior == 0.0 {
        return match recent > 0.0 {
            true => (Trend::Growing, Confidence::Medium),
            false => (Trend::Flat, Confidence::Low),
        };
    }
    let change = recent / prior - 1.0;
    if change > TREND_BAND {
        return (Trend::Growing, confidence);
    }
    if change < -TREND_BAND {
        return (Trend::Falling, confidence);
    }
    (Trend::Flat, confidence)
}

fn mean(values: &[u64]) -> f64 {
    match values.is_empty() {
        true => 0.0,
        false => values.iter().sum::<u64>() as f64 / values.len() as f64,
    }
}

/// The keywords the paid phases research, biggest first, and every other one with the reason it
/// was left out. Phases 2 to 6 all call this, so they all work on exactly the same list.
pub fn candidates(seed: &[Keyword], mandate: &Mandate) -> (Vec<Keyword>, Vec<Rejected>) {
    let mut kept = Vec::new();
    let mut rejected = Vec::new();
    for keyword in seed {
        match left_out(keyword, mandate, kept.len()) {
            Some(reason) => rejected.push(rejection(keyword, reason)),
            None => kept.push(keyword.clone()),
        }
    }
    (kept, rejected)
}

/// Why a keyword does not go on to research, given how many already do. None means it goes on.
fn left_out(keyword: &Keyword, mandate: &Mandate, kept: usize) -> Option<String> {
    let limits = &mandate.must_have;
    if keyword.volume < limits.min_volume {
        return Some(format!("volume {} is below the minimum of {}", keyword.volume, limits.min_volume));
    }
    let Some(kd) = keyword.kd else {
        return Some("Ahrefs has no keyword difficulty for it".to_string());
    };
    if kd > limits.max_kd {
        return Some(format!("KD {kd} is above the limit of {}", limits.max_kd));
    }
    if kept >= mandate.max_keywords {
        return Some(format!(
            "it is outside the top {} by volume, which is the max_keywords cap",
            mandate.max_keywords
        ));
    }
    None
}

pub fn rejection(keyword: &Keyword, reason: String) -> Rejected {
    Rejected { keyword: keyword.keyword.clone(), volume: keyword.volume, kd: keyword.kd, reason }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kd_zero_scores_one_and_never_divides_by_zero() {
        assert_eq!(norm_kd(0), 1.0);
        assert_eq!(norm_kd(10), 0.5);
        assert_eq!(norm_kd(20), 0.0);
        assert_eq!(norm_kd(85), 0.0);
        assert!(norm_kd(0).is_finite());
    }

    #[test]
    fn volume_uses_a_log_scale() {
        assert_eq!(norm_volume(15_000, 15_000), 1.0);
        assert_eq!(norm_volume(0, 15_000), 0.0);
        let tenth = norm_volume(1_500, 15_000);
        let expected = (1_501f64).ln() / (15_001f64).ln();
        assert!((tenth - expected).abs() < 1e-12);
        // On a straight line a tenth of the volume would score 0.1. On a log scale it keeps most of it.
        assert!(tenth > 0.7 && tenth < 0.8);
        assert_eq!(norm_volume(0, 0), 0.0);
    }

    #[test]
    fn every_factor_stays_between_zero_and_one() {
        for value in [0u64, 1, 250, 499, 500, 10_000] {
            assert!((0.0..=1.0).contains(&norm_cpc(value)));
        }
        assert_eq!(norm_cpc(608), 1.0);
        assert_eq!(norm_serp(14), 1.0);
        assert_eq!(norm_pain(3, 0), 0.0);
        assert_eq!(norm_pain(3, 6), 0.5);
        assert_eq!(norm_trend(Trend::Growing), 1.0);
        assert_eq!(norm_trend(Trend::Falling), 0.0);
    }

    #[test]
    fn the_score_is_the_weighted_sum_of_normalized_factors() {
        let config = Config::default();
        let best = Factors { volume: 1.0, kd: 1.0, cpc: 1.0, trend: 1.0, serp_quality: 1.0, pain: 1.0 };
        assert_eq!(best.score(&config), 1.0);
        // A huge keyword with nothing else going for it cannot outrank the volume weight.
        let only_volume =
            Factors { volume: 1.0, kd: 0.0, cpc: 0.0, trend: 0.0, serp_quality: 0.0, pain: 0.0 };
        assert_eq!(only_volume.score(&config), 0.3);
    }

    #[test]
    fn a_year_against_a_year_labels_the_trend() {
        let flat: Vec<u64> = vec![100; 24];
        assert_eq!(trend(&flat), (Trend::Flat, Confidence::High));
        let growing: Vec<u64> = [vec![100; 12], vec![150; 12]].concat();
        assert_eq!(trend(&growing).0, Trend::Growing);
        let falling: Vec<u64> = [vec![200; 12], vec![100; 12]].concat();
        assert_eq!(trend(&falling).0, Trend::Falling);
        assert_eq!(trend(&[5, 6, 7]), (Trend::Flat, Confidence::Low));
    }

    #[test]
    fn candidates_apply_the_limits_then_the_cap() {
        let mandate = Mandate::parse(r#"{"seed_keywords":["x"],"max_keywords":1}"#).unwrap();
        let row = |keyword: &str, volume, kd| Keyword {
            keyword: keyword.into(),
            volume,
            kd,
            cpc: None,
            source: "matching_terms".into(),
            seed: "x".into(),
        };
        let seed =
            [row("a", 900, Some(3)), row("b", 800, Some(40)), row("c", 700, None), row("d", 600, Some(1))];
        let (kept, rejected) = candidates(&seed, &mandate);
        assert_eq!(kept.iter().map(|k| k.keyword.as_str()).collect::<Vec<_>>(), ["a"]);
        assert_eq!(rejected.len(), 3);
        assert!(rejected[0].reason.contains("KD 40"));
        assert!(rejected[1].reason.contains("no keyword difficulty"));
        assert!(rejected[2].reason.contains("max_keywords"));
    }
}
