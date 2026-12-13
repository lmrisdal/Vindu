//! `settings.region`: Time & language > Language & region > Regional format
//! (and the Numbers tab of the classic Region control panel).
//!
//! Everything lives in `HKCU\Control Panel\International`. Writing a format
//! also writes the older values Windows derives from it (such as `iTime` from
//! the long time format), the way the Region control panel does.

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_norway::{Mapping, Value};
use windows_sys::Win32::Globalization::{
    GetLocaleInfoEx, LOCALE_IFIRSTDAYOFWEEK, LOCALE_IMEASURE, LOCALE_NOUSEROVERRIDE,
    LOCALE_SDECIMAL, LOCALE_SLONGDATE, LOCALE_SSHORTDATE, LOCALE_SSHORTTIME, LOCALE_STHOUSAND,
    LOCALE_STIMEFORMAT,
};

use super::{Resources, string};
use crate::resource::Effect;

const KEY: &str = r"HKCU\Control Panel\International";

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Region {
    /// "First day of week".
    pub first_day_of_week: Option<Weekday>,
    /// "Short date" format, e.g. `yyyy-MM-dd` or `d/M/yyyy`. Uses `d`, `M`,
    /// `y` (`MM` is the month, `mm` would be minutes); put other text in
    /// single quotes.
    #[schemars(example = "yyyy-MM-dd")]
    pub short_date: Option<String>,
    /// "Long date" format, e.g. `dddd, d MMMM yyyy`.
    #[schemars(example = "dddd, d MMMM yyyy")]
    pub long_date: Option<String>,
    /// "Short time" format, e.g. `HH:mm` (24-hour) or `h:mm tt` (12-hour
    /// with AM/PM).
    #[schemars(example = "HH:mm")]
    pub short_time: Option<String>,
    /// "Long time" format, e.g. `HH:mm:ss` or `h:mm:ss tt`.
    #[schemars(example = "HH:mm:ss")]
    pub long_time: Option<String>,
    /// "Measurement system".
    pub measurement_system: Option<MeasurementSystem>,
    /// "Decimal symbol" for numbers, e.g. `.` or `,`. 1 to 3 characters.
    #[schemars(example = ".")]
    pub decimal_symbol: Option<String>,
    /// "Digit grouping symbol" (thousands separator) for numbers, e.g. `,`,
    /// `.` or a space. 1 to 3 characters.
    #[schemars(example = ",")]
    pub digit_grouping_symbol: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Weekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MeasurementSystem {
    Metric,
    /// US customary units.
    Us,
}

pub fn resources(region: &Region, out: &mut Resources) -> Result<()> {
    let mut values: Vec<(&str, String)> = Vec::new();

    if let Some(day) = region.first_day_of_week {
        values.push(("iFirstDayOfWeek", (day as u32).to_string()));
    }
    if let Some(format) = &region.short_date {
        let parts = parse_format("shortDate", format, Kind::Date)?;
        values.push(("sShortDate", format.clone()));
        if let Some(separator) = separator_after(&parts, |_| true) {
            values.push(("sDate", separator));
        }
        if let Some(order) = date_order(&parts) {
            values.push(("iDate", order.to_string()));
        }
    }
    if let Some(format) = &region.long_date {
        parse_format("longDate", format, Kind::Date)?;
        values.push(("sLongDate", format.clone()));
    }
    if let Some(format) = &region.short_time {
        parse_format("shortTime", format, Kind::Time)?;
        values.push(("sShortTime", format.clone()));
    }
    if let Some(format) = &region.long_time {
        let parts = parse_format("longTime", format, Kind::Time)?;
        values.push(("sTimeFormat", format.clone()));
        let hour = parts.iter().position(is_hour);
        if let Some(Part::Token(letter, count)) = hour.map(|i| &parts[i]) {
            values.push(("iTime", u32::from(*letter == 'H').to_string()));
            values.push(("iTLZero", u32::from(*count >= 2).to_string()));
        }
        if let Some(separator) = separator_after(&parts, is_hour) {
            values.push(("sTime", separator));
        }
        let ampm_first = parts
            .iter()
            .find(|p| is_hour(p) || matches!(p, Part::Token('t', _)))
            .is_some_and(|p| matches!(p, Part::Token('t', _)));
        values.push(("iTimePrefix", u32::from(ampm_first).to_string()));
    }
    if let Some(system) = region.measurement_system {
        let value = match system {
            MeasurementSystem::Metric => "0",
            MeasurementSystem::Us => "1",
        };
        values.push(("iMeasure", value.to_string()));
    }
    if let Some(symbol) = &region.decimal_symbol {
        check_symbol("decimalSymbol", symbol)?;
        values.push(("sDecimal", symbol.clone()));
    }
    if let Some(symbol) = &region.digit_grouping_symbol {
        check_symbol("digitGroupingSymbol", symbol)?;
        values.push(("sThousand", symbol.clone()));
    }
    if let (Some(decimal), Some(grouping)) = (&region.decimal_symbol, &region.digit_grouping_symbol)
        && decimal == grouping
    {
        bail!("settings.region: decimalSymbol and digitGroupingSymbol must differ");
    }

    let effect = [Effect::SettingChange("intl")];
    for (name, value) in values {
        string(out, KEY, name, &value, &effect)?;
    }
    Ok(())
}

/// The options as the user's region format has them, before any changes:
/// what `settings.region` is when left at its default.
pub fn defaults() -> Mapping {
    const WEEKDAYS: [&str; 7] = [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ];
    let mut out = Mapping::new();
    let mut add = |option: &str, value: Option<String>| {
        if let Some(value) = value {
            out.insert(option.into(), Value::String(value));
        }
    };
    let day = locale_info(LOCALE_IFIRSTDAYOFWEEK).and_then(|d| d.parse::<usize>().ok());
    add(
        "firstDayOfWeek",
        day.and_then(|d| WEEKDAYS.get(d)).map(|d| d.to_string()),
    );
    add("shortDate", locale_info(LOCALE_SSHORTDATE));
    add("longDate", locale_info(LOCALE_SLONGDATE));
    add("shortTime", locale_info(LOCALE_SSHORTTIME));
    add("longTime", locale_info(LOCALE_STIMEFORMAT));
    let measure = locale_info(LOCALE_IMEASURE);
    add(
        "measurementSystem",
        measure.map(|m| if m == "1" { "us" } else { "metric" }.to_string()),
    );
    add("decimalSymbol", locale_info(LOCALE_SDECIMAL));
    add("digitGroupingSymbol", locale_info(LOCALE_STHOUSAND));
    out
}

/// A value of the user's region format, ignoring the user's own changes.
fn locale_info(kind: u32) -> Option<String> {
    let mut buffer = [0u16; 128];
    // SAFETY: a null name means the user's locale; the buffer's length is
    // passed with it.
    let len = unsafe {
        GetLocaleInfoEx(
            std::ptr::null(),
            kind | LOCALE_NOUSEROVERRIDE,
            buffer.as_mut_ptr(),
            buffer.len() as i32,
        )
    };
    let len = usize::try_from(len).ok().filter(|&l| l > 0)?;
    Some(String::from_utf16_lossy(&buffer[..len - 1]))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Date,
    Time,
}

/// A piece of a date or time format: a run of one format letter, or text.
#[derive(Debug, PartialEq, Eq)]
enum Part {
    Token(char, usize),
    Literal(String),
}

fn is_hour(part: &Part) -> bool {
    matches!(part, Part::Token('h' | 'H', _))
}

/// Splits a format into parts and checks that it only uses letters that fit
/// `kind`, with the parts that format needs.
fn parse_format(option: &str, format: &str, kind: Kind) -> Result<Vec<Part>> {
    let path = format!("settings.region.{option}");
    if format.is_empty() || format.chars().count() > 80 {
        bail!("{path}: must be 1 to 80 characters");
    }
    if format.chars().any(char::is_control) {
        bail!("{path}: must not contain control characters");
    }
    let (letters, required): (&str, &[char]) = match kind {
        Kind::Date => ("dMyg", &['d', 'M', 'y']),
        Kind::Time => ("hHmst", &['m']),
    };

    let mut parts = Vec::new();
    let mut literal = String::new();
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' {
            loop {
                match chars.next() {
                    Some('\'') => break,
                    Some(c) => literal.push(c),
                    None => bail!("{path}: unterminated quote in `{format}`"),
                }
            }
        } else if c.is_ascii_alphabetic() {
            if !letters.contains(c) {
                bail!(
                    "{path}: `{c}` is not a {} format letter in `{format}` \
                     (use {}; quote other text with ')",
                    if kind == Kind::Date { "date" } else { "time" },
                    letters
                        .chars()
                        .map(|l| format!("`{l}`"))
                        .collect::<Vec<_>>()
                        .join(", "),
                );
            }
            let mut count = 1;
            while chars.next_if_eq(&c).is_some() {
                count += 1;
            }
            if !literal.is_empty() {
                parts.push(Part::Literal(std::mem::take(&mut literal)));
            }
            parts.push(Part::Token(c, count));
        } else {
            literal.push(c);
        }
    }
    if !literal.is_empty() {
        parts.push(Part::Literal(literal));
    }

    let has = |letter: char| {
        parts
            .iter()
            .any(|p| matches!(p, Part::Token(l, _) if *l == letter))
    };
    for &letter in required {
        if !has(letter) {
            bail!("{path}: `{format}` has no `{letter}`");
        }
    }
    if kind == Kind::Time && !has('h') && !has('H') {
        bail!("{path}: `{format}` has no hour (`h` or `H`)");
    }
    Ok(parts)
}

/// The text right after the first token matching `after`, if another token
/// follows it.
fn separator_after(parts: &[Part], after: impl Fn(&Part) -> bool) -> Option<String> {
    let start = parts
        .iter()
        .position(|p| matches!(p, Part::Token(..)) && after(p))?;
    match parts.get(start + 1..start + 3)? {
        [Part::Literal(text), Part::Token(..)] => Some(text.clone()),
        _ => None,
    }
}

/// `iDate`: 0 for month-day-year, 1 for day-month-year, 2 for year-month-day.
fn date_order(parts: &[Part]) -> Option<u32> {
    let order: String = parts
        .iter()
        .filter_map(|p| match p {
            Part::Token(l @ ('d' | 'M' | 'y'), _) => Some(*l),
            _ => None,
        })
        .collect();
    match order.as_str() {
        "Mdy" => Some(0),
        "dMy" => Some(1),
        "yMd" => Some(2),
        _ => None,
    }
}

fn check_symbol(option: &str, symbol: &str) -> Result<()> {
    let count = symbol.chars().count();
    if !(1..=3).contains(&count) {
        bail!("settings.region.{option}: must be 1 to 3 characters");
    }
    if symbol.chars().any(|c| c.is_ascii_digit() || c.is_control()) {
        bail!("settings.region.{option}: must not contain digits or control characters");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn region(yaml: &str) -> Region {
        Config::parse(yaml).unwrap().settings.region.unwrap()
    }

    #[test]
    fn parses_region() {
        let region = region(
            "settings:
  region:
    firstDayOfWeek: monday
    shortDate: yyyy-MM-dd
    longDate: dddd, d MMMM yyyy
    shortTime: HH:mm
    longTime: HH:mm:ss
    measurementSystem: metric
    decimalSymbol: ','
    digitGroupingSymbol: ' '
",
        );
        assert_eq!(region.first_day_of_week, Some(Weekday::Monday));
        let mut out = Vec::new();
        resources(&region, &mut out).unwrap();
        // 8 options, plus sDate, iDate, iTime, iTLZero, sTime and iTimePrefix.
        assert_eq!(out.len(), 14);
    }

    #[test]
    fn derives_values() {
        let date = parse_format("shortDate", "M/d/yyyy", Kind::Date).unwrap();
        assert_eq!(separator_after(&date, |_| true).as_deref(), Some("/"));
        assert_eq!(date_order(&date), Some(0));
        let time = parse_format("longTime", "tt h.mm.ss", Kind::Time).unwrap();
        assert_eq!(separator_after(&time, is_hour).as_deref(), Some("."));
        let quoted = parse_format("longDate", "d 'de' MMMM yyyy", Kind::Date).unwrap();
        assert_eq!(quoted[1], Part::Literal(" de ".into()));
    }

    #[test]
    fn reads_region_defaults() {
        let defaults = defaults();
        assert_eq!(defaults.len(), 8, "{defaults:?}");
        assert!(matches!(
            defaults["measurementSystem"].as_str(),
            Some("metric" | "us")
        ));
    }

    #[test]
    fn rejects_bad_values() {
        assert!(Config::parse("settings: { region: { firstDayOfWeek: funday } }").is_err());
        assert!(Config::parse("settings: { region: { measurementSystem: imperial } }").is_err());
        for (option, value) in [
            ("shortDate", "yyyy-mm-dd"),
            ("shortDate", "dd/MM"),
            ("longTime", "HH:MM:ss"),
            ("shortTime", "mm:ss"),
            ("longDate", "d 'of MMMM yyyy"),
            ("decimalSymbol", "1"),
            ("digitGroupingSymbol", ""),
        ] {
            let region = region(&format!(
                "settings: {{ region: {{ {option}: \"{value}\" }} }}"
            ));
            assert!(
                resources(&region, &mut Vec::new()).is_err(),
                "{option}: {value}"
            );
        }
        let same = region("settings: { region: { decimalSymbol: '.', digitGroupingSymbol: '.' } }");
        assert!(resources(&same, &mut Vec::new()).is_err());
    }
}
