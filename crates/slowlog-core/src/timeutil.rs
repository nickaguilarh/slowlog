//! Fechas sin dependencias externas: todo es UTC.

/// Días desde 1970-01-01 para una fecha civil (algoritmo de Howard Hinnant).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Fecha civil `(año, mes, día)` para días desde la época.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn valid_date(y: i64, m: u32, d: u32) -> bool {
    if !(1..=12).contains(&m) || d == 0 {
        return false;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let dim = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    d <= dim[m as usize - 1]
}

fn num(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 9 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn epoch(y: i64, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> Option<i64> {
    if !valid_date(y, mo, d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    Some(days_from_civil(y, mo, d) * 86_400 + h as i64 * 3600 + mi as i64 * 60 + s as i64)
}

/// ISO 8601: `2024-05-01`, `2024-05-01T10:00:00`, con fracción y `Z`/`±HH:MM`.
/// Sin zona se interpreta como UTC. Devuelve segundos desde la época.
pub fn parse_iso(text: &str) -> Option<f64> {
    let text = text.trim();
    let (date, rest) = match text.find(['T', 't', ' ']) {
        Some(i) => (&text[..i], Some(&text[i + 1..])),
        None => (text, None),
    };
    let mut dp = date.split('-');
    let y = num(dp.next()?)? as i64;
    let mo = num(dp.next()?)?;
    let d = num(dp.next()?)?;
    if dp.next().is_some() || date.split('-').next()?.len() != 4 {
        return None;
    }
    let Some(rest) = rest else {
        return Some(epoch(y, mo, d, 0, 0, 0)? as f64);
    };
    // Separa la zona horaria.
    let (clock, offset) = if let Some(c) = rest.strip_suffix(['Z', 'z']) {
        (c, 0i64)
    } else if let Some(i) = rest.rfind(['+', '-']) {
        let sign = if rest.as_bytes()[i] == b'+' { 1 } else { -1 };
        let zone = &rest[i + 1..];
        let (hh, mm) = match zone.split_once(':') {
            Some((h, m)) => (num(h)?, num(m)?),
            None if zone.len() == 4 => (num(&zone[..2])?, num(&zone[2..])?),
            None if zone.len() == 2 => (num(zone)?, 0),
            _ => return None,
        };
        (&rest[..i], sign * (hh as i64 * 3600 + mm as i64 * 60))
    } else {
        (rest, 0)
    };
    let (hms, frac) = match clock.split_once(['.', ',']) {
        Some((h, f)) => (h, Some(f)),
        None => (clock, None),
    };
    let mut tp = hms.split(':');
    let h = num(tp.next()?)?;
    let mi = num(tp.next()?)?;
    let s = match tp.next() {
        Some(s) => num(s)?,
        None => 0,
    };
    if tp.next().is_some() {
        return None;
    }
    let fraction = match frac {
        Some(f) if !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()) => {
            format!("0.{f}").parse::<f64>().ok()?
        }
        Some(_) => return None,
        None => 0.0,
    };
    Some((epoch(y, mo, d, h, mi, s)? - offset) as f64 + fraction)
}

/// Cabecera `# Time:` de MySQL/MariaDB: `2026-11-27T23:33:55.015659Z` o `240501 10:00:00`.
pub fn parse_time_header(first: &str, second: Option<&str>) -> Option<f64> {
    if first.contains('-') {
        return parse_iso(first);
    }
    let second = second?;
    if first.len() != 6 {
        return None;
    }
    let yy = num(&first[0..2])?;
    let mo = num(&first[2..4])?;
    let d = num(&first[4..6])?;
    let year = if yy >= 69 {
        1900 + yy as i64
    } else {
        2000 + yy as i64
    };
    let mut tp = second.split(':');
    let h = num(tp.next()?)?;
    let mi = num(tp.next()?)?;
    let s = num(tp.next()?)?;
    if tp.next().is_some() {
        return None;
    }
    Some(epoch(year, mo, d, h, mi, s)? as f64)
}

/// `YYYY-MM-DD HH:MM:SS` en UTC.
pub fn fmt_ts(ts: i64) -> String {
    let days = ts.div_euclid(86_400);
    let secs = ts.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_variants() {
        assert_eq!(parse_iso("1970-01-01"), Some(0.0));
        assert_eq!(parse_iso("2026-11-27T23:33:55Z"), Some(1_795_822_435.0));
        assert_eq!(
            parse_iso("2026-11-27T23:33:55+00:00"),
            Some(1_795_822_435.0)
        );
        assert_eq!(
            parse_iso("2026-11-28T01:33:55+02:00"),
            Some(1_795_822_435.0)
        );
        let f = parse_iso("2026-11-27T23:33:55.015659Z").unwrap();
        assert!((f - 1_795_822_435.015659).abs() < 1e-6);
        assert_eq!(parse_iso("2024-13-01"), None);
        assert_eq!(parse_iso("basura"), None);
    }

    #[test]
    fn old_format_and_roundtrip() {
        let t = parse_time_header("240501", Some("10:00:00")).unwrap();
        assert_eq!(fmt_ts(t as i64), "2024-05-01 10:00:00");
        assert_eq!(
            parse_time_header("240501", Some(" 9:05:01".trim())),
            Some(t - 3299.0)
        );
        assert_eq!(fmt_ts(1_795_822_435), "2026-11-27 23:33:55");
    }
}
