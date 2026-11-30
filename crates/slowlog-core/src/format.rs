//! Formato de números y unidades, igual que la versión de referencia.

/// Inserta separadores de miles en un número ya formateado (`1234567.5` -> `1,234,567.5`).
pub fn group_thousands(text: &str) -> String {
    let (sign, body) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text),
    };
    let (int, frac) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    let mut out = String::with_capacity(text.len() + int.len() / 3);
    out.push_str(sign);
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

/// `{:,.Nf}` de Python.
pub fn fixed(value: f64, decimals: usize) -> String {
    group_thousands(&format!("{value:.decimals$}"))
}

/// Entero con separadores de miles.
pub fn int(value: u64) -> String {
    group_thousands(&value.to_string())
}

pub fn fmt_time(seconds: f64) -> String {
    if seconds == 0.0 {
        "0".into()
    } else if seconds < 1e-3 {
        format!("{}µs", fixed(seconds * 1e6, 0))
    } else if seconds < 1.0 {
        format!("{}ms", fixed(seconds * 1e3, 1))
    } else {
        format!("{}s", fixed(seconds, 2))
    }
}

/// Contadores. El umbral de `k` es 10 000 pero el divisor es 1 000 (`44221 -> 44.22k`).
pub fn fmt_count(value: f64) -> String {
    for (threshold, divisor, suffix) in [(1e9, 1e9, "G"), (1e6, 1e6, "M"), (1e4, 1e3, "k")] {
        if value.abs() >= threshold {
            return format!("{}{suffix}", fixed(value / divisor, 2));
        }
    }
    if value.fract() == 0.0 {
        fixed(value, 0)
    } else {
        fixed(value, 2)
    }
}

/// Bytes con base 1024.
pub fn fmt_bytes(value: f64) -> String {
    for (limit, suffix) in [(1073741824.0, "G"), (1048576.0, "M"), (1024.0, "k")] {
        if value.abs() >= limit {
            return format!("{}{suffix}", fixed(value / limit, 2));
        }
    }
    fixed(value, 0)
}

/// Formateador adecuado para el nombre de una métrica.
pub fn formatter(name: &str) -> fn(f64) -> String {
    if name.ends_with("_time") || name.ends_with("_wait") {
        fmt_time
    } else if name.starts_with("Bytes_") {
        fmt_bytes
    } else {
        fmt_count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_formatting() {
        assert_eq!(fmt_count(44221.0), "44.22k");
        assert_eq!(fmt_count(10000.0), "10.00k");
        assert_eq!(fmt_count(9999.0), "9,999");
        assert_eq!(fmt_count(107631.0), "107.63k");
        assert_eq!(fmt_count(2.5e6), "2.50M");
        assert_eq!(fmt_count(1.5e9), "1.50G");
        assert_eq!(fmt_count(12.5), "12.50");
        assert_eq!(fmt_count(0.0), "0");
    }

    #[test]
    fn time_and_bytes() {
        assert_eq!(fmt_time(0.0), "0");
        assert_eq!(fmt_time(0.00071), "710µs");
        assert_eq!(fmt_time(0.0123), "12.3ms");
        assert_eq!(fmt_time(1234.5), "1,234.50s");
        assert_eq!(fmt_bytes(36956.0), "36.09k");
        assert_eq!(fmt_bytes(512.0), "512");
        assert_eq!(fmt_bytes(3.0 * 1073741824.0), "3.00G");
    }

    #[test]
    fn grouping() {
        assert_eq!(group_thousands("1234567.5"), "1,234,567.5");
        assert_eq!(group_thousands("-999"), "-999");
        assert_eq!(group_thousands("-1000"), "-1,000");
    }
}
