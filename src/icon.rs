//! Ícono de la bandeja: anillo neón con el consumo de 5 h de la cuenta activa y, dentro, las dos barras
//! del logo. Se dibuja píxel a píxel (con suavizado) y se convierte en un HICON de Windows.

use windows::Win32::Graphics::Gdi::{CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

type Rgb = (u8, u8, u8);
const BG: Rgb = (0x04, 0x06, 0x0A);
const TRACK: Rgb = (0x1E, 0x33, 0x52);
const CYAN: Rgb = (0x38, 0xE1, 0xFF);
const BLUE: Rgb = (0x2E, 0x6B, 0xFF);
const RED: Rgb = (0xFF, 0x2E, 0x55);
const AMBER: Rgb = (0xFF, 0xB5, 0x47);
const GREY: Rgb = (0x5B, 0x70, 0x91);

/// Color de un punto (x, y) en coordenadas de 0..1, o None si es transparente.
fn sample(x: f64, y: f64, pct: Option<f64>, enabled: bool) -> Option<Rgb> {
    let (dx, dy) = (x - 0.5, y - 0.5);
    let r = (dx * dx + dy * dy).sqrt();
    let outer = 0.5;
    let inner = 0.33;
    if r > outer {
        return None;
    }
    if r >= inner {
        // Anillo: desde arriba, en sentido horario.
        let mut ang = dx.atan2(-dy);
        if ang < 0.0 {
            ang += std::f64::consts::TAU;
        }
        let frac = ang / std::f64::consts::TAU;
        if !enabled {
            return Some(GREY);
        }
        return Some(match pct {
            Some(p) if frac * 100.0 <= p.clamp(0.0, 100.0) => {
                if p >= 90.0 {
                    RED
                } else if p >= 70.0 {
                    AMBER
                } else {
                    CYAN
                }
            }
            Some(_) => TRACK,
            None => TRACK,
        });
    }
    // Dentro: las dos barras inclinadas del logo (coordenadas del SVG de 64×64, centradas).
    let s = 64.0 / (inner * 2.0 * 0.92);
    let (u, v) = (32.0 + dx * s, 32.0 + dy * s);
    if (12.0..=52.0).contains(&v) {
        let shift = (v - 12.0) * 11.0 / 40.0;
        let (b1, b2) = (24.0 - shift, 39.0 - shift);
        if u >= b1 && u <= b1 + 10.0 {
            return Some(if enabled { CYAN } else { GREY });
        }
        if u >= b2 && u <= b2 + 10.0 {
            return Some(if enabled { BLUE } else { GREY });
        }
    }
    Some(BG)
}

/// Píxeles BGRA (de arriba abajo) del ícono, con 4×4 muestras por píxel.
pub fn pixels(size: i32, pct: Option<f64>, enabled: bool) -> Vec<u8> {
    let n = size.max(8) as usize;
    let mut out = vec![0u8; n * n * 4];
    const SS: usize = 4;
    for py in 0..n {
        for px in 0..n {
            let (mut r, mut g, mut b, mut a) = (0.0, 0.0, 0.0, 0.0);
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = (px as f64 + (sx as f64 + 0.5) / SS as f64) / n as f64;
                    let y = (py as f64 + (sy as f64 + 0.5) / SS as f64) / n as f64;
                    if let Some(c) = sample(x, y, pct, enabled) {
                        r += c.0 as f64;
                        g += c.1 as f64;
                        b += c.2 as f64;
                        a += 1.0;
                    }
                }
            }
            let i = (py * n + px) * 4;
            if a > 0.0 {
                let cov = a / (SS * SS) as f64;
                out[i] = (b / a) as u8;
                out[i + 1] = (g / a) as u8;
                out[i + 2] = (r / a) as u8;
                out[i + 3] = (cov * 255.0).round() as u8;
            }
        }
    }
    out
}

pub fn make(size: i32, pct: Option<f64>, enabled: bool) -> Option<HICON> {
    let px = pixels(size, pct, enabled);
    unsafe {
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size, // de arriba abajo
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
        let mask_bits = vec![0u8; ((size as usize + 15) / 16 * 2) * size as usize];
        let mask = CreateBitmap(size, size, 1, 1, Some(mask_bits.as_ptr() as *const _));
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_shows_usage() {
        // Arriba del anillo (inicio del arco) con 50 %: color de uso; abajo-izquierda: pista.
        assert_eq!(sample(0.5, 0.05, Some(50.0), true), Some(CYAN));
        assert_eq!(sample(0.12, 0.7, Some(50.0), true), Some(TRACK));
        assert_eq!(sample(0.5, 0.05, Some(95.0), true), Some(RED));
        assert_eq!(sample(0.5, 0.05, Some(50.0), false), Some(GREY));
        assert_eq!(sample(0.0, 0.0, Some(50.0), true), None);
    }

    #[test]
    fn pixel_buffer_size() {
        assert_eq!(pixels(16, None, true).len(), 16 * 16 * 4);
    }
}
