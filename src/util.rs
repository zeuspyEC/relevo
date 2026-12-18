//! Utilidades de texto y fechas.

use chrono::{DateTime, Datelike, Local, TimeZone};

/// Recorta a `max` caracteres (no bytes) con «…».
pub fn trim(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Junta espacios y saltos de línea en un solo espacio.
pub fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

const DAYS: [&str; 7] = ["lun", "mar", "mié", "jue", "vie", "sáb", "dom"];

/// «hoy 17:40», «mañana 09:00», «mié 23 17:00» o «23/12 17:00».
pub fn when(t: DateTime<Local>) -> String {
    let now = Local::now();
    let hm = t.format("%H:%M");
    let days = (t.date_naive() - now.date_naive()).num_days();
    match days {
        0 => format!("hoy {hm}"),
        1 => format!("mañana {hm}"),
        2..=6 => format!("{} {} {hm}", DAYS[t.weekday().num_days_from_monday() as usize], t.day()),
        _ => format!("{:02}/{:02} {hm}", t.day(), t.month()),
    }
}

pub fn from_unix_secs(s: i64) -> Option<DateTime<Local>> {
    Local.timestamp_opt(s, 0).single()
}

pub fn from_unix_ms(ms: i64) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(ms).single()
}

/// Identificador aleatorio en hex (para lanzamientos).
pub fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_counts_chars() {
        assert_eq!(trim("canción", 10), "canción");
        assert_eq!(trim("abcdef", 4), "abc…");
    }

    #[test]
    fn squash_joins_whitespace() {
        assert_eq!(squash(" a \n b\t c "), "a b c");
    }

    #[test]
    fn when_today() {
        let t = Local::now();
        assert!(when(t).starts_with("hoy "));
    }
}
