use crate::settings_server::WM_APP_RELOAD_CONFIG;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

const REFRESH_TTL: Duration = Duration::from_secs(15 * 60);
const RETRY_TTL: Duration = Duration::from_secs(60);

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct HourlyPoint {
    pub label: String,
    pub temp_c: f32,
    pub code: i64,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct DailyPoint {
    pub label: String,
    pub max_c: f32,
    pub min_c: f32,
    pub code: i64,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct WeatherData {
    pub location_name: String,
    pub temp_c: f32,
    pub feels_like_c: f32,
    pub humidity: i64,
    pub wind_kmh: f32,
    pub code: i64,
    pub is_day: bool,
    pub hourly: Vec<HourlyPoint>,
    pub daily: Vec<DailyPoint>,
    pub fetched_at: Instant,
    pub failed: bool,
}

pub struct WeatherCache {
    store: Arc<Mutex<HashMap<String, WeatherData>>>,
    in_flight: Arc<Mutex<HashSet<String>>>,
}

impl Default for WeatherCache {
    fn default() -> Self {
        Self::new()
    }
}

impl WeatherCache {
    pub fn new() -> Self {
        Self {
            store: Arc::new(Mutex::new(HashMap::new())),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn get(&self, key: &str) -> Option<WeatherData> {
        let norm = key.trim().to_ascii_lowercase();
        let guard = self.store.lock().unwrap_or_else(|p| p.into_inner());
        guard.get(&norm).cloned()
    }

    pub fn invalidate(&self, key: &str) {
        let norm = key.trim().to_ascii_lowercase();
        if let Ok(mut g) = self.store.lock() {
            g.remove(&norm);
        }
    }

    pub fn request_if_needed(
        &self,
        name: &str,
        lat: Option<f64>,
        lon: Option<f64>,
        dock_hwnd: HWND,
    ) {
        let trimmed = name.trim();
        if trimmed.is_empty() && (lat.is_none() || lon.is_none()) {
            return;
        }
        let key = trimmed.to_ascii_lowercase();
        {
            let guard = self.store.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(existing) = guard.get(&key) {
                let ttl = if existing.failed {
                    RETRY_TTL
                } else {
                    REFRESH_TTL
                };
                if existing.fetched_at.elapsed() < ttl {
                    return;
                }
            }
        }
        {
            let mut flight = self.in_flight.lock().unwrap_or_else(|p| p.into_inner());
            if !flight.insert(key.clone()) {
                return;
            }
        }

        let store = Arc::clone(&self.store);
        let in_flight = Arc::clone(&self.in_flight);
        let loc_name = trimmed.to_string();
        let hwnd_val = dock_hwnd.0 as usize;

        std::thread::spawn(move || {
            let fetched = fetch_open_meteo(&loc_name, lat, lon);
            let entry = fetched.unwrap_or_else(|| WeatherData {
                location_name: loc_name.clone(),
                temp_c: 0.0,
                feels_like_c: 0.0,
                humidity: 0,
                wind_kmh: 0.0,
                code: -1,
                is_day: true,
                hourly: Vec::new(),
                daily: Vec::new(),
                fetched_at: Instant::now(),
                failed: true,
            });
            if let Ok(mut g) = store.lock() {
                g.insert(key.clone(), entry);
            }
            if let Ok(mut f) = in_flight.lock() {
                f.remove(&key);
            }
            if hwnd_val != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(hwnd_val as *mut c_void)),
                        WM_APP_RELOAD_CONFIG,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        });
    }
}

#[allow(dead_code)]
pub fn format_temp(temp_c: f32, fahrenheit: bool) -> String {
    if fahrenheit {
        format!("{:.0}°F", temp_c * 1.8 + 32.0)
    } else {
        format!("{:.0}°C", temp_c)
    }
}

pub fn wmo_weather_info(code: i64, is_day: bool) -> (&'static str, &'static str) {
    match code {
        0 => (if is_day { "☀" } else { "🌙" }, "Despejado"),
        1 | 2 => (if is_day { "⛅" } else { "☁" }, "Parcialmente nublado"),
        3 => ("☁", "Nublado"),
        45 | 48 => ("🌫", "Niebla"),
        51 | 53 | 55 | 56 | 57 => ("🌦", "Llovizna"),
        61 | 63 | 65 | 66 | 67 | 80 | 81 | 82 => ("🌧", "Lluvia"),
        71 | 73 | 75 | 77 | 85 | 86 => ("❄", "Nieve"),
        95 | 96 | 99 => ("⛈", "Tormenta"),
        _ => ("⛅", "Clima"),
    }
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else if b == b' ' {
            out.push_str("%20");
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn winhttp_get_json(host: &str, path: &str) -> Option<Value> {
    let host_h = HSTRING::from(host);
    let path_h = HSTRING::from(path);
    unsafe {
        let session = WinHttpOpen(
            w!("AliothDockbar/2.8"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return None;
        }
        let _ = WinHttpSetTimeouts(session, 5000, 5000, 6000, 6000);
        let conn = WinHttpConnect(session, &host_h, 443, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return None;
        }
        let req = WinHttpOpenRequest(
            conn,
            w!("GET"),
            &path_h,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return None;
        }
        let ok = WinHttpSendRequest(req, None, None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok();
        let mut body = Vec::new();
        if ok {
            loop {
                let mut avail = 0u32;
                if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                    break;
                }
                let to_read = (avail as usize).min(16384);
                let mut chunk = vec![0u8; to_read];
                let mut read = 0u32;
                if WinHttpReadData(
                    req,
                    chunk.as_mut_ptr().cast::<c_void>(),
                    to_read as u32,
                    &mut read,
                )
                .is_err()
                    || read == 0
                {
                    break;
                }
                body.extend_from_slice(&chunk[..read as usize]);
                if body.len() > 262_144 {
                    break;
                }
            }
        }
        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);
        if body.is_empty() {
            return None;
        }
        serde_json::from_slice(&body).ok()
    }
}

fn parse_lat_lon_str(s: &str) -> Option<(f64, f64)> {
    let mut parts = s.split(',');
    let la: f64 = parts.next()?.trim().parse().ok()?;
    let lo: f64 = parts.next()?.trim().parse().ok()?;
    if parts.next().is_none()
        && la.is_finite()
        && lo.is_finite()
        && (-90.0..=90.0).contains(&la)
        && (-180.0..=180.0).contains(&lo)
    {
        Some((la, lo))
    } else {
        None
    }
}

fn fetch_open_meteo(name: &str, lat_opt: Option<f64>, lon_opt: Option<f64>) -> Option<WeatherData> {
    let (resolved_name, lat, lon) = match (lat_opt, lon_opt) {
        (Some(la), Some(lo)) if la.is_finite() && lo.is_finite() && (la != 0.0 || lo != 0.0) => {
            (name.to_string(), la, lo)
        }
        _ => {
            if let Some((la, lo)) = parse_lat_lon_str(name) {
                (name.to_string(), la, lo)
            } else {
                let q = percent_encode(name);
                let geo = winhttp_get_json(
                    "geocoding-api.open-meteo.com",
                    &format!("/v1/search?name={q}&count=1&language=es&format=json"),
                )?;
                let first = geo.get("results")?.as_array()?.first()?;
                let la = first.get("latitude")?.as_f64()?;
                let lo = first.get("longitude")?.as_f64()?;
                let nm = first
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or(name)
                    .to_string();
                (nm, la, lo)
            }
        }
    };

    let path = format!(
        "/v1/forecast?latitude={lat:.4}&longitude={lon:.4}&current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,wind_speed_10m,is_day&hourly=temperature_2m,weather_code&daily=temperature_2m_max,temperature_2m_min,weather_code&timezone=auto&forecast_days=5"
    );
    let data = winhttp_get_json("api.open-meteo.com", &path)?;
    let cur = data.get("current")?;
    let temp_c = cur.get("temperature_2m")?.as_f64()? as f32;
    let feels_like_c = cur
        .get("apparent_temperature")
        .and_then(|v| v.as_f64())
        .unwrap_or(f64::from(temp_c)) as f32;
    let humidity = cur
        .get("relative_humidity_2m")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let wind_kmh = cur
        .get("wind_speed_10m")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0) as f32;
    let code = cur
        .get("weather_code")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let is_day = cur.get("is_day").and_then(|v| v.as_i64()).unwrap_or(1) != 0;
    let cur_time_prefix = cur
        .get("time")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .get(..13)
        .unwrap_or("");

    let mut hourly = Vec::new();
    if let Some(hobj) = data.get("hourly") {
        let times = hobj.get("time").and_then(|v| v.as_array());
        let temps = hobj.get("temperature_2m").and_then(|v| v.as_array());
        let codes = hobj.get("weather_code").and_then(|v| v.as_array());
        if let (Some(ts), Some(tm), Some(cs)) = (times, temps, codes) {
            let start = ts
                .iter()
                .position(|v| {
                    v.as_str()
                        .map(|s| !cur_time_prefix.is_empty() && s.starts_with(cur_time_prefix))
                        .unwrap_or(false)
                })
                .unwrap_or(0);
            for (idx, ts_val) in ts.iter().enumerate().skip(start + 1) {
                if hourly.len() >= 4 {
                    break;
                }
                let lbl = ts_val
                    .as_str()
                    .and_then(|s| s.get(11..16))
                    .unwrap_or("--:--")
                    .to_string();
                let tc = tm
                    .get(idx)
                    .and_then(|v| v.as_f64())
                    .unwrap_or(f64::from(temp_c)) as f32;
                let wc = cs.get(idx).and_then(|v| v.as_i64()).unwrap_or(code);
                hourly.push(HourlyPoint {
                    label: lbl,
                    temp_c: tc,
                    code: wc,
                });
            }
        }
    }

    let mut daily = Vec::new();
    if let Some(dobj) = data.get("daily") {
        let dates = dobj.get("time").and_then(|v| v.as_array());
        let maxs = dobj.get("temperature_2m_max").and_then(|v| v.as_array());
        let mins = dobj.get("temperature_2m_min").and_then(|v| v.as_array());
        let codes = dobj.get("weather_code").and_then(|v| v.as_array());
        if let (Some(ds), Some(mx), Some(mn), Some(cs)) = (dates, maxs, mins, codes) {
            for (idx, ds_val) in ds.iter().enumerate().take(4) {
                let lbl = if idx == 0 {
                    "Hoy".to_string()
                } else {
                    ds_val
                        .as_str()
                        .and_then(|s| s.get(5..10))
                        .unwrap_or("--")
                        .to_string()
                };
                let max_c = mx.get(idx).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                let min_c = mn.get(idx).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                let wc = cs.get(idx).and_then(|v| v.as_i64()).unwrap_or(0);
                daily.push(DailyPoint {
                    label: lbl,
                    max_c,
                    min_c,
                    code: wc,
                });
            }
        }
    }

    Some(WeatherData {
        location_name: resolved_name,
        temp_c,
        feels_like_c,
        humidity,
        wind_kmh,
        code,
        is_day,
        hourly,
        daily,
        fetched_at: Instant::now(),
        failed: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encode_and_temp_conversion_work() {
        assert_eq!(
            percent_encode("Ciudad de México"),
            "Ciudad%20de%20M%C3%A9xico"
        );
        assert_eq!(format_temp(25.0, false), "25°C");
        assert_eq!(format_temp(25.0, true), "77°F");
        assert_eq!(wmo_weather_info(95, true), ("⛈", "Tormenta"));
    }
}
