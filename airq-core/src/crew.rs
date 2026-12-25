//! Shift plans for outdoor crews: an hourly smoke and heat forecast in, the actions a jurisdiction's
//! rules require out, at the hour they start.
//!
//! The engine knows no law. Thresholds, wording and citations live in a rulebook (`rulebooks/*.json`),
//! one per jurisdiction; California's and Turkey's ship embedded (`rulebook("US-CA" | "TR")`).
//!
//! The one piece of science here is the NowCast. Cal/OSHA §5141.1 is written against the *current*
//! AQI, which AirNow computes as a NowCast over the last 12 hours. A model's `us_aqi` is usually the
//! 24-hour average (Open-Meteo's is), and that lags a smoke front by most of a shift: measured on
//! Open-Meteo, a spike to 55 µg/m³ in the latest hour reads AQI 149 as a NowCast and ~55 as a daily
//! mean. So the forecast hands in raw hourly PM2.5 and the AQI is made here.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// One forecast hour as an upstream gives it. `time` is local ISO, `2026-10-24T13:00`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct RawHour {
    pub time: String,
    pub pm25: Option<f64>,
    pub temp_c: Option<f64>,
    /// Relative humidity, %: with `temp_c` it gives the heat index.
    #[serde(default)]
    pub rh: Option<f64>,
    /// PM10, µg/m³: Turkey's national index is built on it.
    #[serde(default)]
    pub pm10: Option<f64>,
    /// `pm25` is not a forecast for this hour but a number held from elsewhere (the last monitor
    /// reading when the forecast is down). It can raise an alarm; it cannot make the hour clear.
    #[serde(default)]
    pub held: bool,
}

/// One hour with every metric a rulebook may name.
#[derive(Debug, Clone, Serialize)]
pub struct Hour {
    pub time: String,
    pub metrics: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Rule {
    pub id: String,
    pub group: String,
    pub metric: String,
    pub gte: f64,
    /// `{value}` is the metric, `{aqi}` the hour's NowCast AQI.
    pub action: String,
    pub cite: String,
    /// `law` (a binding threshold) or `guidance` (official advice with no legal force). Absent = law,
    /// which is what every rule in the first rulebook was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basis: Option<String>,
    /// The action in other languages, by code: `{"en": "…"}`. `Rulebook::localized` picks one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub i18n: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Rulebook {
    pub jurisdiction: String,
    pub name: String,
    pub rules: Vec<Rule>,
    /// The clear-window line, `{first}` and `{last}` being clock times. English when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear_text: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub clear_i18n: BTreeMap<String, String>,
    /// The line for hours a rule could not be checked in, same placeholders. English when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap_text: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gap_i18n: BTreeMap<String, String>,
    /// Language the `action` strings are written in; `localized` is a no-op for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    /// The documents the rules cite, `{id, title, url, basis}`, so a page can print them. Data only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Rulebook {
    /// The same rules with every action (and the clear-window and gap lines) in `lang` where the rulebook has
    /// it, the original wording where it does not. Thresholds never change with the language.
    pub fn localized(&self, lang: &str) -> Rulebook {
        let mut b = self.clone();
        if b.lang.as_deref() == Some(lang) {
            return b;
        }
        for r in &mut b.rules {
            if let Some(t) = r.i18n.get(lang) {
                r.action = t.clone();
            }
        }
        if let Some(t) = b.clear_i18n.get(lang) {
            b.clear_text = Some(t.clone());
        }
        if let Some(t) = b.gap_i18n.get(lang) {
            b.gap_text = Some(t.clone());
        }
        b.lang = Some(lang.into());
        b
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Action {
    pub time: String,
    pub rule: String,
    pub cite: String,
    pub text: String,
    /// `law` | `guidance`, copied from the rule; absent on the `plan` (clear window) and `no-data` lines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub basis: Option<String>,
}

/// What a building's air handler should do with outside air (Track 3 of the hackathon: BMS).
#[derive(Debug, Clone, Serialize)]
pub struct BmsSignal {
    pub threshold_aqi: u32,
    /// First hour the NowCast AQI reaches the threshold: close outside-air dampers, recirculate.
    pub recirculate_at: Option<String>,
    /// Start of the day's last clear stretch: from here to midnight every hour has a reading and stays
    /// below. Someone opens dampers by it, so a lull before smoke returns, or before a gap, is not it.
    pub resume_at: Option<String>,
    pub peak_aqi: Option<u32>,
    /// Hours of the day with no PM2.5 reading or no NowCast: with any, "never reached" is true only of the others.
    pub unknown_hours: usize,
    /// The same hours as unbroken runs, `[first, last]`, so a reader knows when to look outside.
    pub unknown_at: Vec<[String; 2]>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShiftPlan {
    pub jurisdiction: String,
    pub hours: Vec<Hour>,
    pub actions: Vec<Action>,
    pub peak_aqi: Option<u32>,
    pub peak_temp_f: Option<f64>,
    pub bms: BmsSignal,
    pub confidence: Confidence,
}

/// What the plan can be checked against: satellite fire detections and a ground monitor.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Context {
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// VIIRS detections, `[lat, lon]`, last 24 h.
    #[serde(default)]
    pub fires: Vec<[f64; 2]>,
    pub ground: Option<Ground>,
    /// Local hours the clock jumped over (`2026-03-08T02:00`): they do not exist, so they are no gap.
    #[serde(default)]
    pub skipped: Vec<String>,
    /// Local hours the clock went back over (`2026-11-01T01:00`): they come twice under one name.
    #[serde(default)]
    pub repeated: Vec<String>,
}

/// The latest hourly PM2.5 from regulatory monitors near the place (AirNow).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Ground {
    /// Local hour of the reading, same format as the forecast's.
    pub time: String,
    /// Median of the nearest monitors, µg/m³.
    pub pm25: f64,
    pub stations: u32,
    pub nearest: String,
    pub nearest_km: f64,
    /// Where the nearest monitor stands, so a camera view can pin it on the horizon.
    #[serde(default)]
    pub nearest_lat: Option<f64>,
    #[serde(default)]
    pub nearest_lon: Option<f64>,
    /// Whose monitor: "AirNow" when absent, else e.g. "ÇŞİDB" (Turkey's national network).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FireNote {
    pub nearest_km: f64,
    pub direction: &'static str,
    /// The exact bearing to the nearest detection, degrees from north; `direction` is its 8-point label.
    pub bearing_deg: f64,
    pub within_50km: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroundNote {
    #[serde(flatten)]
    pub reading: Ground,
    pub model_pm25: f64,
    pub divergence: f64,
    /// How the forecast was scaled at the reading's hour; fades to 1 over ~12 h either side.
    pub factor: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Confidence {
    /// `sensor-confirmed` | `model-adjusted` | `model-only`.
    pub level: &'static str,
    pub fire: Option<FireNote>,
    pub ground: Option<GroundNote>,
    pub notes: Vec<String>,
}

/// A fire this close is where a 40 km smoke model reads lowest.
pub const FIRE_WARN_KM: f64 = 50.0;
/// How far a detection is looked for at all.
const FIRE_LOOK_KM: f64 = 200.0;
/// Model and monitor within 1.5× of each other count as agreeing.
pub const AGREE_DIVERGENCE: f64 = 1.5;
/// Bounds of a ground correction: a low monitor may halve the forecast, a high one triple it.
pub const MIN_FACTOR: f64 = 0.5;
pub const MAX_FACTOR: f64 = 3.0;
/// e-folding time of a ground correction, hours.
pub const CORRECTION_HOURS: f64 = 12.0;

pub const METRICS: [&str; 11] = [
    "us_aqi_pm25",
    "pm25_nowcast_ugm3",
    "pm25_ugm3",
    "pm25_24h_ugm3",
    "pm10_ugm3",
    "pm10_24h_ugm3",
    "temp_f",
    "temp_c",
    "rh_pct",
    "heat_index_c",
    "heat_index_f",
];

/// California, outdoor workplaces: §5141.1 smoke, §3395 heat.
pub fn us_ca() -> Rulebook {
    serde_json::from_str(include_str!("../rulebooks/us-ca.json")).expect("embedded rulebook parses")
}

/// Turkey: national air quality index bands and heat guidance. Mostly guidance, labelled per rule.
pub fn tr() -> Rulebook {
    serde_json::from_str(include_str!("../rulebooks/tr.json")).expect("embedded rulebook parses")
}

/// An embedded rulebook by jurisdiction code: "US-CA", "TR".
pub fn rulebook(id: &str) -> Option<Rulebook> {
    match id {
        "US-CA" => Some(us_ca()),
        "TR" => Some(tr()),
        _ => None,
    }
}

/// NWS heat index (Rothfusz regression with its two adjustments), °F in, °F out. Below ~80 °F the
/// simple Steadman form, as the NWS does. Humidity in %.
pub fn heat_index_f(t: f64, rh: f64) -> f64 {
    let simple = 0.5 * (t + 61.0 + (t - 68.0) * 1.2 + rh * 0.094);
    if (simple + t) / 2.0 < 80.0 {
        return simple;
    }
    let mut hi = -42.379 + 2.049_015_23 * t + 10.143_331_27 * rh - 0.224_755_41 * t * rh - 0.006_837_83 * t * t
        - 0.054_817_17 * rh * rh
        + 0.001_228_74 * t * t * rh
        + 0.000_852_82 * t * rh * rh
        - 0.000_001_99 * t * t * rh * rh;
    if rh < 13.0 && (80.0..=112.0).contains(&t) {
        hi -= ((13.0 - rh) / 4.0) * ((17.0 - (t - 95.0).abs()) / 17.0).sqrt();
    } else if rh > 85.0 && (80.0..=87.0).contains(&t) {
        hi += ((rh - 85.0) / 10.0) * ((87.0 - t) / 5.0);
    }
    hi
}

/// Trailing 24-hour mean at every hour; needs 18 of the 24 values, as a daily mean usually does.
fn mean_24h(v: &[Option<f64>]) -> Vec<Option<f64>> {
    (0..v.len())
        .map(|i| {
            let w: Vec<f64> = v[i.saturating_sub(23)..=i].iter().flatten().copied().collect();
            (w.len() >= 18).then(|| w.iter().sum::<f64>() / w.len() as f64)
        })
        .collect()
}

/// EPA NowCast for PM2.5, `recent_first[0]` being the latest hour, up to 12 hours used.
///
/// Weight factor w = max(min/max, 0.5); NowCast = Σ wⁱ·cᵢ / Σ wⁱ over valid hours. Needs two of
/// the three latest hours, as AirNow does; otherwise there is no current value.
pub fn nowcast_pm25(recent_first: &[Option<f64>]) -> Option<f64> {
    let window = &recent_first[..recent_first.len().min(12)];
    if window.iter().take(3).filter(|c| c.is_some()).count() < 2 {
        return None;
    }
    let valid: Vec<f64> = window.iter().flatten().map(|c| c.max(0.0)).collect();
    let max = valid.iter().cloned().fold(0.0, f64::max);
    let min = valid.iter().cloned().fold(f64::INFINITY, f64::min);
    let w = if max > 0.0 { (min / max).max(0.5) } else { 1.0 };
    let (mut num, mut den) = (0.0, 0.0);
    for (i, c) in window.iter().enumerate() {
        if let Some(c) = c {
            let k = w.powi(i as i32);
            num += k * c.max(0.0);
            den += k;
        }
    }
    // EPA truncates the NowCast to 0.1 µg/m³ before it is turned into an AQI.
    Some((num / den * 10.0 + 1e-9).floor() / 10.0)
}

/// NowCast at every hour of a chronological series.
pub fn nowcast_series(pm25: &[Option<f64>]) -> Vec<Option<f64>> {
    (0..pm25.len())
        .map(|i| {
            let back: Vec<Option<f64>> = pm25[..=i].iter().rev().cloned().collect();
            nowcast_pm25(&back)
        })
        .collect()
}

pub fn metrics(raw: &[RawHour]) -> Vec<Hour> {
    // An average in a forecast hour is made of forecasts only: a clean reading held in the hours
    // before it would hide the smoke in this one.
    let own_kind = |series: fn(&[Option<f64>]) -> Vec<Option<f64>>| -> Vec<Option<f64>> {
        let all = series(&raw.iter().map(|h| h.pm25).collect::<Vec<_>>());
        let forecast = series(&raw.iter().map(|h| h.pm25.filter(|_| !h.held)).collect::<Vec<_>>());
        raw.iter().zip(all.into_iter().zip(forecast)).map(|(h, (a, f))| if h.held { a } else { f }).collect()
    };
    let now = own_kind(nowcast_series);
    let pm25_24 = own_kind(mean_24h);
    let pm10_24 = mean_24h(&raw.iter().map(|h| h.pm10).collect::<Vec<_>>());
    raw.iter()
        .zip(now)
        .enumerate()
        .map(|(i, (h, nc))| {
            let mut m = BTreeMap::new();
            if let Some(v) = h.pm25.filter(|_| !h.held) {
                m.insert("pm25_ugm3".into(), v);
            }
            if let Some(v) = pm25_24[i] {
                m.insert("pm25_24h_ugm3".into(), v);
            }
            if let Some(v) = h.pm10 {
                m.insert("pm10_ugm3".into(), v);
            }
            if let Some(v) = pm10_24[i] {
                m.insert("pm10_24h_ugm3".into(), v);
            }
            if let (Some(c), Some(rh)) = (h.temp_c, h.rh) {
                let f = heat_index_f(c * 9.0 / 5.0 + 32.0, rh);
                m.insert("rh_pct".into(), rh);
                m.insert("heat_index_f".into(), f);
                m.insert("heat_index_c".into(), (f - 32.0) * 5.0 / 9.0);
            }
            if let Some(v) = nc {
                m.insert("pm25_nowcast_ugm3".into(), v);
                m.insert("us_aqi_pm25".into(), crate::pm25_aqi(v) as f64);
            }
            if let Some(c) = h.temp_c {
                m.insert("temp_c".into(), c);
                m.insert("temp_f".into(), c * 9.0 / 5.0 + 32.0);
            }
            Hour { time: h.time.clone(), metrics: m }
        })
        .collect()
}

fn crossed(h: &Hour, r: &Rule) -> bool {
    h.metrics.get(&r.metric).is_some_and(|v| *v >= r.gte)
}

/// The hour's own reading behind a metric. An average still has a value in an hour that was not
/// read: enough to raise an alarm, never enough to call that hour clear.
fn reading_behind(metric: &str) -> &str {
    match metric {
        "us_aqi_pm25" | "pm25_nowcast_ugm3" | "pm25_24h_ugm3" => "pm25_ugm3",
        "pm10_24h_ugm3" => "pm10_ugm3",
        m => m,
    }
}

/// The metrics that look back over earlier hours.
const AVERAGES: [&str; 4] = ["us_aqi_pm25", "pm25_nowcast_ugm3", "pm25_24h_ugm3", "pm10_24h_ugm3"];

/// Whether the hour has the numbers this rule is checked with. Without them the rule is neither
/// crossed nor kept: the hour is unknown.
fn checkable(h: &Hour, r: &Rule) -> bool {
    h.metrics.contains_key(&r.metric) && h.metrics.contains_key(reading_behind(&r.metric))
}

/// Unbroken runs of the hours `keep` picks, as each run's first and last hour. `hours` has a row
/// for every hour there was (see `every_hour`), so neighbours in it are neighbours in time, also on
/// a night when the clock jumps and their names are not.
fn runs(hours: &[Hour], keep: impl Fn(&Hour) -> bool) -> Vec<(&Hour, &Hour)> {
    hours
        .split(|h| !keep(h))
        .filter_map(|run| Some((run.first()?, run.last()?)))
        .collect()
}

fn render(r: &Rule, h: &Hour) -> String {
    let v = h.metrics[&r.metric];
    let value = if r.metric.ends_with("ugm3") { format!("{v:.1}") } else { format!("{v:.0}") };
    let aqi = h.metrics.get("us_aqi_pm25").map_or("?".into(), |a| format!("{a:.0}"));
    r.action.replace("{value}", &value).replace("{aqi}", &aqi)
}

/// For each group, the most severe rule crossed in the shift, at the first hour it is crossed; then
/// every unbroken run of clear hours as a window for heavy work. Clear means every rule was checked
/// and none crossed. An hour a rule could not be checked in is unknown: it is in no window, and the
/// plan names it in a `no-data` line, so a plan with no lines at all is a day that was checked.
pub fn plan(hours: &[Hour], book: &Rulebook) -> Vec<Action> {
    let mut groups: Vec<&str> = Vec::new();
    for r in &book.rules {
        if !groups.contains(&r.group.as_str()) {
            groups.push(&r.group);
        }
    }
    let mut out = Vec::new();
    for g in groups {
        let mut rules: Vec<&Rule> = book.rules.iter().filter(|r| r.group == g).collect();
        rules.sort_by(|a, b| b.gte.total_cmp(&a.gte));
        for r in rules {
            if let Some(h) = hours.iter().find(|h| crossed(h, r)) {
                out.push(Action {
                    time: h.time.clone(),
                    rule: r.id.clone(),
                    cite: r.cite.clone(),
                    text: render(r, h),
                    basis: Some(r.basis.clone().unwrap_or_else(|| "law".into())),
                });
                break;
            }
        }
    }
    let line = |rule: &str, text: &str, (first, last): (&Hour, &Hour)| Action {
        time: first.time.clone(),
        rule: rule.into(),
        cite: String::new(),
        text: text.replace("{first}", clock(&first.time)).replace("{last}", clock(&last.time)),
        basis: None,
    };
    let gap_text = book
        .gap_text
        .as_deref()
        .unwrap_or("Forecast incomplete {first}–{last}: unknown, not clear. Measure on site before heavy work.");
    let clear_text = book.clear_text.as_deref().unwrap_or("Heavy work in clear hours: {first}–{last}");
    for gap in runs(hours, |h| book.rules.iter().any(|r| !checkable(h, r))) {
        out.push(line("no-data", gap_text, gap));
    }
    if !out.is_empty() {
        let clear = |h: &Hour| book.rules.iter().all(|r| checkable(h, r) && !crossed(h, r));
        for window in runs(hours, clear) {
            out.push(line("plan", clear_text, window));
        }
    }
    out.sort_by(|a, b| a.time.cmp(&b.time));
    out
}

fn clock(t: &str) -> &str {
    t.get(11..16).unwrap_or(t)
}

fn hour_of(t: &str) -> Option<u32> {
    t.get(11..13)?.parse().ok()
}

fn peak_aqi(hours: &[Hour]) -> Option<u32> {
    hours.iter().filter_map(|h| h.metrics.get("us_aqi_pm25")).map(|v| *v as u32).max()
}

pub fn bms(day: &[Hour], threshold_aqi: u32) -> BmsSignal {
    let aqi = |h: &Hour| h.metrics.get("us_aqi_pm25").map(|v| *v as u32);
    let start = day.iter().position(|h| aqi(h).is_some_and(|a| a >= threshold_aqi));
    let read = |h: &Hour| aqi(h).is_some() && h.metrics.contains_key(reading_behind("us_aqi_pm25"));
    let below = |h: &Hour| read(h) && aqi(h).is_some_and(|a| a < threshold_aqi);
    let resume = start.and_then(|_| day.get(day.iter().rposition(|h| !below(h))? + 1));
    let unread = day.iter().filter(|h| !read(h)).count();
    let peak = peak_aqi(day);
    let reason = match (start, peak) {
        (Some(s), Some(p)) => format!(
            "outdoor PM2.5 NowCast AQI reaches {threshold_aqi} at {}, peak {p}: close outside air, recirculate through MERV 13+",
            clock(&day[s].time)
        ),
        (None, Some(p)) if unread == day.len() => {
            format!("no PM2.5 forecast for this day (AQI {p} comes from an earlier or held reading): check outdoor air before ventilating")
        }
        (None, Some(p)) if unread > 0 => format!(
            "outdoor AQI is below {threshold_aqi} in the hours forecast (peak {p}), but {unread} of {} hours have no PM2.5 forecast: check outdoor air in those before ventilating",
            day.len()
        ),
        (None, Some(p)) => format!("outdoor AQI stays below {threshold_aqi} (peak {p}): normal ventilation"),
        _ => "no PM2.5 forecast".into(),
    };
    BmsSignal {
        threshold_aqi,
        recirculate_at: start.map(|s| day[s].time.clone()),
        resume_at: resume.map(|h| h.time.clone()),
        peak_aqi: peak,
        unknown_hours: unread,
        unknown_at: runs(day, |h| !read(h)).into_iter().map(|(a, b)| [a.time.clone(), b.time.clone()]).collect(),
        reason,
    }
}

pub fn fire_note(lat: f64, lon: f64, fires: &[[f64; 2]]) -> Option<FireNote> {
    let near: Vec<(f64, [f64; 2])> = fires
        .iter()
        .filter(|f| (f[0] - lat).abs() < 2.0)
        .map(|f| (crate::geo::haversine(lat, lon, f[0], f[1]), *f))
        .filter(|(km, _)| *km <= FIRE_LOOK_KM)
        .collect();
    let (km, f) = near.iter().cloned().min_by(|a, b| a.0.total_cmp(&b.0))?;
    let bearing = crate::geo::bearing(lat, lon, f[0], f[1]);
    Some(FireNote {
        nearest_km: (km * 10.0).round() / 10.0,
        direction: crate::geo::bearing_label(bearing),
        bearing_deg: bearing.round(),
        within_50km: near.iter().filter(|(d, _)| *d <= FIRE_WARN_KM).count() as u32,
    })
}

/// Scale the forecast PM2.5 by what a ground monitor saw, strongest at the reading's hour.
///
/// The factor is `merge::merge`'s answer over the model's, clamped to [0.5, 3]. Asymmetric on
/// purpose: this is a safety tool, so one monitor reading low may halve the forecast but no more,
/// and one reading high cannot invent more than a tripling. It decays as exp(-|Δh| / 12): a monitor at 05:00 says a lot
/// about 08:00 and little about tomorrow afternoon.
pub fn ground_adjust(raw: &[RawHour], g: &Ground) -> (Vec<RawHour>, Option<GroundNote>) {
    let Some(at) = raw.iter().position(|h| h.time == g.time) else { return (raw.to_vec(), None) };
    let (Some(model), Some(_)) = (raw[at].pm25.filter(|_| !raw[at].held), reading(g.pm25)) else { return (raw.to_vec(), None) };
    let merged = crate::merge::merge(Some(model), None, Some(g.pm25), None, g.stations);
    // Agreement leaves the forecast alone, so "they agree" on the page means the numbers are the model's.
    let factor = if model > 0.5 && merged.divergence >= AGREE_DIVERGENCE {
        (merged.pm25 / model).clamp(MIN_FACTOR, MAX_FACTOR)
    } else {
        1.0
    };
    let out = raw
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let k = 1.0 + (factor - 1.0) * (-(i as f64 - at as f64).abs() / CORRECTION_HOURS).exp();
            RawHour { pm25: h.pm25.map(|v| v * k), ..h.clone() }
        })
        .collect();
    let note = GroundNote {
        reading: g.clone(),
        model_pm25: (model * 10.0).round() / 10.0,
        divergence: (merged.divergence * 100.0).round() / 100.0,
        factor: (factor * 100.0).round() / 100.0,
    };
    (out, Some(note))
}

/// `given` is the monitor the caller sent, `ground` what came of comparing it with the forecast.
fn confidence(fire: Option<FireNote>, given: Option<&Ground>, ground: Option<GroundNote>) -> Confidence {
    let mut notes = Vec::new();
    if let Some(f) = fire.as_ref().filter(|f| f.nearest_km <= FIRE_WARN_KM) {
        notes.push(format!(
            "Active fire {:.0} km {} ({} VIIRS detections within 50 km, last 24 h). Smoke models read low this close: check the sky and a local sensor.",
            f.nearest_km, f.direction, f.within_50km
        ));
    }
    let level = match &ground {
        Some(g) => {
            let agree = g.divergence < AGREE_DIVERGENCE;
            notes.push(format!(
                "{} monitor {}, {:.0} km away, read {:.1} µg/m³ at {}; the model had {:.1}.{}",
                g.reading.source.as_deref().unwrap_or("AirNow"),
                g.reading.nearest,
                g.reading.nearest_km,
                g.reading.pm25,
                clock(&g.reading.time),
                g.model_pm25,
                if agree {
                    " They agree.".to_string()
                } else {
                    format!(" Forecast scaled ×{:.2} around that hour, fading over 12 hours.", g.factor)
                }
            ));
            if agree { "sensor-confirmed" } else { "model-adjusted" }
        }
        None => {
            notes.push(match given {
                Some(g) if reading(g.pm25).is_some() => format!(
                    "{} monitor {}, {:.0} km away, read {:.1} µg/m³ at {}, but the forecast has no usable value for that hour: the two were not compared.",
                    g.source.as_deref().unwrap_or("AirNow"),
                    g.nearest,
                    g.nearest_km,
                    g.pm25,
                    clock(&g.time)
                ),
                Some(g) => format!("Monitor {} sent no usable reading: the forecast is unchecked.", g.nearest),
                None => "No ground monitor within 25 km to check the model against.".into(),
            });
            "model-only"
        }
    };
    Confidence { level, fire, ground, notes }
}

/// A concentration, unless it is a missing-value code: monitors drift a little below zero in clean
/// air, but -999 is "no data", and clamped to zero it would read as the cleanest hour of the day.
fn reading(ugm3: f64) -> Option<f64> {
    (ugm3.is_finite() && ugm3 > -10.0).then_some(ugm3)
}

/// The forecast in time order with a row for every hour of `date`, of the day before it and of any
/// other day it touches: an hour the upstream left out, or filled with a missing-value code, becomes
/// a row with no value. Averages look back up to 24 hours and count rows as hours, so without this a
/// gap, or a whole missing day, would close up unseen. The clock's own changes come from the caller:
/// a `skipped` hour never was, so a row for it is dropped.
/// An hour the clock went back over has two rows; one that did not come is a row with no value too.
fn every_hour(raw: &[RawHour], date: &str, ctx: &Context) -> Vec<RawHour> {
    let named = |list: &[String], at: &str| list.iter().any(|t| t.get(..13) == Some(at));
    let mut out: Vec<RawHour> = raw
        .iter()
        .filter(|h| h.time.get(..13).is_none_or(|at| !named(&ctx.skipped, at)))
        .map(|h| RawHour {
            time: h.time.clone(),
            pm25: h.pm25.and_then(reading),
            pm10: h.pm10.and_then(reading),
            // Colder than any place on Earth, or a negative humidity, is a code and not weather.
            temp_c: h.temp_c.filter(|c| c.is_finite() && *c > -90.0),
            rh: h.rh.filter(|r| r.is_finite() && *r >= 0.0),
            held: h.held,
        })
        .collect();
    let times = || raw.iter().map(|h| h.time.as_str());
    let before = crate::date_minus_days(date, 1);
    let days: BTreeSet<&str> = times().filter_map(|t| t.get(..10)).chain([date, before.as_str()]).collect();
    for day in days {
        for hour in 0..24 {
            let at = format!("{day}T{hour:02}");
            let there = times().filter(|t| t.get(..13) == Some(at.as_str())).count();
            let due = if named(&ctx.skipped, &at) { 0 } else { 1 + usize::from(named(&ctx.repeated, &at)) };
            for _ in there..due {
                out.push(RawHour { time: format!("{at}:00"), ..Default::default() });
            }
        }
    }
    out.sort_by(|a, b| a.time.cmp(&b.time));
    out
}

/// Whether the hour is one of two rows with its name. Nobody can point at such an hour: not a reader
/// of the plan, nor a monitor's timestamp. It can warn; it is never called clear.
fn came_twice(raw: &[RawHour], time: &str) -> bool {
    raw.iter().filter(|h| h.time == time).count() > 1
}

/// The same hours with an empty row before its namesake instead of after it: when one 01:00 of two
/// came, nothing says which. `None` when there is no such pair and the order is known.
fn other_order(raw: &[RawHour]) -> Option<Vec<RawHour>> {
    let blank = |h: &RawHour| h.pm25.is_none() && h.pm10.is_none() && h.temp_c.is_none();
    let i = (1..raw.len()).find(|&i| raw[i - 1].time == raw[i].time && blank(&raw[i]))?;
    let mut out = raw.to_vec();
    out.swap(i - 1, i);
    Some(out)
}

/// The whole answer for one day and shift. `raw` should start a day early so the first shift hour
/// has its 12 hours of NowCast history.
pub fn shift_plan(raw: &[RawHour], date: &str, start: u32, end: u32, book: &Rulebook) -> ShiftPlan {
    shift_plan_with(raw, date, start, end, book, &Context::default())
}

/// `shift_plan`, checked against satellite fires and a ground monitor first.
pub fn shift_plan_with(raw: &[RawHour], date: &str, start: u32, end: u32, book: &Rulebook, ctx: &Context) -> ShiftPlan {
    let raw = every_hour(raw, date, ctx);
    let adjust = |raw: Vec<RawHour>| match &ctx.ground {
        Some(g) if !came_twice(&raw, &g.time) => ground_adjust(&raw, g),
        _ => (raw, None),
    };
    let other = other_order(&raw).map(|raw| metrics(&adjust(raw).0));
    let (raw, ground) = adjust(raw);
    let fire = match (ctx.lat, ctx.lon) {
        (Some(lat), Some(lon)) => fire_note(lat, lon, &ctx.fires),
        _ => None,
    };
    let mut all = metrics(&raw);
    // Two possible nights: every hour is as bad as in the worse of them, and an average only one of
    // them has may warn but leaves the hour unread.
    for (h, o) in all.iter_mut().zip(other.into_iter().flatten()) {
        let one_sided: Vec<&str> = AVERAGES
            .into_iter()
            .filter(|m| h.metrics.contains_key(*m) != o.metrics.contains_key(*m))
            .map(reading_behind)
            .collect();
        h.metrics.retain(|m, _| !one_sided.contains(&m.as_str()));
        for (name, v) in o.metrics.into_iter().filter(|(m, _)| !one_sided.contains(&m.as_str())) {
            h.metrics.entry(name).and_modify(|x| *x = x.max(v)).or_insert(v);
        }
    }
    for h in all.iter_mut().filter(|h| came_twice(&raw, &h.time)) {
        h.metrics.retain(|m, _| m != "pm25_ugm3" && m != "pm10_ugm3");
    }
    let day: Vec<Hour> = all.iter().filter(|h| h.time.starts_with(date)).cloned().collect();
    let shift: Vec<Hour> = day
        .iter()
        .filter(|h| hour_of(&h.time).is_some_and(|x| start <= x && x < end))
        .cloned()
        .collect();
    ShiftPlan {
        jurisdiction: book.jurisdiction.clone(),
        actions: plan(&shift, book),
        peak_aqi: peak_aqi(&shift),
        peak_temp_f: shift.iter().filter_map(|h| h.metrics.get("temp_f").copied()).reduce(f64::max),
        bms: bms(&day, 101),
        hours: shift,
        confidence: confidence(fire, ctx.ground.as_ref(), ground),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(hour: u32, pm25: f64, temp_c: f64) -> RawHour {
        RawHour { time: format!("2026-10-24T{hour:02}:00"), pm25: Some(pm25), temp_c: Some(temp_c), ..Default::default() }
    }

    #[test]
    fn nowcast_of_a_steady_level_is_that_level() {
        assert_eq!(nowcast_pm25(&[Some(40.0); 12]), Some(40.0));
        assert_eq!(crate::pm25_aqi(40.0), 112);
    }

    #[test]
    fn nowcast_follows_a_spike_the_daily_mean_hides() {
        // Latest hour 100, eleven hours of 10 before it: w = 0.5,
        // (100 + 10·Σ½ⁱ, i=1..11) / Σ½ⁱ, i=0..11 = 109.9951 / 1.99951 = 55.01 → 55.0.
        let mut h = vec![Some(100.0)];
        h.extend([Some(10.0); 11]);
        assert_eq!(nowcast_pm25(&h), Some(55.0));
        assert_eq!(crate::pm25_aqi(55.0), 149);
    }

    #[test]
    fn nowcast_needs_two_of_the_last_three_hours() {
        assert_eq!(nowcast_pm25(&[Some(30.0), None, None, Some(30.0)]), None);
        assert_eq!(nowcast_pm25(&[Some(30.0), None, Some(30.0)]), Some(30.0));
        assert_eq!(nowcast_pm25(&[Some(30.0)]), None);
    }

    #[test]
    fn california_rulebook_loads() {
        let b = us_ca();
        assert_eq!(b.jurisdiction, "US-CA");
        assert!(b.rules.iter().all(|r| METRICS.contains(&r.metric.as_str())));
    }

    #[test]
    fn smoke_above_500_is_reachable() {
        // AQI caps at 500, so the respirator rule must be a concentration, or it never fires.
        let hours = metrics(&[raw(9, 600.0, 20.0), raw(10, 600.0, 20.0)]);
        let a = plan(&hours[1..], &us_ca());
        assert_eq!(a.len(), 1, "{a:?}");
        assert_eq!(a[0].rule, "smoke-respirators");
        assert!(a[0].text.contains("600.0"), "{}", a[0].text);
    }

    #[test]
    fn shift_plan_reports_first_crossing_and_clear_window() {
        // 07–17 shift; smoke arrives at 13:00, heat 82°F (27.8 °C) from 14:00.
        let raw: Vec<RawHour> = (0..24)
            .map(|h| raw(h, if h >= 13 { 80.0 } else { 5.0 }, if h >= 14 { 27.8 } else { 20.0 }))
            .collect();
        let p = shift_plan(&raw, "2026-10-24", 7, 17, &us_ca());
        let rules: Vec<(&str, &str)> = p.actions.iter().map(|a| (clock(&a.time), a.rule.as_str())).collect();
        // 13:00 NowCast at w = 0.5: (80 + 5·0.9995) / 1.9995 = 42.5 µg/m³, AQI 118: under 151, but
        // already over the BMS threshold of 101. 14:00: (80 + 40 + 5·0.4998) / 1.9995 = 61.2 → N95s.
        assert_eq!(rules, vec![("07:00", "plan"), ("14:00", "smoke-n95"), ("14:00", "heat-shade")]);
        assert_eq!(p.actions[0].text, "Heavy work in clear hours: 07:00–13:00");
        assert_eq!(p.hours.len(), 10);
        assert_eq!(p.bms.recirculate_at.as_deref(), Some("2026-10-24T13:00"));
        assert_eq!(p.bms.resume_at, None);
    }

    fn ground(time: &str, pm25: f64) -> Ground {
        Ground {
            time: time.into(),
            pm25,
            stations: 3,
            nearest: "Fresno-Garland".into(),
            nearest_km: 4.2,
            nearest_lat: Some(36.785),
            nearest_lon: Some(-119.773),
            source: None,
        }
    }

    #[test]
    fn a_monitor_reading_three_times_the_model_raises_the_forecast_and_fades() {
        let raw: Vec<RawHour> = (0..24).map(|h| raw(h, 20.0, 18.0)).collect();
        let (out, note) = ground_adjust(&raw, &ground("2026-10-24T06:00", 60.0));
        let note = note.unwrap();
        // merge with 3 monitors at divergence 3: model weight ≈ 0.3·0.5/(1+e⁴) ≈ 0.003 → ~59.9.
        assert!((note.factor - 3.0).abs() < 0.01, "{note:?}");
        assert!((out[6].pm25.unwrap() - 59.9).abs() < 0.2);
        // 12 h later the correction is down to 1 + 2/e.
        assert!((out[18].pm25.unwrap() - 20.0 * (1.0 + 2.0 / std::f64::consts::E)).abs() < 0.3);
        let c = confidence(None, None, Some(note));
        assert_eq!(c.level, "model-adjusted");
    }

    #[test]
    fn a_low_monitor_can_halve_the_forecast_but_no_more() {
        let raw: Vec<RawHour> = (0..24).map(|h| raw(h, 20.0, 18.0)).collect();
        let (out, note) = ground_adjust(&raw, &ground("2026-10-24T06:00", 2.0));
        assert_eq!(note.unwrap().factor, 0.5);
        assert!((out[6].pm25.unwrap() - 10.0).abs() < 1e-9);
    }

    #[test]
    fn a_monitor_that_agrees_confirms_and_barely_moves_anything() {
        let raw: Vec<RawHour> = (0..24).map(|h| raw(h, 20.0, 18.0)).collect();
        let (out, note) = ground_adjust(&raw, &ground("2026-10-24T06:00", 26.0));
        assert_eq!(out[6].pm25, Some(20.0));
        assert_eq!(confidence(None, None, note).level, "sensor-confirmed");
        assert_eq!(confidence(None, None, None).level, "model-only");
    }

    #[test]
    fn ground_correction_can_flip_the_plan_to_n95s() {
        // Model says 25 µg/m³ all day (AQI 81); the monitor at 06:00 says 75 (AQI 161).
        let raw: Vec<RawHour> = (0..24).map(|h| raw(h, 25.0, 18.0)).collect();
        let plain = shift_plan(&raw, "2026-10-24", 7, 17, &us_ca());
        assert!(plain.actions.is_empty());
        let ctx = Context { ground: Some(ground("2026-10-24T06:00", 75.0)), ..Default::default() };
        let checked = shift_plan_with(&raw, "2026-10-24", 7, 17, &us_ca(), &ctx);
        assert!(checked.actions.iter().any(|a| a.rule == "smoke-n95"), "{:?}", checked.actions);
    }

    #[test]
    fn a_fire_within_50_km_is_reported_with_its_direction() {
        // Fresno, and a detection ~0.3° north (~33 km).
        let f = fire_note(36.75, -119.77, &[[37.05, -119.77], [40.0, -120.0]]).unwrap();
        assert!((f.nearest_km - 33.4).abs() < 0.5, "{f:?}");
        assert_eq!((f.direction, f.within_50km), ("N", 1));
        assert!(f.bearing_deg <= 1.0 || f.bearing_deg >= 359.0, "{f:?}");
        let c = confidence(Some(f), None, None);
        assert!(c.notes[0].starts_with("Active fire 33 km N"), "{}", c.notes[0]);
        assert!(fire_note(36.75, -119.77, &[]).is_none());
    }

    #[test]
    fn heat_index_matches_the_nws_table() {
        // NWS heat index chart: 90 °F at 50 % → 95 °F; 100 °F at 40 % → 109 °F; 80 °F at 40 % → 80 °F.
        assert!((heat_index_f(90.0, 50.0) - 95.0).abs() < 1.0, "{}", heat_index_f(90.0, 50.0));
        assert!((heat_index_f(100.0, 40.0) - 109.0).abs() < 1.0, "{}", heat_index_f(100.0, 40.0));
        assert!((heat_index_f(80.0, 40.0) - 80.0).abs() < 1.0, "{}", heat_index_f(80.0, 40.0));
    }

    #[test]
    fn humidity_and_pm10_reach_the_metrics_with_24h_means() {
        let raw: Vec<RawHour> = (0..24)
            .map(|h| RawHour { rh: Some(50.0), pm10: Some(if h < 12 { 40.0 } else { 80.0 }), ..raw(h, 10.0, 32.2) })
            .collect();
        let m = metrics(&raw);
        assert!(!m[16].metrics.contains_key("pm10_24h_ugm3"), "17 values are not a daily mean");
        let last = &m[23].metrics;
        assert_eq!(last["pm10_24h_ugm3"], 60.0);
        assert_eq!(last["pm25_24h_ugm3"], 10.0);
        assert!((last["heat_index_f"] - 95.0).abs() < 1.0);
        assert!((last["heat_index_c"] - 35.0).abs() < 0.6);
    }

    #[test]
    fn turkey_rulebook_loads_names_only_known_metrics_and_labels_every_rule() {
        let b = tr();
        assert_eq!(b.jurisdiction, "TR");
        assert!(!b.rules.is_empty());
        for r in &b.rules {
            assert!(METRICS.contains(&r.metric.as_str()), "{} uses {}", r.id, r.metric);
            assert!(matches!(r.basis.as_deref(), Some("law") | Some("guidance")), "{} has no basis", r.id);
            assert!(!r.cite.is_empty(), "{} cites nothing", r.id);
            assert!(r.i18n.contains_key("en"), "{} has no English text", r.id);
        }
        assert!(rulebook("TR").is_some() && rulebook("US-CA").is_some() && rulebook("XX").is_none());
    }

    #[test]
    fn a_hot_humid_greenhouse_day_trips_turkish_heat_rules_in_both_languages() {
        let raw: Vec<RawHour> = (0..24)
            .map(|h| RawHour { rh: Some(60.0), pm10: Some(30.0), ..raw(h, 8.0, if (11..16).contains(&h) { 36.0 } else { 24.0 }) })
            .collect();
        let raw = with_yesterday(raw);
        let tr_plan = shift_plan(&raw, "2026-10-24", 7, 17, &tr().localized("tr"));
        assert!(tr_plan.actions.iter().all(|a| a.rule != "no-data"), "{:?}", tr_plan.actions);
        let heat: Vec<&Action> = tr_plan.actions.iter().filter(|a| a.rule.starts_with("heat")).collect();
        assert_eq!(heat.len(), 1, "{:?}", tr_plan.actions);
        assert_eq!(clock(&heat[0].time), "11:00");
        assert_eq!(heat[0].basis.as_deref(), Some("guidance"));
        let en = shift_plan(&raw, "2026-10-24", 7, 17, &tr().localized("en"));
        let en_heat = en.actions.iter().find(|a| a.rule == heat[0].rule).unwrap();
        assert_ne!(en_heat.text, heat[0].text, "English and Turkish texts differ");
        assert_eq!(en.actions.len(), tr_plan.actions.len(), "thresholds do not change with the language");
    }

    #[test]
    fn clean_day_gives_no_actions_and_normal_ventilation() {
        let p = shift_plan(&with_yesterday((0..24).map(|h| raw(h, 5.0, 18.0)).collect()), "2026-10-24", 7, 17, &us_ca());
        assert!(p.actions.is_empty());
        assert_eq!(p.bms.unknown_hours, 0);
        assert_eq!(p.bms.recirculate_at, None);
        assert!(p.bms.reason.contains("normal ventilation"));
    }

    /// A 07–17 shift on a cool day, `pm25` by hour; `None` is an hour the upstream had no value for.
    fn smoke_day(pm25: impl Fn(u32) -> Option<f64>) -> Vec<RawHour> {
        (0..24).map(|h| RawHour { pm25: pm25(h), ..raw(h, 0.0, 20.0) }).collect()
    }

    /// The same hours a day earlier in front, as a caller should hand them in.
    fn with_yesterday(day: Vec<RawHour>) -> Vec<RawHour> {
        let before = day.iter().map(|h| RawHour { time: h.time.replace("10-24", "10-23"), ..h.clone() });
        before.collect::<Vec<_>>().into_iter().chain(day.clone()).collect()
    }

    fn lines(p: &ShiftPlan) -> Vec<(&str, &str)> {
        p.actions.iter().map(|a| (a.rule.as_str(), a.text.as_str())).collect()
    }

    const GAP: &str = "unknown, not clear. Measure on site before heavy work.";

    #[test]
    fn a_gap_splits_the_clear_window_and_is_named() {
        let day = smoke_day(|h| if (10..13).contains(&h) { None } else { Some(5.0) });
        let p = shift_plan(&day, "2026-10-24", 7, 17, &us_ca());
        // 13:00 has a reading, but the two hours before it have none, so it has no NowCast either.
        assert_eq!(
            lines(&p),
            vec![
                ("plan", "Heavy work in clear hours: 07:00–09:00"),
                ("no-data", format!("Forecast incomplete 10:00–13:00: {GAP}").as_str()),
                ("plan", "Heavy work in clear hours: 14:00–16:00"),
            ]
        );
        assert_eq!(p.actions.iter().map(|a| clock(&a.time)).collect::<Vec<_>>(), ["07:00", "10:00", "14:00"]);
    }

    #[test]
    fn one_missing_hour_is_unknown_though_the_nowcast_carries_over_it() {
        let day = smoke_day(|h| (h != 10).then_some(5.0));
        let p = shift_plan(&day, "2026-10-24", 7, 17, &us_ca());
        assert!(p.hours[3].metrics.contains_key("pm25_nowcast_ugm3"));
        assert_eq!(lines(&p)[1], ("no-data", format!("Forecast incomplete 10:00–10:00: {GAP}").as_str()));
        assert_eq!(lines(&p)[0].1, "Heavy work in clear hours: 07:00–09:00");
    }

    #[test]
    fn hours_the_upstream_left_out_are_a_gap_too() {
        let mut day = smoke_day(|_| Some(5.0));
        day.retain(|h| !(10..13).contains(&hour_of(&h.time).unwrap()));
        let left_out = shift_plan(&day, "2026-10-24", 7, 17, &us_ca());
        let null = shift_plan(&smoke_day(|h| (!(10..13).contains(&h)).then_some(5.0)), "2026-10-24", 7, 17, &us_ca());
        assert_eq!(left_out.hours.len(), 10);
        // The temperature is missing as well, which changes no window: 13:00 is still without a NowCast.
        assert_eq!(left_out.actions, null.actions);
    }

    #[test]
    fn a_day_the_forecast_does_not_reach_is_not_a_normal_shift() {
        for day in [vec![], smoke_day(|_| None)] {
            let p = shift_plan(&day, "2026-10-24", 7, 17, &us_ca());
            assert_eq!(lines(&p), vec![("no-data", format!("Forecast incomplete 07:00–16:00: {GAP}").as_str())]);
            assert_eq!(p.bms.reason, "no PM2.5 forecast");
        }
    }

    #[test]
    fn smoke_in_the_middle_of_the_shift_is_not_inside_a_clear_window() {
        let day = smoke_day(|h| Some(if (10..12).contains(&h) { 200.0 } else { 2.0 }));
        let p = shift_plan(&day, "2026-10-24", 7, 17, &us_ca());
        let smoky: Vec<&str> =
            p.hours.iter().filter(|h| h.metrics["pm25_nowcast_ugm3"] >= 55.5).map(|h| clock(&h.time)).collect();
        // NowCast at w = 0.5: 101 at 10:00, 150 at 11:00, then 76, 39: the smoke rule holds 10–12.
        assert_eq!(smoky, ["10:00", "11:00", "12:00"]);
        let windows: Vec<&str> = p.actions.iter().filter(|a| a.rule == "plan").map(|a| a.text.as_str()).collect();
        assert_eq!(windows, ["Heavy work in clear hours: 07:00–09:00", "Heavy work in clear hours: 13:00–16:00"]);
        assert!(p.actions.iter().all(|a| a.rule != "no-data"));
    }

    #[test]
    fn missing_temperature_is_unknown_heat() {
        let mut day = smoke_day(|_| Some(5.0));
        day[15].temp_c = None;
        let p = shift_plan(&day, "2026-10-24", 7, 17, &us_ca());
        assert_eq!(lines(&p)[1], ("no-data", format!("Forecast incomplete 15:00–15:00: {GAP}").as_str()));
    }

    #[test]
    fn missing_value_codes_are_gaps_and_not_clean_air() {
        let mut day = smoke_day(|h| Some(if h == 10 { -999.0 } else { 5.0 }));
        day[14].temp_c = Some(-9999.0);
        let p = shift_plan(&day, "2026-10-24", 7, 17, &us_ca());
        let gaps: Vec<&str> = p.actions.iter().filter(|a| a.rule == "no-data").map(|a| clock(&a.time)).collect();
        assert_eq!(gaps, ["10:00", "14:00"]);
        // A monitor's drift around zero is still a reading.
        assert!(shift_plan(&smoke_day(|_| Some(-0.4)), "2026-10-24", 7, 17, &us_ca()).actions.is_empty());
    }

    #[test]
    fn the_gap_line_follows_the_language() {
        let p = |lang| shift_plan(&[], "2026-10-24", 7, 17, &tr().localized(lang)).actions[0].text.clone();
        assert!(p("tr").contains("07:00–16:00") && p("en").contains("07:00–16:00"));
        assert!(p("en").contains("not clear"));
        assert_ne!(p("tr"), p("en"));
    }

    #[test]
    fn dampers_stay_shut_over_a_gap_and_ventilation_is_not_called_normal() {
        // Smoke to 12:00, no value at 13:00, clean after.
        let day = smoke_day(|h| if h == 13 { None } else { Some(if h < 13 { 60.0 } else { 0.0 }) });
        let b = shift_plan(&day, "2026-10-24", 7, 17, &us_ca()).bms;
        // 14:00: (0 + 60·Σ½ⁱ, i=2..11) / (Σ½ⁱ, i=0..11 less ½) = 29.97 / 1.4995 = 19.9, AQI 71.
        assert_eq!(b.resume_at.as_deref(), Some("2026-10-24T14:00"));
        let carried = metrics(&smoke_day(|h| [60.0, 0.0, 0.0].get(h as usize).copied()));
        assert!(carried[3].metrics["us_aqi_pm25"] < 101.0 && !carried[3].metrics.contains_key("pm25_ugm3"));
        assert_eq!(bms(&[carried[1].clone(), carried[3].clone()], 60).resume_at, None);

        let mut day = with_yesterday(smoke_day(|_| Some(5.0)));
        day[44..].iter_mut().for_each(|h| h.pm25 = None);
        let b = shift_plan(&day, "2026-10-24", 7, 17, &us_ca()).bms;
        assert!(b.reason.contains("4 of 24 hours have no PM2.5 forecast"), "{}", b.reason);
        assert!(!b.reason.contains("normal ventilation"));
        assert_eq!(b.unknown_hours, 4);
    }

    #[test]
    fn dampers_reopen_after_the_last_smoke_and_not_in_a_lull() {
        let resume = |pm25: fn(u32) -> Option<f64>| shift_plan(&smoke_day(pm25), "2026-10-24", 7, 17, &us_ca()).bms.resume_at;
        // Smoke at 08:00 and again at 15:00. NowCast at w = 0.5 falls from 100 through 50 to 25 (AQI 81).
        assert_eq!(resume(|h| Some(if h == 8 || h == 15 { 200.0 } else { 0.0 })).as_deref(), Some("2026-10-24T17:00"));
        // The same morning smoke, and no forecast from 20:00: nobody can say the evening is clear.
        assert_eq!(resume(|h| (h < 20).then_some(if h == 8 { 200.0 } else { 0.0 })), None);
    }

    #[test]
    fn a_monitor_that_could_not_be_compared_is_not_called_absent() {
        let plan = |pm25| {
            let ctx = Context { ground: Some(ground("2026-10-24T06:00", pm25)), ..Default::default() };
            shift_plan_with(&smoke_day(|h| (h != 6).then_some(5.0)), "2026-10-24", 7, 17, &us_ca(), &ctx).confidence
        };
        let c = plan(180.0);
        assert_eq!(c.level, "model-only");
        assert!(c.notes[0].contains("read 180.0") && c.notes[0].contains("not compared"), "{:?}", c.notes);
        assert!(plan(-999.0).notes[0].contains("no usable reading"));
        // With a forecast for that hour, a missing-value code must not halve it or count as agreement.
        let (out, note) = ground_adjust(&smoke_day(|_| Some(40.0)), &ground("2026-10-24T06:00", -999.0));
        assert!(note.is_none() && out[6].pm25 == Some(40.0));
    }

    #[test]
    fn midnight_without_history_is_not_a_checked_hour() {
        // 60 µg/m³ at midnight and nothing before it: no NowCast there, and 20 an hour later.
        let day = smoke_day(|h| Some(if h == 0 { 60.0 } else { 0.0 }));
        let b = shift_plan(&day, "2026-10-24", 7, 17, &us_ca()).bms;
        assert_eq!((b.recirculate_at, b.unknown_hours), (None, 1));
        assert!(!b.reason.contains("normal ventilation"), "{}", b.reason);
    }

    #[test]
    fn a_whole_missing_day_does_not_join_the_days_around_it() {
        let day = |d: &str, pm: f64| smoke_day(|_| Some(pm)).into_iter().map(|h| RawHour { time: h.time.replace("10-24", d), ..h }).collect::<Vec<_>>();
        let at_midnight = |old: f64, new: f64| {
            let raw = [day("10-22", old), day("10-24", new)].concat();
            shift_plan(&raw, "2026-10-24", 0, 8, &us_ca())
        };
        for p in [at_midnight(200.0, 0.0), at_midnight(0.0, 60.0)] {
            assert!(!p.hours[0].metrics.contains_key("us_aqi_pm25"), "{:?}", p.hours[0]);
            assert!(p.actions.iter().any(|a| a.rule == "no-data" && clock(&a.time) == "00:00"));
        }
        assert!(at_midnight(200.0, 0.0).actions.iter().all(|a| a.rule != "smoke-n95"));
    }

    /// `hours` of one local night, each named and with its reading, after a clean day before.
    fn night(date: &str, before: &str, hours: &[(u32, f64, f64)]) -> Vec<RawHour> {
        let yesterday = (0..24).map(|h| RawHour { time: format!("{before}T{h:02}:00"), ..raw(h, 0.0, 20.0) });
        let tonight = hours.iter().map(|&(h, pm, t)| RawHour { time: format!("{date}T{h:02}:00"), ..raw(h, pm, t) });
        yesterday.chain(tonight).collect()
    }

    #[test]
    fn an_hour_the_clock_skipped_is_not_a_gap() {
        // 8 March 2026 in California has no 02:00. Smoke at 01:00: 100, then 50 at 03:00 and 25 at 04:00.
        let hours: Vec<_> = (0..24).filter(|h| *h != 2).map(|h| (h, if h == 1 { 200.0 } else { 0.0 }, 20.0)).collect();
        let raw = night("2026-03-08", "2026-03-07", &hours);
        let ctx = Context { skipped: vec!["2026-03-08T02:00".into()], ..Default::default() };
        let p = shift_plan_with(&raw, "2026-03-08", 0, 8, &us_ca(), &ctx);
        assert_eq!((p.bms.unknown_hours, p.bms.resume_at.as_deref()), (0, Some("2026-03-08T04:00")));
        assert!(p.actions.iter().all(|a| a.rule != "no-data"), "{:?}", p.actions);
        // Not told that the clock jumped, the engine can only call the hour missing.
        assert_eq!(shift_plan(&raw, "2026-03-08", 0, 8, &us_ca()).bms.unknown_hours, 1);
    }

    #[test]
    fn an_hour_that_comes_twice_is_never_called_clear() {
        // A hot second 01:00 and a hot first one, both rows there: the alarm names the hour, no window does.
        for (a, b) in [(40.0, 20.0), (20.0, 40.0)] {
            let mut hours = vec![(0, 5.0, 20.0), (1, 5.0, a), (1, 5.0, b)];
            hours.extend((2..24).map(|h| (h, 5.0, 20.0)));
            let p = shift_plan(&night("2026-11-01", "2026-10-31", &hours), "2026-11-01", 0, 4, &us_ca());
            let got: Vec<_> = p.actions.iter().map(|x| (x.rule.as_str(), clock(&x.time))).collect();
            assert_eq!(got, [("plan", "00:00"), ("heat-high", "01:00"), ("no-data", "01:00"), ("plan", "02:00")]);
            assert_eq!(p.bms.unknown_at, [["2026-11-01T01:00"; 2]]);
        }
    }

    #[test]
    fn a_held_reading_raises_alarms_and_clears_nothing() {
        let held = |pm: f64| -> Vec<RawHour> { with_yesterday(smoke_day(|_| Some(pm))).into_iter().map(|h| RawHour { held: true, ..h }).collect() };
        let clean = shift_plan(&held(5.0), "2026-10-24", 7, 17, &us_ca());
        assert_eq!(lines(&clean), vec![("no-data", format!("Forecast incomplete 07:00–16:00: {GAP}").as_str())]);
        assert_eq!(clean.bms.unknown_hours, 24);
        assert_eq!(clean.bms.unknown_at, [["2026-10-24T00:00", "2026-10-24T23:00"]]);
        assert!(clean.bms.reason.starts_with("no PM2.5 forecast for this day"), "{}", clean.bms.reason);
        assert!(!clean.bms.reason.contains("normal ventilation"));
        let smoky = shift_plan(&held(80.0), "2026-10-24", 7, 17, &us_ca());
        assert!(smoky.actions.iter().any(|a| a.rule == "smoke-n95") && smoky.bms.recirculate_at.is_some());
        // The reading compared with itself would always agree.
        let ctx = Context { ground: Some(ground("2026-10-24T06:00", 5.0)), ..Default::default() };
        assert_eq!(shift_plan_with(&held(5.0), "2026-10-24", 7, 17, &us_ca(), &ctx).confidence.level, "model-only");
    }

    #[test]
    fn a_held_hour_does_not_dilute_the_forecast_after_it() {
        let after = |pm: f64| {
            let mut raw = with_yesterday(smoke_day(|h| Some(if h == 10 { pm } else { 0.0 })));
            raw[24 + 9].held = true;
            shift_plan(&raw, "2026-10-24", 7, 17, &us_ca())
        };
        // [90, not a forecast, 0, 0, …]: 90 / (1 + ¼ + ⅛ + …) = 60, and not 45.
        let p = after(90.0);
        assert_eq!(p.hours[3].metrics["pm25_nowcast_ugm3"], 60.0);
        assert!((p.hours[3].metrics["pm25_24h_ugm3"] - 90.0 / 23.0).abs() < 1e-9);
        let smoke = p.actions.iter().find(|a| a.rule == "smoke-n95").unwrap();
        assert_eq!(clock(&smoke.time), "10:00");
        assert!(p.actions.iter().all(|a| a.rule != "plan" || clock(&a.time) != "10:00"), "{:?}", p.actions);
        assert_eq!(after(65.0).bms.recirculate_at.as_deref(), Some("2026-10-24T10:00"));
    }

    #[test]
    fn a_row_for_an_hour_that_never_was_is_dropped() {
        let hours: Vec<_> = (0..24).map(|h| (h, if h == 1 { 200.0 } else { 0.0 }, 20.0)).collect();
        let ctx = Context { skipped: vec!["2026-03-08T02:00".into()], ..Default::default() };
        let b = shift_plan_with(&night("2026-03-08", "2026-03-07", &hours), "2026-03-08", 0, 8, &us_ca(), &ctx).bms;
        assert_eq!((b.unknown_hours, b.resume_at.as_deref()), (0, Some("2026-03-08T04:00")));
    }

    #[test]
    fn a_window_runs_on_over_the_hour_the_clock_skipped() {
        let hours: Vec<_> = (0..24).filter(|h| *h != 2).map(|h| (h, 5.0, if h == 5 { 40.0 } else { 20.0 })).collect();
        let ctx = Context { skipped: vec!["2026-03-08T02:00".into()], ..Default::default() };
        let p = shift_plan_with(&night("2026-03-08", "2026-03-07", &hours), "2026-03-08", 0, 6, &us_ca(), &ctx);
        assert_eq!(p.actions.iter().map(|a| a.rule.as_str()).collect::<Vec<_>>(), ["plan", "heat-high"]);
        assert_eq!(p.actions[0].text, "Heavy work in clear hours: 00:00–04:00");
    }

    #[test]
    fn one_row_for_an_hour_that_came_twice_is_judged_in_both_places() {
        let plan_of = |one: f64, two: f64| {
            let pm = |h: u32| if h == 1 { one } else if h == 2 { two } else { 0.0 };
            let hours: Vec<_> = (0..24).map(|h| (h, pm(h), 20.0)).collect();
            let ctx = Context { repeated: vec!["2026-11-01T01:00".into()], ..Default::default() };
            shift_plan_with(&night("2026-11-01", "2026-10-31", &hours), "2026-11-01", 0, 4, &us_ca(), &ctx)
        };
        // One 01:00 of 200 came. Had it been the second, 02:00 would be [0, 200, -, 0, …] = 57.1; had
        // it been the first, 33.3.
        let p = plan_of(200.0, 0.0);
        assert_eq!((p.hours.len(), p.bms.unknown_hours), (5, 2));
        assert_eq!(p.hours[3].metrics["pm25_nowcast_ugm3"], 57.1);
        assert!(p.actions.iter().all(|a| a.rule != "plan" || clock(&a.time) != "02:00"), "{:?}", p.actions);
        assert_eq!(p.bms.resume_at.as_deref(), Some("2026-11-01T03:00"));
        // A clean 01:00 that came once must not be averaged in twice: [90, -, 0, …] = 60, not 45.
        let p = plan_of(0.0, 90.0);
        assert!(p.actions.iter().any(|a| a.rule == "smoke-n95" && clock(&a.time) == "02:00"), "{:?}", p.actions);
    }

    #[test]
    fn a_monitor_reading_from_an_hour_that_came_twice_corrects_nothing() {
        let mut hours = vec![(0, 0.0, 20.0), (1, 120.0, 20.0), (1, 5.0, 20.0)];
        hours.extend((2..24).map(|h| (h, 0.0, 20.0)));
        let ctx = Context { ground: Some(ground("2026-11-01T01:00", 5.0)), ..Default::default() };
        let p = shift_plan_with(&night("2026-11-01", "2026-10-31", &hours), "2026-11-01", 0, 4, &us_ca(), &ctx);
        assert!(p.actions.iter().any(|a| a.rule == "smoke-n95"), "{:?}", p.actions);
        assert_eq!(p.confidence.level, "model-only");
        assert!(p.confidence.notes[0].contains("not compared"), "{:?}", p.confidence.notes);
    }

    #[test]
    fn dampers_do_not_reopen_at_the_name_they_closed_at() {
        for (first, second) in [(100.0, 0.0), (0.0, 100.0)] {
            let mut hours = vec![(0, 0.0, 20.0), (1, first, 20.0), (1, second, 20.0)];
            hours.extend((2..24).map(|h| (h, 0.0, 20.0)));
            let b = shift_plan(&night("2026-11-01", "2026-10-31", &hours), "2026-11-01", 0, 8, &us_ca()).bms;
            assert_eq!(b.recirculate_at.as_deref(), Some("2026-11-01T01:00"));
            assert_eq!(b.resume_at.as_deref(), Some("2026-11-01T02:00"));
        }
    }

    #[test]
    fn a_pm10_mean_does_not_clear_an_hour_whose_pm10_is_missing() {
        let mut raw = with_yesterday(smoke_day(|_| Some(5.0)));
        raw.iter_mut().for_each(|h| (h.pm10, h.rh) = (Some(20.0), Some(50.0)));
        raw[24 + 10].pm10 = None;
        let p = shift_plan(&raw, "2026-10-24", 7, 17, &tr());
        assert!(p.hours[3].metrics.contains_key("pm10_24h_ugm3"));
        let got: Vec<_> = p.actions.iter().map(|a| (a.rule.as_str(), clock(&a.time))).collect();
        assert_eq!(got, [("plan", "07:00"), ("no-data", "10:00"), ("plan", "11:00")]);
    }

    #[test]
    fn fires_are_looked_for_in_a_circle_at_any_latitude() {
        // 2.6° of longitude at 60° N is 145 km; the same at the equator is 289.
        assert!((fire_note(60.0, 10.0, &[[60.0, 12.6]]).unwrap().nearest_km - 144.5).abs() < 1.0);
        assert!(fire_note(0.0, 10.0, &[[0.0, 12.6]]).is_none());
        assert!(fire_note(0.0, 179.5, &[[0.0, -179.5]]).is_some());
    }

    #[test]
    fn an_average_only_one_order_has_can_warn_but_not_clear() {
        // One 01:00 came and 02:00 did not. At 03:00 the last three hours are [x, -, x] or [x, -, -],
        // and the second has no NowCast.
        let plan_of = |three: f64| {
            let hours: Vec<_> = (0..24).filter(|h| *h != 2).map(|h| (h, if h == 3 { three } else { 5.0 }, 20.0)).collect();
            let ctx = Context { repeated: vec!["2026-11-01T01:00".into()], ..Default::default() };
            shift_plan_with(&night("2026-11-01", "2026-10-31", &hours), "2026-11-01", 0, 5, &us_ca(), &ctx)
        };
        let p = plan_of(5.0);
        let last = p.actions.iter().rfind(|a| a.rule == "plan").unwrap();
        assert_eq!(clock(&last.time), "04:00", "{:?}", p.actions);
        assert_eq!(p.bms.unknown_at, vec![["2026-11-01T01:00".to_string(), "2026-11-01T03:00".to_string()]]);
        assert!(plan_of(200.0).actions.iter().any(|a| a.rule == "smoke-n95" && clock(&a.time) == "03:00"));
    }

    #[test]
    fn both_readings_of_an_hour_that_came_twice_are_averaged_as_they_were() {
        // NowCast weighs by the spread: with 30 lost to 50 the 68 at 02:00 would read 54.9, under the line.
        let yesterday = (0..24).map(|h| RawHour { time: format!("2026-10-31T{h:02}:00"), ..raw(h, 50.0, 20.0) });
        let tonight = [(0, 50.0), (1, 30.0), (1, 50.0), (2, 68.0)].into_iter().chain((3..24).map(|h| (h, 50.0)));
        let tonight = tonight.map(|(h, pm)| RawHour { time: format!("2026-11-01T{h:02}:00"), ..raw(h, pm, 20.0) });
        let ctx = Context { repeated: vec!["2026-11-01T01:00".into()], ..Default::default() };
        let p = shift_plan_with(&yesterday.chain(tonight).collect::<Vec<_>>(), "2026-11-01", 0, 4, &us_ca(), &ctx);
        assert!(p.actions.iter().any(|a| a.rule == "smoke-n95" && clock(&a.time) == "02:00"), "{:?}", p.actions);
    }
}
