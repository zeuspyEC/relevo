//! Ritmo de consumo: con el % usado y la hora de reinicio de una ventana se sabe cuánto tiempo lleva
//! abierta, y de ahí el ritmo medio y cuándo llegarías al límite si sigues igual. No necesita
//! historial: es la misma cuenta que hace Claude en su pantalla de «Uso».

use crate::usage::UsageWindow;
use crate::util;
use chrono::{DateTime, Duration, Local};
use serde_json::{json, Value};

pub const FIVE_HOURS: i64 = 5 * 3600;
pub const SEVEN_DAYS: i64 = 7 * 24 * 3600;

#[derive(Clone, Debug, PartialEq)]
pub enum Level {
    /// Al ritmo actual sobra margen.
    Ok,
    /// Terminarías la ventana cerca del límite (≥ 85 %).
    Tight,
    /// Llegarías al límite antes del reinicio.
    Over,
    /// Ya está al límite.
    Full,
}

#[derive(Clone, Debug)]
pub struct Forecast {
    pub level: Level,
    /// % proyectado al momento del reinicio (puede pasar de 100).
    pub projected: f64,
    /// Cuándo se llegaría al 100 % (si pasa antes del reinicio).
    pub hits_at: Option<DateTime<Local>>,
    pub resets_at: DateTime<Local>,
    /// % que se puede usar por día (ventana semanal) o por hora (5 h) para llegar justo al reinicio.
    pub budget: f64,
    pub message: String,
}

/// Pronóstico de una ventana de `len_secs` segundos. `None` si falta información o la ventana
/// está recién abierta (con muy poco tiempo el ritmo no dice nada).
pub fn forecast(w: &UsageWindow, len_secs: i64, now: DateTime<Local>) -> Option<Forecast> {
    let pct = w.effective()?;
    let resets_at = w.resets_at.filter(|r| *r > now)?;
    let len = Duration::seconds(len_secs);
    let start = resets_at - len;
    let elapsed = (now - start).num_seconds().max(0) as f64;
    let left = (resets_at - now).num_seconds().max(1) as f64;
    let weekly = len_secs > FIVE_HOURS;
    let unit = if weekly { 86_400.0 } else { 3_600.0 };
    let budget = ((100.0 - pct).max(0.0) / (left / unit)).max(0.0);
    let when = util::when(resets_at);

    if pct >= 99.5 {
        return Some(Forecast {
            level: Level::Full,
            projected: pct,
            hits_at: None,
            resets_at,
            budget: 0.0,
            message: format!("Al límite: vuelve a tener cupo {when}."),
        });
    }
    // Ritmo fiable solo con al menos el 10 % de la ventana transcurrido (30 min en 5 h, ~17 h en la semana).
    if elapsed < len_secs as f64 * 0.10 || pct <= 0.0 {
        return None;
    }
    let rate = pct / elapsed; // % por segundo
    let projected = pct + rate * left;
    let hits_at = (projected >= 100.0).then(|| now + Duration::seconds(((100.0 - pct) / rate) as i64));
    let level = if hits_at.is_some() {
        Level::Over
    } else if projected >= 85.0 {
        Level::Tight
    } else {
        Level::Ok
    };
    let budget_txt = if weekly { format!("~{budget:.0}% por día") } else { format!("~{budget:.0}% por hora") };
    let message = match (&level, hits_at) {
        (Level::Over, Some(h)) => format!("A este ritmo llegarías al límite {}, antes del reinicio ({when}). Para llegar justo: {budget_txt}.", util::when(h)),
        (Level::Tight, _) => format!("Vas justo: terminarías cerca del {projected:.0}%. Margen: {budget_txt} hasta el reinicio."),
        _ => format!("Vas bien: al ritmo actual cerrarías cerca del {projected:.0}%. Puedes usar {budget_txt}."),
    };
    Some(Forecast { level, projected, hits_at, resets_at, budget, message })
}

impl Forecast {
    pub fn dto(&self) -> Value {
        json!({
            "level": match self.level { Level::Ok => "ok", Level::Tight => "tight", Level::Over => "over", Level::Full => "full" },
            "projected": self.projected.round(),
            "hitsAt": self.hits_at.map(|t| t.timestamp_millis()),
            "budget": (self.budget * 10.0).round() / 10.0,
            "message": self.message,
        })
    }
}

/// ¿Hay cupo para empezar una tarea ahora? Deja un margen en la ventana de 5 h (una tarea consume)
/// y no empieza nada si la semanal está prácticamente agotada.
pub fn has_room(five: Option<&UsageWindow>, week: Option<&UsageWindow>) -> bool {
    let p5 = five.and_then(|w| w.effective()).unwrap_or(0.0);
    let p7 = week.and_then(|w| w.effective()).unwrap_or(0.0);
    p5 < 90.0 && p7 < 97.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(pct: f64, resets_in_secs: i64, now: DateTime<Local>) -> UsageWindow {
        UsageWindow { percent: Some(pct), resets_at: Some(now + Duration::seconds(resets_in_secs)) }
    }

    #[test]
    fn weekly_over_pace() {
        let now = Local::now();
        // Van 3 días de 7 y ya se usó el 73 %: se llega al límite antes del reinicio.
        let f = forecast(&win(73.0, 4 * 86_400, now), SEVEN_DAYS, now).unwrap();
        assert_eq!(f.level, Level::Over);
        let h = f.hits_at.unwrap();
        assert!(h > now && h < f.resets_at);
        // Quedan 27 % para 4 días: ~6,75 % por día.
        assert!((f.budget - 6.75).abs() < 0.1);
    }

    #[test]
    fn weekly_fine() {
        let now = Local::now();
        // Van 5 días y se usó el 32 %: se cerraría cerca del 45 %.
        let f = forecast(&win(32.0, 2 * 86_400, now), SEVEN_DAYS, now).unwrap();
        assert_eq!(f.level, Level::Ok);
        assert!((f.projected - 44.8).abs() < 0.5);
    }

    #[test]
    fn too_early_or_full() {
        let now = Local::now();
        // 10 minutos después de abrir la ventana de 5 h no hay ritmo fiable.
        assert!(forecast(&win(20.0, FIVE_HOURS - 600, now), FIVE_HOURS, now).is_none());
        let f = forecast(&win(100.0, 3600, now), FIVE_HOURS, now).unwrap();
        assert_eq!(f.level, Level::Full);
    }

    #[test]
    fn room_for_tasks() {
        let now = Local::now();
        assert!(has_room(Some(&win(40.0, 3600, now)), Some(&win(70.0, 86_400, now))));
        assert!(!has_room(Some(&win(92.0, 3600, now)), None));
        assert!(!has_room(None, Some(&win(98.0, 3600, now))));
        // Ventana ya reiniciada: cuenta como vacía.
        assert!(has_room(Some(&UsageWindow { percent: Some(100.0), resets_at: Some(now - Duration::seconds(5)) }), None));
        assert!(has_room(None, None));
    }
}
