//! Consumo que guarda el medidor por cada carpeta de configuración.

use crate::{paths, util};
use chrono::{DateTime, Local};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct UsageWindow {
    pub percent: Option<f64>,
    pub resets_at: Option<DateTime<Local>>,
}

impl UsageWindow {
    pub fn has_reset(&self) -> bool { self.resets_at.is_some_and(|r| r <= Local::now()) }
    /// Porcentaje vigente: si la ventana ya se reinició, el uso guardado ya no aplica.
    pub fn effective(&self) -> Option<f64> { if self.has_reset() { Some(0.0) } else { self.percent } }
}

#[derive(Clone, Debug)]
pub struct UsageInfo {
    pub five_hour: Option<UsageWindow>,
    pub seven_day: Option<UsageWindow>,
    pub updated_at: DateTime<Local>,
}

impl UsageInfo {
    pub fn load(normalized_dir: &str) -> Option<UsageInfo> {
        let text = std::fs::read_to_string(paths::usage_file_for(normalized_dir)).ok()?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Option<UsageInfo> {
        let o: Value = serde_json::from_str(text).ok()?;
        Some(UsageInfo {
            five_hour: window(&o["fiveHour"]),
            seven_day: window(&o["sevenDay"]),
            updated_at: util::from_unix_ms(o["updatedAt"].as_i64().unwrap_or(0))?,
        })
    }
}

fn window(v: &Value) -> Option<UsageWindow> {
    let o = v.as_object()?;
    Some(UsageWindow {
        percent: o.get("pct").and_then(Value::as_f64),
        resets_at: o.get("resetsAt").and_then(Value::as_i64).and_then(util::from_unix_secs),
    })
}

/// Cuándo vuelve a tener cupo la cuenta: la mayor hora de reinicio entre las ventanas llenas,
/// o si ninguna está llena, la próxima hora de reinicio conocida.
pub fn resume_time(config_dir: &str) -> Option<DateTime<Local>> {
    let u = UsageInfo::load(&paths::normalize_config_dir(Some(config_dir)))?;
    let wins = [u.five_hour.as_ref(), u.seven_day.as_ref()];
    let full: Vec<_> = wins.iter().flatten().filter(|w| w.percent.is_some_and(|p| p >= 99.0)).filter_map(|w| w.resets_at).collect();
    if let Some(max) = full.into_iter().max() {
        return Some(max);
    }
    wins.iter().flatten().filter_map(|w| w.resets_at).filter(|t| *t > Local::now()).min()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_meter_file() {
        let future = Local::now().timestamp() + 3600;
        let text = format!(r#"{{"updatedAt":1700000000000,"fiveHour":{{"pct":42.5,"resetsAt":{future}}},"sevenDay":{{"pct":null,"resetsAt":null}}}}"#);
        let u = UsageInfo::parse(&text).unwrap();
        assert_eq!(u.five_hour.as_ref().unwrap().effective(), Some(42.5));
        assert_eq!(u.seven_day.as_ref().unwrap().percent, None);
    }

    #[test]
    fn past_reset_counts_as_zero() {
        let w = UsageWindow { percent: Some(100.0), resets_at: util::from_unix_secs(1) };
        assert_eq!(w.effective(), Some(0.0));
    }
}
