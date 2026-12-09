//! Money, durations and dates as people read them. Integer arithmetic only: micro-dollars and
//! cents never pass through a float.
//!
//! Balances round down to the cent (never show more than is there, plan 6.4); charges round up
//! to the cent (never show less than was spent); the exact micro-dollars stay on the server.

use crate::copy::Lang;

pub const MICRO_DOLLARS_PER_CENT: u64 = 10_000;

static OFFSET_PROVIDER: std::sync::OnceLock<fn(u64) -> i32> = std::sync::OnceLock::new();

/// Registers how the viewer's UTC offset (minutes east) is read for one instant. The browser
/// registers its own time zone once at start; a zone's offset changes with daylight saving, so a
/// single sample taken at startup is wrong for dates in the other half of the year.
pub fn set_offset_provider(provider: fn(u64) -> i32) {
    let _ = OFFSET_PROVIDER.set(provider);
}

/// The viewer's UTC offset in minutes east at `at_ms`: the registered zone's, or `fallback`
/// (a fixed offset, as tests and native builds use) when no zone is registered.
pub fn offset_east_at(at_ms: u64, fallback: i32) -> i32 {
    OFFSET_PROVIDER
        .get()
        .map_or(fallback, |provider| provider(at_ms))
}

/// A balance or credit, rounded down to the cent: `$12.34`.
pub fn balance(micro_dollars: u64) -> String {
    cents(micro_dollars / MICRO_DOLLARS_PER_CENT)
}

/// A charge, rounded up to the cent: `$0.01` for any nonzero sub-cent charge.
pub fn charge(micro_dollars: u64) -> String {
    cents(micro_dollars.div_ceil(MICRO_DOLLARS_PER_CENT))
}

/// Whole cents: `$1,234.05`.
pub fn cents(cents: u64) -> String {
    let mut dollars = cents / 100;
    let mut buf = [0_u8; 20];
    let mut start = buf.len();
    if dollars == 0 {
        start -= 1;
        buf[start] = b'0';
    } else {
        while dollars > 0 {
            start -= 1;
            buf[start] = b'0' + u8::try_from(dollars % 10).unwrap_or(0);
            dollars /= 10;
        }
    }
    let digits = &buf[start..];
    let mut out = String::with_capacity(1 + digits.len() + digits.len() / 3 + 3);
    out.push('$');
    for (index, &digit) in digits.iter().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(char::from(digit));
    }
    out.push('.');
    let rem = cents % 100;
    out.push(char::from(b'0' + u8::try_from(rem / 10).unwrap_or(0)));
    out.push(char::from(b'0' + u8::try_from(rem % 10).unwrap_or(0)));
    out
}

/// A whole-dollar amount when it is one (`$20`), else with cents (`$7.50`): for offers and prices.
pub fn price(cents_value: u32) -> String {
    let cents_value = u64::from(cents_value);
    if cents_value % 100 == 0 {
        format!("${}", cents_value / 100)
    } else {
        cents(cents_value)
    }
}

/// Why a typed dollar amount was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmountRefusal {
    Empty,
    NotANumber,
    TooManyCents,
    TooLarge,
}

/// Parses `25`, `25.5`, `25.50` or `$25` into cents.
pub fn parse_dollars(text: &str) -> Result<u32, AmountRefusal> {
    let text = text.trim();
    let text = text.strip_prefix('$').unwrap_or(text).trim();
    if text.is_empty() {
        return Err(AmountRefusal::Empty);
    }
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let is_digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if whole.is_empty() || !is_digits(whole) || !is_digits(fraction) {
        return Err(AmountRefusal::NotANumber);
    }
    if fraction.len() > 2 {
        return Err(AmountRefusal::TooManyCents);
    }
    let whole: u32 = whole.parse().map_err(|_| AmountRefusal::TooLarge)?;
    let fraction_cents = match fraction.len() {
        0 => 0,
        1 => {
            fraction
                .parse::<u32>()
                .map_err(|_| AmountRefusal::NotANumber)?
                * 10
        }
        _ => fraction
            .parse::<u32>()
            .map_err(|_| AmountRefusal::NotANumber)?,
    };
    whole
        .checked_mul(100)
        .and_then(|cents_value| cents_value.checked_add(fraction_cents))
        .ok_or(AmountRefusal::TooLarge)
}

/// `1234.56` or `-1234.56`: whole dollars and cents, no currency sign and no separators, for a
/// file another program reads.
pub fn plain_dollars(cents: u64, is_negative: bool) -> String {
    let sign = if is_negative && cents > 0 { "-" } else { "" };
    format!("{sign}{}.{:02}", cents / 100, cents % 100)
}

/// `240 KB` or `1.5 MB`: a file size a person can read.
pub fn file_size(lang: Lang, bytes: u64) -> String {
    const KB: u64 = 1_000;
    const MB: u64 = 1_000_000;
    // Spanish, German and French write a decimal comma.
    let point = if lang == Lang::En { '.' } else { ',' };
    if bytes >= MB {
        format!("{}{point}{} MB", bytes / MB, bytes % MB / (MB / 10))
    } else if bytes >= KB {
        format!("{} KB", bytes / KB)
    } else {
        format!("{bytes} B")
    }
}

/// `1h 02m`, `42m 18s` or `9s`.
pub fn duration(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}h {minutes:02}m")
    } else if minutes > 0 {
        format!("{minutes}m {seconds:02}s")
    } else {
        format!("{seconds}s")
    }
}

/// (year, month 1..=12, day, minute of day) of an instant shifted by the offset.
fn civil(at_ms: u64, offset_east_minutes: i32) -> (i64, usize, u32, u32) {
    let local_minutes =
        i64::try_from(at_ms / 60_000).unwrap_or(i64::MAX / 2) + i64::from(offset_east_minutes);
    let days = local_minutes.div_euclid(1440);
    let minute_of_day = u32::try_from(local_minutes.rem_euclid(1440)).unwrap_or(0);
    // Days to civil date (H. Hinnant, "chrono-Compatible Low-Level Date Algorithms").
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = u32::try_from(day_of_year - (153 * month_index + 2) / 5 + 1).unwrap_or(1);
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (
        year,
        usize::try_from(month).unwrap_or(1),
        day,
        minute_of_day,
    )
}

/// `24 Oct 2026, 21:05` in the viewer's time zone, given its offset east of UTC in minutes (the
/// English pages: the console and developer screens).
pub fn date_time(at_ms: u64, offset_east_minutes: i32) -> String {
    date_time_in(Lang::En, at_ms, offset_east_minutes)
}

/// `24 Oct 2026` in the viewer's time zone (English).
pub fn date(at_ms: u64, offset_east_minutes: i32) -> String {
    date_in(Lang::En, at_ms, offset_east_minutes)
}

/// `November 2026` from `2026-11`; anything else is returned as it came (English).
pub fn month_name(year_month: &str) -> String {
    month_name_in(Lang::En, year_month)
}

/// The period of whole local days (days since 1970-01-01), as a person writes it in English:
/// `1–30 November 2026`, `1 November 2026`, `1 October 2026 – 3 November 2026`, `From 1 November
/// 2026` or `Until 30 November 2026`.
pub fn period(from_day: Option<i64>, to_day: Option<i64>) -> String {
    period_in(Lang::En, from_day, to_day)
}

/// Short month names, `[English, Spanish, German, French]` per month (`copy::Lang` order).
const SHORT_MONTHS_IN: [[&str; 4]; 12] = [
    ["Jan", "ene", "Jan.", "janv."],
    ["Feb", "feb", "Feb.", "févr."],
    ["Mar", "mar", "März", "mars"],
    ["Apr", "abr", "Apr.", "avr."],
    ["May", "may", "Mai", "mai"],
    ["Jun", "jun", "Juni", "juin"],
    ["Jul", "jul", "Juli", "juil."],
    ["Aug", "ago", "Aug.", "août"],
    ["Sep", "sept", "Sept.", "sept."],
    ["Oct", "oct", "Okt.", "oct."],
    ["Nov", "nov", "Nov.", "nov."],
    ["Dec", "dic", "Dez.", "déc."],
];

/// Full month names, `[English, Spanish, German, French]` per month.
const FULL_MONTHS_IN: [[&str; 4]; 12] = [
    ["January", "enero", "Januar", "janvier"],
    ["February", "febrero", "Februar", "février"],
    ["March", "marzo", "März", "mars"],
    ["April", "abril", "April", "avril"],
    ["May", "mayo", "Mai", "mai"],
    ["June", "junio", "Juni", "juin"],
    ["July", "julio", "Juli", "juillet"],
    ["August", "agosto", "August", "août"],
    ["September", "septiembre", "September", "septembre"],
    ["October", "octubre", "Oktober", "octobre"],
    ["November", "noviembre", "November", "novembre"],
    ["December", "diciembre", "Dezember", "décembre"],
];

/// A day, month and year as the language writes it: `24 Oct 2026`, `24 oct 2026`, `24. Okt.
/// 2026`, `24 oct. 2026`.
fn day_month_year(lang: Lang, day: u32, month: usize, year: i64, full: bool) -> String {
    let names = if full {
        FULL_MONTHS_IN
    } else {
        SHORT_MONTHS_IN
    };
    let name = names[month - 1][lang.index()];
    match lang {
        Lang::De => format!("{day}. {name} {year}"),
        // Spanish writes a full date with "de": `1 de noviembre de 2026`.
        Lang::Es if full => format!("{day} de {name} de {year}"),
        Lang::En | Lang::Es | Lang::Fr => format!("{day} {name} {year}"),
    }
}

/// Two days of one month: `1–30 November 2026`, `1–30 de noviembre de 2026`, `1.–30. November
/// 2026`, `1–30 novembre 2026`.
fn day_range_in_month(lang: Lang, from: u32, to: u32, month: usize, year: i64) -> String {
    let name = FULL_MONTHS_IN[month - 1][lang.index()];
    match lang {
        Lang::De => format!("{from}.–{to}. {name} {year}"),
        Lang::Es => format!("{from}–{to} de {name} de {year}"),
        Lang::En | Lang::Fr => format!("{from}–{to} {name} {year}"),
    }
}

/// `date_time` in the page's language (24-hour clock in all four).
pub fn date_time_in(lang: Lang, at_ms: u64, offset_east_minutes: i32) -> String {
    let (year, month, day, minute_of_day) =
        civil(at_ms, offset_east_at(at_ms, offset_east_minutes));
    format!(
        "{}, {:02}:{:02}",
        day_month_year(lang, day, month, year, false),
        minute_of_day / 60,
        minute_of_day % 60
    )
}

/// `date` in the page's language.
pub fn date_in(lang: Lang, at_ms: u64, offset_east_minutes: i32) -> String {
    let (year, month, day, _) = civil(at_ms, offset_east_at(at_ms, offset_east_minutes));
    day_month_year(lang, day, month, year, false)
}

/// `month_name` in the page's language (`noviembre 2026`).
pub fn month_name_in(lang: Lang, year_month: &str) -> String {
    year_month
        .split_once('-')
        .and_then(|(year, month)| {
            let month: usize = month.parse().ok()?;
            let names = FULL_MONTHS_IN.get(month.checked_sub(1)?)?;
            Some(format!("{} {year}", names[lang.index()]))
        })
        .unwrap_or_else(|| year_month.to_owned())
}

/// `period` in the page's language.
pub fn period_in(lang: Lang, from_day: Option<i64>, to_day: Option<i64>) -> String {
    let parts = |days: i64| {
        let (year, month, day, _) = civil(u64::try_from(days).unwrap_or(0) * 86_400_000, 0);
        (year, month, day)
    };
    let full = |days: i64| {
        let (year, month, day) = parts(days);
        day_month_year(lang, day, month, year, true)
    };
    match (from_day, to_day) {
        (Some(from), Some(to)) if from == to => full(from),
        (Some(from), Some(to)) => {
            let (from_year, from_month, from_date) = parts(from);
            let (to_year, to_month, to_date) = parts(to);
            if (from_year, from_month) == (to_year, to_month) {
                day_range_in_month(lang, from_date, to_date, from_month, from_year)
            } else {
                format!("{} – {}", full(from), full(to))
            }
        }
        (Some(from), None) => crate::copy::shell::from_date(lang, &full(from)),
        (None, Some(to)) => crate::copy::shell::until_date(lang, &full(to)),
        (None, None) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_dollars_have_no_separators_or_signs_but_minus() {
        assert_eq!(plain_dollars(123_456, false), "1234.56");
        assert_eq!(plain_dollars(123_456, true), "-1234.56");
        assert_eq!(plain_dollars(5, false), "0.05");
        assert_eq!(plain_dollars(0, true), "0.00");
    }

    #[test]
    fn periods_read_as_people_write_them() {
        // Days since 1970-01-01: 2026-11-01 is 20758.
        assert_eq!(period(Some(20_758), Some(20_787)), "1–30 November 2026");
        assert_eq!(period(Some(20_758), Some(20_758)), "1 November 2026");
        assert_eq!(
            period(Some(20_756), Some(20_760)),
            "30 October 2026 – 3 November 2026"
        );
        assert_eq!(period(Some(20_758), None), "From 1 November 2026");
        assert_eq!(period(None, Some(20_787)), "Until 30 November 2026");
    }

    #[test]
    fn months_read_as_names() {
        assert_eq!(month_name("2026-11"), "November 2026");
        assert_eq!(month_name("nonsense"), "nonsense");
    }

    #[test]
    fn file_sizes_read_in_kilobytes_and_megabytes() {
        assert_eq!(file_size(Lang::En, 240_000), "240 KB");
        assert_eq!(file_size(Lang::En, 1_500_000), "1.5 MB");
        assert_eq!(file_size(Lang::De, 1_500_000), "1,5 MB");
        assert_eq!(file_size(Lang::En, 12), "12 B");
    }

    #[test]
    fn balances_round_down_and_charges_round_up_to_the_cent() {
        assert_eq!(balance(10_000_000), "$10.00");
        assert_eq!(balance(12_349_999), "$12.34");
        assert_eq!(charge(12_340_001), "$12.35");
        assert_eq!(charge(1), "$0.01");
        assert_eq!(charge(0), "$0.00");
    }

    #[test]
    fn large_amounts_are_grouped_by_thousands() {
        assert_eq!(cents(123_456_789), "$1,234,567.89");
        assert_eq!(cents(100_000), "$1,000.00");
        assert_eq!(cents(99_999), "$999.99");
    }

    #[test]
    fn prices_drop_zero_cents() {
        assert_eq!(price(300), "$3");
        assert_eq!(price(750), "$7.50");
    }

    #[test]
    fn typed_dollars_parse_to_cents_and_refuse_anything_else() {
        assert_eq!(parse_dollars("25"), Ok(2500));
        assert_eq!(parse_dollars(" $25.5 "), Ok(2550));
        assert_eq!(parse_dollars("0.05"), Ok(5));
        assert_eq!(parse_dollars(""), Err(AmountRefusal::Empty));
        assert_eq!(parse_dollars("1.234"), Err(AmountRefusal::TooManyCents));
        assert_eq!(parse_dollars("-3"), Err(AmountRefusal::NotANumber));
        assert_eq!(parse_dollars("1e3"), Err(AmountRefusal::NotANumber));
        assert_eq!(parse_dollars("99999999999"), Err(AmountRefusal::TooLarge));
    }

    #[test]
    fn durations_read_in_the_largest_two_units() {
        assert_eq!(duration(2538), "42m 18s");
        assert_eq!(duration(3720), "1h 02m");
        assert_eq!(duration(9), "9s");
    }

    #[test]
    fn dates_follow_the_viewer_offset_across_midnight() {
        // 2026-10-25T01:05:00Z
        let at_ms = 1_792_890_300_000;
        assert_eq!(date_time(at_ms, 0), "25 Oct 2026, 01:05");
        assert_eq!(date_time(at_ms, -240), "24 Oct 2026, 21:05");
        assert_eq!(date(0, 0), "1 Jan 1970");
        assert_eq!(date(951_782_400_000, 0), "29 Feb 2000");
    }
}
