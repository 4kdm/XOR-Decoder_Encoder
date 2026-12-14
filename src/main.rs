#![windows_subsystem = "windows"]
use eframe::egui::{
    self, Color32, FontFamily, FontId, Frame, Id, Key, Margin, Order, Pos2, Rect, RichText,
    Rounding, ScrollArea, Sense, Stroke, TextEdit, Vec2,
    text::{LayoutJob, TextFormat},
};
use rodio::{buffer::SamplesBuffer, OutputStream, OutputStreamHandle};
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ZINC_950: Color32 = Color32::from_rgb(9, 9, 11);
const ZINC_900: Color32 = Color32::from_rgb(24, 24, 27);
const ZINC_800: Color32 = Color32::from_rgb(39, 39, 42);
const ZINC_700: Color32 = Color32::from_rgb(63, 63, 70);
const ZINC_600: Color32 = Color32::from_rgb(82, 82, 91);
const ZINC_500: Color32 = Color32::from_rgb(113, 113, 122);
const ZINC_400: Color32 = Color32::from_rgb(161, 161, 170);
const ZINC_200: Color32 = Color32::from_rgb(228, 228, 231);
const ZINC_100: Color32 = Color32::from_rgb(244, 244, 245);
const EMERALD_500: Color32 = Color32::from_rgb(16, 185, 129);
const EMERALD_400: Color32 = Color32::from_rgb(52, 211, 153);
const EMERALD_300: Color32 = Color32::from_rgb(110, 231, 183);
const AMBER_HIGHLIGHT: Color32 = Color32::from_rgba_premultiplied(180, 130, 20, 110);

// Reveal animation: dot, then line, then the line opens into the full panel.
const REVEAL_SECS: f32 = 0.7;
const SETTINGS_W: f32 = 340.0;
const SETTINGS_H: f32 = 460.0;
const CONFIRM_W: f32 = 340.0;
const CONFIRM_H: f32 = 170.0;
const MODDING_W: f32 = 240.0;

const SAMPLE_RATE: u32 = 44_100;
const AXES: [&str; 3] = ["x", "y", "z"];

// ---------- easing helpers ----------

fn ease_out_cubic(x: f32) -> f32 {
    1.0 - (1.0 - x).powi(3)
}

fn ease_in_out_cubic(x: f32) -> f32 {
    if x < 0.5 {
        4.0 * x * x * x
    } else {
        1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| lerp(x as f32, y as f32, t.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// The shape that is visible at animation progress t (0 = closed, 1 = open),
/// centered on the full panel rectangle.
///   0.00 - 0.25  a dot grows
///   0.25 - 0.45  the dot flattens into a thin line
///   0.45 - 0.75  the line stretches sideways to full width
///   0.75 - 1.00  the line opens up to full height
fn reveal_rect(t: f32, full: Rect) -> Rect {
    let c = full.center();
    let dot = 8.0;
    let line_h = 2.0;
    let line_w = 56.0;

    let (w, h) = if t < 0.25 {
        let k = ease_out_cubic(t / 0.25);
        (dot * k, dot * k)
    } else if t < 0.45 {
        let k = ease_in_out_cubic((t - 0.25) / 0.20);
        (lerp(dot, line_w, k), lerp(dot, line_h, k))
    } else if t < 0.75 {
        let k = ease_in_out_cubic((t - 0.45) / 0.30);
        (lerp(line_w, full.width(), k), line_h)
    } else {
        let k = ease_out_cubic((t - 0.75) / 0.25);
        (full.width(), lerp(line_h, full.height(), k))
    };

    Rect::from_center_size(c, Vec2::new(w.max(0.5), h.max(0.5)))
}

/// Paints the visible reveal shape. It starts as an accent dot and line and
/// turns into the surface color as the panel opens.
fn paint_reveal(
    painter: &egui::Painter,
    reveal: Rect,
    t: f32,
    accent: Color32,
    surface: Color32,
    stroke_w: f32,
    radius: f32,
) {
    let body = mix_color(accent, surface, smoothstep(0.70, 0.85, t));
    let r = (reveal.width().min(reveal.height()) / 2.0).min(radius);
    painter.rect(reveal, Rounding::same(r), body, Stroke::new(stroke_w, accent));
}

// ---------- random ----------

static RNG_STATE: AtomicU32 = AtomicU32::new(0x2545_F491);

fn seed_rng() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(1);
    RNG_STATE.store(nanos | 1, Ordering::Relaxed);
}

/// Returns a pseudo-random number from 0.0 to 1.0 (xorshift).
fn rand01() -> f32 {
    let mut x = RNG_STATE.load(Ordering::Relaxed);
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    RNG_STATE.store(x, Ordering::Relaxed);
    x as f32 / u32::MAX as f32
}

// ---------- sounds ----------

#[derive(Clone, Copy)]
enum Sound {
    Hover,
    Click,
    Open,
    Close,
    Reset,
    Typing,
}

/// A short pop: a quick downward pitch drop with a tiny click at the start.
/// The pitch moves about 10% up or down each time, so repeats never sound identical.
fn pop(base_hz: f32, volume: f32) -> Vec<f32> {
    let jitter = 0.90 + rand01() * 0.20;
    let start_hz = base_hz * jitter * 1.8;
    let end_hz = base_hz * jitter * 0.55;
    let n = (SAMPLE_RATE as f32 * 0.06) as usize;
    let mut phase = 0.0f32;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / n as f32;
        let hz = end_hz + (start_hz - end_hz) * (1.0 - t).powi(4);
        phase += 2.0 * PI * hz / SAMPLE_RATE as f32;
        let env = (1.0 - t).powi(3);
        let click = (rand01() * 2.0 - 1.0) * (-(i as f32) / 40.0).exp() * 0.3;
        out.push((phase.sin() + click) * env * volume);
    }
    out
}

impl Sound {
    fn samples(self) -> Vec<f32> {
        match self {
            Sound::Hover => pop(1500.0, 0.04),
            Sound::Click => pop(900.0, 0.22),
            Sound::Open => pop(1000.0, 0.20),
            Sound::Close => pop(700.0, 0.20),
            Sound::Reset => pop(1100.0, 0.22),
            Sound::Typing => pop(1300.0, 0.10),
        }
    }
}

struct SoundPlayer {
    // The stream must stay alive for as long as we want to play sounds.
    _stream: Option<OutputStream>,
    handle: Option<OutputStreamHandle>,
}

impl SoundPlayer {
    fn new() -> Self {
        seed_rng();
        match OutputStream::try_default() {
            Ok((stream, handle)) => Self {
                _stream: Some(stream),
                handle: Some(handle),
            },
            Err(_) => Self {
                _stream: None,
                handle: None,
            },
        }
    }

    fn play(&self, kind: Sound) {
        if let Some(handle) = &self.handle {
            let _ = handle.play_raw(SamplesBuffer::new(1, SAMPLE_RATE, kind.samples()));
        }
    }
}

// ---------- theme ----------

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum FieldId {
    TopText,
    KeySize,
    Hexa,
    Binary,
    Deca,
    BottomText,
}

impl FieldId {
    fn label(self, swapped: bool) -> &'static str {
        match self {
            Self::TopText => {
                if swapped {
                    "modded"
                } else {
                    "original"
                }
            }
            Self::KeySize => "key size",
            Self::Hexa => "hexa",
            Self::Binary => "binary",
            Self::Deca => "deca",
            Self::BottomText => {
                if swapped {
                    "original"
                } else {
                    "original decoded"
                }
            }
        }
    }
}

/// A default key for one file extension, for example ext "pc" with hex "81".
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
struct FileKey {
    ext: String,
    hex: String,
}

fn default_file_keys() -> Vec<FileKey> {
    vec![
        FileKey {
            ext: "pc".to_string(),
            hex: "81".to_string(),
        },
        FileKey {
            ext: "bpc".to_string(),
            hex: "81".to_string(),
        },
    ]
}

#[derive(Clone, PartialEq)]
struct ThemeSettings {
    main_bg: Color32,
    surface_bg: Color32,
    border_color: Color32,
    accent_color: Color32,
    show_key_size: bool,
    show_hexa: bool,
    show_binary: bool,
    show_auto_find: bool,
    show_deca: bool,
    show_copy: bool,
    show_swap: bool,
    sounds_on: bool,
    corner_radius: f32,
    border_width: f32,
    file_keys: Vec<FileKey>,
}

impl Default for ThemeSettings {
    fn default() -> Self {
        Self {
            main_bg: ZINC_950,
            surface_bg: ZINC_900,
            border_color: ZINC_700,
            accent_color: EMERALD_500,
            show_key_size: true,
            show_hexa: true,
            show_binary: true,
            show_auto_find: true,
            show_deca: true,
            show_copy: true,
            show_swap: true,
            sounds_on: true,
            corner_radius: 8.0,
            border_width: 1.5,
            file_keys: default_file_keys(),
        }
    }
}

impl ThemeSettings {
    fn visible_controls_count(&self) -> usize {
        [
            self.show_key_size,
            self.show_hexa,
            self.show_binary,
            self.show_auto_find,
            self.show_deca,
            self.show_copy,
            self.show_swap,
        ]
        .iter()
        .filter(|&&b| b)
        .count()
    }
}

// ---------- settings file ----------

// The on-disk form of ThemeSettings. Colors are stored as [r, g, b, a] arrays
// so the JSON stays readable and doesn't depend on egui's serde support.
// Missing fields (for example file_keys in an older settings.json) are filled
// from the defaults.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct SavedSettings {
    main_bg: [u8; 4],
    surface_bg: [u8; 4],
    border_color: [u8; 4],
    accent_color: [u8; 4],
    show_key_size: bool,
    show_hexa: bool,
    show_binary: bool,
    show_auto_find: bool,
    show_deca: bool,
    show_copy: bool,
    show_swap: bool,
    sounds_on: bool,
    corner_radius: f32,
    border_width: f32,
    file_keys: Vec<FileKey>,
}

impl Default for SavedSettings {
    fn default() -> Self {
        Self::from_theme(&ThemeSettings::default())
    }
}

impl SavedSettings {
    fn from_theme(t: &ThemeSettings) -> Self {
        Self {
            main_bg: t.main_bg.to_array(),
            surface_bg: t.surface_bg.to_array(),
            border_color: t.border_color.to_array(),
            accent_color: t.accent_color.to_array(),
            show_key_size: t.show_key_size,
            show_hexa: t.show_hexa,
            show_binary: t.show_binary,
            show_auto_find: t.show_auto_find,
            show_deca: t.show_deca,
            show_copy: t.show_copy,
            show_swap: t.show_swap,
            sounds_on: t.sounds_on,
            corner_radius: t.corner_radius,
            border_width: t.border_width,
            file_keys: t.file_keys.clone(),
        }
    }

    fn into_theme(self) -> ThemeSettings {
        let color = |a: [u8; 4]| Color32::from_rgba_premultiplied(a[0], a[1], a[2], a[3]);
        ThemeSettings {
            main_bg: color(self.main_bg),
            surface_bg: color(self.surface_bg),
            border_color: color(self.border_color),
            accent_color: color(self.accent_color),
            show_key_size: self.show_key_size,
            show_hexa: self.show_hexa,
            show_binary: self.show_binary,
            show_auto_find: self.show_auto_find,
            show_deca: self.show_deca,
            show_copy: self.show_copy,
            show_swap: self.show_swap,
            sounds_on: self.sounds_on,
            corner_radius: self.corner_radius,
            border_width: self.border_width,
            file_keys: self.file_keys,
        }
    }
}

// %LOCALAPPDATA%\SuperDuperStudiosProduction\XOR_Decoder\settings.json
fn settings_path() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("AppData").join("Local"))
        })?;
    Some(
        local
            .join("SuperDuperStudiosProduction")
            .join("XOR_Decoder")
            .join("settings.json"),
    )
}

fn load_settings() -> ThemeSettings {
    settings_path()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<SavedSettings>(&text).ok())
        .map(SavedSettings::into_theme)
        .unwrap_or_default()
}

fn save_settings(settings: &ThemeSettings) {
    let Some(path) = settings_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let saved = SavedSettings::from_theme(settings);
    if let Ok(text) = serde_json::to_string_pretty(&saved) {
        let _ = fs::write(path, text);
    }
}

// ---------- JSON text helpers ----------

/// Byte range of the content between the braces of "name":{ ... }.
/// The save objects have no nested objects, so the first } closes it.
fn object_span(text: &str, name: &str) -> Option<(usize, usize)> {
    let pat = format!("\"{name}\":{{");
    let start = text.find(&pat)? + pat.len();
    let end = start + text[start..].find('}')?;
    Some((start, end))
}

/// Byte range of a bare value (number, true, false) for "key": inside a span.
fn bare_value_span(text: &str, span: (usize, usize), key: &str) -> Option<(usize, usize)> {
    let pat = format!("\"{key}\":");
    let inner = &text[span.0..span.1];
    let p = inner.find(&pat)? + pat.len();
    let bytes = inner.as_bytes();
    let mut i = p;
    while i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    let start = i;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'-' | b'+'))
    {
        i += 1;
    }
    if i == start {
        return None;
    }
    Some((span.0 + start, span.0 + i))
}

/// Byte range of the content between the quotes of "key":"...".
fn string_value_span(text: &str, key: &str) -> Option<(usize, usize)> {
    let pat = format!("\"{key}\":\"");
    let start = text.find(&pat)? + pat.len();
    let bytes = text.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Some((start, i)),
            _ => i += 1,
        }
    }
    None
}

/// Byte range of a value inside "playerData":{ ... } for one axis.
fn position_span(text: &str, axis: &str) -> Option<(usize, usize)> {
    let span = object_span(text, "playerData")?;
    bare_value_span(text, span, axis)
}

fn read_bool(text: &str, key: &str) -> Option<bool> {
    let (s, e) = bare_value_span(text, (0, text.len()), key)?;
    match &text[s..e] {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Finds the first "coin": value in the text. Returns the byte range of the
/// value (including a leading minus sign) and the value as a string.
fn find_coin(text: &str) -> Option<(usize, usize, String)> {
    const KEY: &str = "\"coin\":";
    let key_pos = text.find(KEY)?;
    let bytes = text.as_bytes();
    let mut i = key_pos + KEY.len();
    while i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    let start = i;
    if i < bytes.len() && bytes[i] == b'-' {
        i += 1;
    }
    let digits_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == digits_start {
        return None;
    }
    Some((start, i, text[start..i].to_string()))
}

/// Keeps digits, and a minus sign only at the very start.
fn clean_coin_input(raw: &str) -> String {
    let negative = raw.starts_with('-');
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if negative {
        format!("-{digits}")
    } else {
        digits
    }
}

/// Keeps only characters that can appear in a number. Partial input like "-"
/// or "1e" is allowed while typing; it is only written once it parses.
fn clean_number_input(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))
        .collect()
}

/// Reads the escaped contents of a JSON string into plain text.
fn json_unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('/') => out.push('/'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(ch) => out.push(ch),
                    None => {
                        out.push_str("\\u");
                        out.push_str(&hex);
                    }
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Escapes plain text so it can go inside a JSON string.
fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out
}

/// XORs each character's code point with the key. Applying it twice gives back
/// the original text, so this is used for both decoding and encoding.
fn xor_chars(text: &str, key: &[u8]) -> String {
    if key.is_empty() {
        return text.to_string();
    }
    let key_len = key.len();
    text.chars()
        .enumerate()
        .map(|(i, c)| {
            let code = (c as u32) ^ (key[i % key_len] as u32);
            char::from_u32(code).unwrap_or('\u{FFFD}')
        })
        .collect()
}

/// Turns text back into file bytes, using the same encoding the file was read with.
fn encode_for_disk(text: &str, raw: bool, bom: bool) -> Result<Vec<u8>, String> {
    if raw {
        text.chars()
            .map(|c| {
                let v = c as u32;
                if v <= 255 {
                    Ok(v as u8)
                } else {
                    Err(format!("character {c} does not fit in a raw byte"))
                }
            })
            .collect()
    } else {
        let mut out = Vec::with_capacity(text.len() + 3);
        if bom {
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        }
        out.extend_from_slice(text.as_bytes());
        Ok(out)
    }
}

/// A round toggle switch. Returns the response so the caller can handle clicks.
fn switch(ui: &mut egui::Ui, id: Id, on: bool, accent: Color32, border: Color32) -> egui::Response {
    let size = Vec2::new(40.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let t = ui.ctx().animate_bool_with_time(id, on, 0.16);
    let track = mix_color(ZINC_800, accent, t);
    let outline = mix_color(border, accent, t);
    let knob_r = rect.height() / 2.0 - 3.0;
    let cx = lerp(rect.left() + 3.0 + knob_r, rect.right() - 3.0 - knob_r, t);
    let painter = ui.painter();
    painter.rect(
        rect,
        Rounding::same(rect.height() / 2.0),
        track,
        Stroke::new(1.0, outline),
    );
    painter.circle_filled(Pos2::new(cx, rect.center().y), knob_r, ZINC_100);
    resp
}

// ---------- app state ----------

struct XorDecoderApp {
    top_text: String,
    bottom_text: String,
    key_size_input: String,
    hexa_input: String,
    binary_input: String,
    deca_input: String,

    active_key_bytes: Vec<u8>,
    raw_key_bytes: Vec<u8>,
    manual_key_size: Option<usize>,
    is_swapped: bool,
    copied_until: Option<Instant>,
    status: String,

    // Opened file
    opened_name: Option<String>,
    opened_path: Option<PathBuf>,
    opened_raw: bool,
    opened_bom: bool,
    original_encoded: Option<String>,

    // Modding
    coin_input: String,
    pos_inputs: [String; 3],
    room_name_input: String,

    // Settings & Theme
    settings: ThemeSettings,
    last_saved_settings: ThemeSettings,
    settings_open: bool,
    confirm_reset_open: bool,

    // Sounds
    sounds: SoundPlayer,

    // Focus tracking for Ctrl+F
    last_focused_field: FieldId,

    // Floating Find Bar state
    find_open: bool,
    find_target: FieldId,
    find_query: String,
    match_case: bool,
    search_matches: Vec<(usize, usize)>,
    current_match_idx: Option<usize>,
    find_bar_pos: Option<Pos2>,
    find_bar_size: Vec2,
    request_find_focus: bool,
}

impl XorDecoderApp {
    fn new() -> Self {
        let settings = load_settings();
        Self {
            top_text: String::new(),
            bottom_text: String::new(),
            key_size_input: String::new(),
            hexa_input: String::new(),
            binary_input: String::new(),
            deca_input: String::new(),
            active_key_bytes: Vec::new(),
            raw_key_bytes: Vec::new(),
            manual_key_size: None,
            is_swapped: false,
            copied_until: None,
            status: String::new(),
            opened_name: None,
            opened_path: None,
            opened_raw: false,
            opened_bom: false,
            original_encoded: None,
            coin_input: String::new(),
            pos_inputs: [String::new(), String::new(), String::new()],
            room_name_input: String::new(),
            last_saved_settings: settings.clone(),
            settings,
            settings_open: false,
            confirm_reset_open: false,
            sounds: SoundPlayer::new(),
            last_focused_field: FieldId::TopText,
            find_open: false,
            find_target: FieldId::TopText,
            find_query: String::new(),
            match_case: false,
            search_matches: Vec::new(),
            current_match_idx: None,
            find_bar_pos: None,
            find_bar_size: Vec2::new(400.0, 44.0),
            request_find_focus: false,
        }
    }
}

// Scores how much a decoded string looks like JSON.
fn json_score(text: &str) -> i64 {
    let mut score: i64 = 0;
    for c in text.chars() {
        let code = c as u32;
        match c {
            '{' | '}' | '[' | ']' => score += 3,
            ':' | '"' | ',' => score += 2,
            '\n' | '\r' | '\t' => {}
            _ if code < 32 || code > 126 => score -= 4,
            _ => {}
        }
    }
    for needle in ["value", "true", "false", "null"] {
        score += 25 * text.matches(needle).count() as i64;
    }
    if text.trim_start().starts_with('{') {
        score += 30;
    }
    score
}

// Tries every single-byte key from 00 to FF and returns the key whose
// output scores highest, if it looks like JSON at all.
fn find_json_key(text: &str) -> Option<(u8, i64)> {
    if text.is_empty() {
        return None;
    }
    let sample: Vec<char> = text.chars().take(8192).collect();
    let mut best: Option<(u8, i64)> = None;

    for key in 0u8..=255 {
        let candidate: String = sample
            .iter()
            .map(|&c| char::from_u32((c as u32) ^ (key as u32)).unwrap_or('\u{FFFD}'))
            .collect();
        let score = json_score(&candidate);
        match best {
            Some((_, best_score)) if best_score >= score => {}
            _ => best = Some((key, score)),
        }
    }

    best.filter(|&(_, score)| score >= 40)
}

fn column_label(ui: &mut egui::Ui, text: &str, width: f32) {
    ui.add_sized(
        [width, 16.0],
        egui::Label::new(
            RichText::new(text)
                .font(FontId::new(11.0, FontFamily::Monospace))
                .color(ZINC_400),
        ),
    );
}

impl XorDecoderApp {
    fn parse_hexa(raw: &str) -> Vec<u8> {
        // Drop an optional 0x / 0X prefix from each token, then keep only hex digits.
        let cleaned: String = raw
            .split(|c: char| c.is_whitespace() || c == ',')
            .map(|tok| {
                tok.strip_prefix("0x")
                    .or_else(|| tok.strip_prefix("0X"))
                    .unwrap_or(tok)
            })
            .flat_map(|tok| tok.chars())
            .filter(|c| c.is_ascii_hexdigit())
            .collect();
        if cleaned.is_empty() {
            return Vec::new();
        }
        let chars: Vec<char> = cleaned.chars().collect();
        let mut bytes = Vec::with_capacity((chars.len() + 1) / 2);
        let mut i = 0;
        while i < chars.len() {
            let chunk = if i + 1 < chars.len() {
                format!("{}{}", chars[i], chars[i + 1])
            } else {
                format!("{}0", chars[i])
            };
            if let Ok(b) = u8::from_str_radix(&chunk, 16) {
                bytes.push(b);
            }
            i += 2;
        }
        bytes
    }

    fn parse_binary(raw: &str) -> Vec<u8> {
        let tokens: Vec<&str> = raw
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .collect();
        if tokens.is_empty() {
            return Vec::new();
        }

        if tokens.len() > 1 {
            let mut bytes = Vec::new();
            for token in tokens {
                let bits: String = token.chars().filter(|&c| c == '0' || c == '1').take(8).collect();
                if !bits.is_empty() {
                    if let Ok(b) = u8::from_str_radix(&bits, 2) {
                        bytes.push(b);
                    }
                }
            }
            return bytes;
        }

        let bits: String = tokens[0].chars().filter(|&c| c == '0' || c == '1').collect();
        if bits.is_empty() {
            return Vec::new();
        }
        let chars: Vec<char> = bits.chars().collect();
        let mut bytes = Vec::new();
        let mut i = 0;
        while i < chars.len() {
            let mut chunk: String = chars[i..chars.len().min(i + 8)].iter().collect();
            while chunk.len() < 8 {
                chunk.push('0');
            }
            if let Ok(b) = u8::from_str_radix(&chunk, 2) {
                bytes.push(b);
            }
            i += 8;
        }
        bytes
    }

    fn parse_deca(raw: &str) -> Vec<u8> {
        let tokens: Vec<&str> = raw
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .collect();
        if tokens.is_empty() {
            return Vec::new();
        }

        let mut bytes = Vec::new();
        for token in tokens {
            let digits: String = token.chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() {
                continue;
            }
            if let Ok(num) = digits.parse::<u128>() {
                if num <= 255 {
                    bytes.push(num as u8);
                } else {
                    let mut n = num;
                    let mut be = Vec::new();
                    while n > 0 {
                        be.push((n & 0xff) as u8);
                        n >>= 8;
                    }
                    be.reverse();
                    bytes.extend(be);
                }
            }
        }
        bytes
    }

    fn apply_key_size(&self, mut bytes: Vec<u8>) -> Vec<u8> {
        let Some(size) = self.manual_key_size else {
            return bytes;
        };
        if size == 0 {
            return bytes;
        }
        if bytes.is_empty() {
            return vec![0; size];
        }
        if bytes.len() >= size {
            bytes.truncate(size);
            bytes
        } else {
            bytes.resize(size, 0);
            bytes
        }
    }

    fn format_hexa(bytes: &[u8]) -> String {
        bytes
            .iter()
            .map(|b| format!("{:02X}", b))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn format_binary(bytes: &[u8]) -> String {
        bytes
            .iter()
            .map(|b| format!("{:08b}", b))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn format_deca(bytes: &[u8]) -> String {
        bytes
            .iter()
            .map(|b| b.to_string())
            .collect::<Vec<_>>()
            .join(" ")
    }

    // Recomputes the active key from the raw key and the key size override.
    // Does not touch any text field.
    fn refresh_key(&mut self) {
        self.active_key_bytes = self.apply_key_size(self.raw_key_bytes.clone());
        self.compute_xor();
    }

    // Called only when the user edits hexa, binary, or deca.
    // Parses just that field and updates the key. Other fields are left as typed.
    fn update_key_from(&mut self, source: FieldId) {
        self.raw_key_bytes = match source {
            FieldId::Hexa => Self::parse_hexa(&self.hexa_input),
            FieldId::Binary => Self::parse_binary(&self.binary_input),
            FieldId::Deca => Self::parse_deca(&self.deca_input),
            _ => return,
        };
        self.refresh_key();
    }

    // Sets the key from raw bytes and fills all three key fields with it.
    fn apply_key_bytes(&mut self, bytes: Vec<u8>) {
        self.hexa_input = Self::format_hexa(&bytes);
        self.binary_input = Self::format_binary(&bytes);
        self.deca_input = Self::format_deca(&bytes);
        self.raw_key_bytes = bytes;
        self.refresh_key();
    }

    // Runs the auto find: tries all 256 single-byte keys on the original text,
    // picks the most JSON-like result, and fills the key fields with it.
    fn run_auto_find(&mut self) {
        if self.top_text.trim().is_empty() {
            self.status = "paste text first".to_string();
            return;
        }

        match find_json_key(&self.top_text) {
            Some((key, score)) => {
                self.apply_key_bytes(vec![key]);
                self.status = format!("key {:02X} (score {})", key, score);
            }
            None => {
                self.status = "no json-like key found".to_string();
            }
        }
    }

    // The text that holds the decoded (readable) version.
    fn plain_text(&self) -> &str {
        if self.is_swapped {
            &self.top_text
        } else {
            &self.bottom_text
        }
    }

    // The text that holds the encoded version, the one that goes to disk.
    fn encoded_text(&self) -> &str {
        if self.is_swapped {
            &self.bottom_text
        } else {
            &self.top_text
        }
    }

    // Sets the decoded text and re-encodes it into the other box.
    fn set_plain(&mut self, plain: String) {
        let other = xor_chars(&plain, &self.active_key_bytes);
        if self.is_swapped {
            self.top_text = plain;
            self.bottom_text = other;
        } else {
            self.bottom_text = plain;
            self.top_text = other;
        }
    }

    // Sets the encoded text and decodes it into the other box.
    fn set_encoded(&mut self, encoded: String) {
        let other = xor_chars(&encoded, &self.active_key_bytes);
        if self.is_swapped {
            self.bottom_text = encoded;
            self.top_text = other;
        } else {
            self.top_text = encoded;
            self.bottom_text = other;
        }
    }

    // XORs the input with the active key, the same way a charCode-based XOR tool does.
    fn compute_xor(&mut self) {
        if self.top_text.is_empty() {
            self.bottom_text.clear();
            return;
        }
        self.bottom_text = xor_chars(&self.top_text, &self.active_key_bytes);
    }

    // ---------- modding ----------

    /// Replaces one value in the decoded text. The locator is run on the current
    /// text every time, so positions stay correct after earlier edits in the same frame.
    /// Returns true if the value was found and replaced.
    fn replace_with(&mut self, locate: impl Fn(&str) -> Option<(usize, usize)>, new: &str) -> bool {
        let mut plain = self.plain_text().to_string();
        let Some((s, e)) = locate(&plain) else {
            return false;
        };
        if e > plain.len() || !plain.is_char_boundary(s) || !plain.is_char_boundary(e) {
            return false;
        }
        plain.replace_range(s..e, new);
        self.set_plain(plain);
        if self.find_open {
            self.update_search_matches(true);
        }
        true
    }

    fn save_modded(&mut self) {
        if self.encoded_text().is_empty() {
            self.status = "nothing to save yet".to_string();
            return;
        }

        let mut dialog = rfd::FileDialog::new();
        if let Some(path) = &self.opened_path {
            if let Some(dir) = path.parent() {
                dialog = dialog.set_directory(dir);
            }
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "save".to_string());
            let suggested = match path.extension() {
                Some(ext) => format!("{stem}_modded.{}", ext.to_string_lossy()),
                None => format!("{stem}_modded"),
            };
            dialog = dialog.set_file_name(&suggested);
        } else {
            dialog = dialog.set_file_name("modded.txt");
        }

        let Some(target) = dialog.save_file() else {
            return;
        };

        let bytes = match encode_for_disk(self.encoded_text(), self.opened_raw, self.opened_bom) {
            Ok(b) => b,
            Err(msg) => {
                self.status = format!("could not save: {msg}");
                return;
            }
        };

        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        self.status = match fs::write(&target, bytes) {
            Ok(()) => format!("saved {name}"),
            Err(e) => format!("could not save {name}: {e}"),
        };
    }

    fn revert_to_original(&mut self) {
        if let Some(original) = self.original_encoded.clone() {
            self.set_encoded(original);
            self.status = "reverted to the original file".to_string();
            if self.find_open {
                self.update_search_matches(true);
            }
        }
    }

    // ---------- file opening ----------

    /// The default hex key for a file's extension, if one is set in settings.
    fn key_for_path(&self, path: &Path) -> Option<String> {
        let ext = path.extension()?.to_str()?.to_lowercase();
        self.settings
            .file_keys
            .iter()
            .find(|fk| {
                fk.ext.trim().trim_start_matches('.').to_lowercase() == ext
                    && !fk.hex.trim().is_empty()
            })
            .map(|fk| fk.hex.clone())
    }

    /// Opens a file and decodes it as text, the same way Notepad does:
    /// a UTF-8 byte-order mark is skipped, and the rest is read as UTF-8.
    /// If the bytes are not valid UTF-8, each byte becomes one character.
    /// If the extension has a default key in settings, that key is filled in.
    fn open_file(&mut self, path: PathBuf) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());

        match fs::read(&path) {
            Ok(bytes) => {
                let size = bytes.len();
                let bom = bytes.starts_with(&[0xEF, 0xBB, 0xBF]);

                let body: &[u8] = if bom { &bytes[3..] } else { &bytes[..] };

                let (text, encoding, raw) = match std::str::from_utf8(body) {
                    Ok(s) => (s.to_string(), "UTF-8", false),
                    Err(_) => (
                        body.iter().map(|&b| b as char).collect::<String>(),
                        "raw bytes",
                        true,
                    ),
                };

                let chars = text.chars().count();
                let head = text
                    .chars()
                    .take(8)
                    .map(|c| format!("{:X}", c as u32))
                    .collect::<Vec<_>>()
                    .join(" ");

                self.top_text = text.clone();
                self.original_encoded = Some(text);
                self.opened_path = Some(path.clone());
                self.opened_raw = raw;
                self.opened_bom = bom;
                self.is_swapped = false;
                self.opened_name = Some(name.clone());

                let key_msg = match self.key_for_path(&path) {
                    Some(hex) => {
                        let raw_key = Self::parse_hexa(&hex);
                        if raw_key.is_empty() {
                            self.apply_key_bytes(Vec::new());
                            "default key not valid".to_string()
                        } else {
                            let shown = Self::format_hexa(&raw_key);
                            self.apply_key_bytes(raw_key);
                            format!("key {shown} from file type")
                        }
                    }
                    None => {
                        self.refresh_key();
                        "no default key for this type".to_string()
                    }
                };

                self.status = format!(
                    "{name}: {size} bytes as {encoding}, {chars} chars, starts {head}, {key_msg}"
                );

                if self.find_open {
                    self.update_search_matches(false);
                }
            }
            Err(e) => {
                self.status = format!("could not open {name}: {e}");
            }
        }
    }

    fn pick_and_open(&mut self) {
        if let Some(path) = rfd::FileDialog::new().pick_file() {
            self.open_file(path);
        }
    }

    fn update_search_matches(&mut self, preserve_index: bool) {
        self.search_matches.clear();
        if !preserve_index {
            self.current_match_idx = None;
        }

        if self.find_query.is_empty() {
            self.current_match_idx = None;
            return;
        }

        let haystack = self.field_text(self.find_target);
        if haystack.is_empty() {
            self.current_match_idx = None;
            return;
        }

        let query = self.find_query.clone();

        if self.match_case {
            let mut pos = 0;
            while let Some(idx) = haystack[pos..].find(&query) {
                let start_byte = pos + idx;
                let end_byte = start_byte + query.len();
                let start_char = haystack[..start_byte].chars().count();
                let end_char = haystack[..end_byte].chars().count();
                self.search_matches.push((start_char, end_char));
                pos = end_byte.max(start_byte + 1);
            }
        } else {
            let hay_chars: Vec<char> = haystack.chars().collect();
            let needle_chars: Vec<char> = query.to_lowercase().chars().collect();
            if !needle_chars.is_empty() && hay_chars.len() >= needle_chars.len() {
                let hay_lower: Vec<char> = hay_chars.iter().flat_map(|c| c.to_lowercase()).collect();
                if hay_lower.len() >= needle_chars.len() {
                    let mut i = 0;
                    while i <= hay_lower.len() - needle_chars.len() {
                        if hay_lower[i..i + needle_chars.len()] == needle_chars[..] {
                            self.search_matches.push((i, i + needle_chars.len()));
                            i += needle_chars.len().max(1);
                        } else {
                            i += 1;
                        }
                    }
                }
            }
        }

        if self.search_matches.is_empty() {
            self.current_match_idx = None;
        } else {
            let idx = self.current_match_idx.unwrap_or(0);
            self.current_match_idx = Some(idx.min(self.search_matches.len() - 1));
        }
    }

    fn field_text(&self, field: FieldId) -> String {
        match field {
            FieldId::TopText => self.top_text.clone(),
            FieldId::BottomText => self.bottom_text.clone(),
            FieldId::KeySize => self.key_size_input.clone(),
            FieldId::Hexa => self.hexa_input.clone(),
            FieldId::Binary => self.binary_input.clone(),
            FieldId::Deca => self.deca_input.clone(),
        }
    }

    fn step_match(&mut self, delta: isize) {
        if self.search_matches.is_empty() {
            return;
        }
        let len = self.search_matches.len() as isize;
        let cur = self.current_match_idx.unwrap_or(0) as isize;
        let next = ((cur + delta) % len + len) % len;
        self.current_match_idx = Some(next as usize);
    }

    fn accent_highlight(&self) -> Color32 {
        let c = self.settings.accent_color;
        Color32::from_rgba_premultiplied(c.r(), c.g(), c.b(), 85)
    }

    fn build_highlighted_layout(
        text: &str,
        base_color: Color32,
        font_id: FontId,
        wrap_width: f32,
        highlight_active: bool,
        matches: &[(usize, usize)],
        current_match_idx: Option<usize>,
        accent_bg: Color32,
    ) -> LayoutJob {
        let mut job = LayoutJob::default();
        job.wrap.max_width = wrap_width;

        let normal_fmt = TextFormat {
            font_id: font_id.clone(),
            color: base_color,
            ..Default::default()
        };

        if !highlight_active || matches.is_empty() {
            job.append(text, 0.0, normal_fmt);
            return job;
        }

        let chars: Vec<char> = text.chars().collect();
        let mut last_char = 0;

        for (idx, &(start, end)) in matches.iter().enumerate() {
            let s = start.min(chars.len());
            let e = end.min(chars.len());
            if s > last_char {
                let slice: String = chars[last_char..s].iter().collect();
                job.append(&slice, 0.0, normal_fmt.clone());
            }
            if e > s {
                let slice: String = chars[s..e].iter().collect();
                let is_cur = current_match_idx == Some(idx);
                let bg = if is_cur { AMBER_HIGHLIGHT } else { accent_bg };
                job.append(
                    &slice,
                    0.0,
                    TextFormat {
                        font_id: font_id.clone(),
                        color: base_color,
                        background: bg,
                        ..Default::default()
                    },
                );
            }
            last_char = e;
        }

        if last_char < chars.len() {
            let tail: String = chars[last_char..].iter().collect();
            job.append(&tail, 0.0, normal_fmt);
        }

        job
    }

    // ---------- sound and button feedback ----------

    fn sound(&self, kind: Sound) {
        if self.settings.sounds_on {
            self.sounds.play(kind);
        }
    }

    // Plays a hover pop when the pointer enters a button, and a click pop on click.
    fn button_feedback(&self, ctx: &egui::Context, resp: &egui::Response) {
        let id = resp.id.with("hover_prev");
        let was_hovered = ctx.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
        let now_hovered = resp.hovered();
        if now_hovered != was_hovered {
            ctx.data_mut(|d| d.insert_temp(id, now_hovered));
            if now_hovered {
                self.sound(Sound::Hover);
            }
        }
        if resp.clicked() {
            self.sound(Sound::Click);
        }
    }

    fn set_settings_open(&mut self, open: bool) {
        if self.settings_open != open {
            self.settings_open = open;
            self.sound(if open { Sound::Open } else { Sound::Close });
        }
    }

    fn set_confirm_open(&mut self, open: bool) {
        if self.confirm_reset_open != open {
            self.confirm_reset_open = open;
            self.sound(if open { Sound::Open } else { Sound::Close });
        }
    }

    fn render_styled_input(
        &mut self,
        ui: &mut egui::Ui,
        field: FieldId,
        placeholder: &str,
        width: f32,
        height: f32,
    ) -> egui::Response {
        let id = Id::new(field);
        let has_focus = ui.memory(|m| m.has_focus(id));
        if has_focus {
            self.last_focused_field = field;
        }

        let border_color = if has_focus {
            self.settings.accent_color
        } else {
            self.settings.border_color
        };

        let frame_resp = Frame::default()
            .fill(self.settings.surface_bg)
            .stroke(Stroke::new(self.settings.border_width, border_color))
            .rounding(Rounding::same(self.settings.corner_radius))
            .inner_margin(Margin::symmetric(10.0, 8.0))
            .show(ui, |ui| {
                ui.set_width((width - 20.0).max(10.0));
                ui.set_height((height - 16.0).max(16.0));

                let buf = match field {
                    FieldId::KeySize => &mut self.key_size_input,
                    FieldId::Hexa => &mut self.hexa_input,
                    FieldId::Binary => &mut self.binary_input,
                    FieldId::Deca => &mut self.deca_input,
                    _ => unreachable!(),
                };

                let te = TextEdit::singleline(buf)
                    .id(id)
                    .frame(false)
                    .font(FontId::new(13.0, FontFamily::Monospace))
                    .text_color(ZINC_100)
                    .hint_text(RichText::new(placeholder).color(ZINC_500))
                    .desired_width(f32::INFINITY);

                ui.add(te)
            });

        frame_resp.inner
    }

    /// One on/off row: a label on the left and a switch on the right.
    /// `value` is None when the key isn't in the save, which shows "n/a".
    fn switch_row(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        label: &str,
        key: &'static str,
        value: Option<bool>,
    ) {
        let accent = self.settings.accent_color;
        let border_col = self.settings.border_color;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(label)
                    .font(FontId::new(12.0, FontFamily::Monospace))
                    .color(ZINC_200),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match value {
                None => {
                    ui.label(
                        RichText::new("n/a")
                            .font(FontId::new(11.0, FontFamily::Monospace))
                            .color(ZINC_500),
                    );
                }
                Some(on) => {
                    let resp = switch(ui, Id::new(("switch", key)), on, accent, border_col);
                    self.button_feedback(ctx, &resp);
                    if resp.clicked() {
                        let new = if on { "false" } else { "true" };
                        if self.replace_with(|t: &str| bare_value_span(t, (0, t.len()), key), new) {
                            self.status = format!("{key} set to {new}");
                        }
                    }
                }
            });
        });
        ui.add_space(6.0);
    }

    // The modding panel on the left. Shows the coin field when "coin": is found,
    // and the extra controls when "sandbox": is found (the modded save).
    fn render_modding_panel(&mut self, ctx: &egui::Context) {
        let accent = self.settings.accent_color;
        let main_bg = self.settings.main_bg;
        let surface_bg = self.settings.surface_bg;
        let border_col = self.settings.border_color;
        let stroke_w = self.settings.border_width;
        let radius = self.settings.corner_radius;

        // One copy of the decoded text for this frame. Edits go through replace_with,
        // which looks positions up again, so this copy is only used for display.
        let plain = self.plain_text().to_string();
        let is_modded = plain.contains("\"sandbox\":");
        let coin = find_coin(&plain);
        let pos_vals: [Option<String>; 3] = AXES
            .map(|axis| position_span(&plain, axis).map(|(s, e)| plain[s..e].to_string()));
        let room_raw =
            string_value_span(&plain, "roomName").map(|(s, e)| json_unescape(&plain[s..e]));
        let hardcore = read_bool(&plain, "hardcore");
        let gravity = read_bool(&plain, "gravity");
        let autosave = read_bool(&plain, "autosaveEnabled");

        let file_label = match &self.opened_name {
            Some(name) => format!("file: {name}"),
            None => "no file opened".to_string(),
        };

        egui::SidePanel::left("modding_panel")
            .resizable(false)
            .exact_width(MODDING_W)
            .frame(Frame::default().fill(main_bg).inner_margin(Margin::same(16.0)))
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("modding")
                                .font(FontId::new(13.5, FontFamily::Monospace))
                                .color(ZINC_100),
                        );
                        ui.label(
                            RichText::new("edit the decoded text, then save")
                                .font(FontId::new(10.5, FontFamily::Monospace))
                                .color(ZINC_500),
                        );
                        ui.add_space(14.0);

                        // ----- coins -----
                        ui.label(
                            RichText::new("coins")
                                .font(FontId::new(11.0, FontFamily::Monospace))
                                .color(accent),
                        );
                        ui.add_space(4.0);

                        match &coin {
                            None => {
                                ui.label(
                                    RichText::new("no \"coin\" value in the decoded text")
                                        .font(FontId::new(11.0, FontFamily::Monospace))
                                        .color(ZINC_500),
                                );
                            }
                            Some((_, _, value)) => {
                                let resp = Frame::default()
                                    .fill(surface_bg)
                                    .stroke(Stroke::new(stroke_w, border_col))
                                    .rounding(Rounding::same(radius))
                                    .inner_margin(Margin::symmetric(10.0, 8.0))
                                    .show(ui, |ui| {
                                        ui.add(
                                            TextEdit::singleline(&mut self.coin_input)
                                                .frame(false)
                                                .font(FontId::new(14.0, FontFamily::Monospace))
                                                .text_color(ZINC_100)
                                                .hint_text(RichText::new("coins").color(ZINC_500))
                                                .desired_width(f32::INFINITY),
                                        )
                                    })
                                    .inner;

                                if resp.changed() {
                                    let cleaned = clean_coin_input(&self.coin_input);
                                    self.coin_input = cleaned.clone();
                                    if cleaned.chars().any(|c| c.is_ascii_digit()) {
                                        if self.replace_with(
                                            |t: &str| find_coin(t).map(|(s, e, _)| (s, e)),
                                            &cleaned,
                                        ) {
                                            self.status = format!("coins set to {cleaned}");
                                        }
                                    }
                                } else if !resp.has_focus() {
                                    // Show the real value when the field isn't being edited.
                                    self.coin_input = value.clone();
                                }
                            }
                        }

                        // ----- modded-only controls -----
                        if is_modded {
                            ui.add_space(14.0);
                            ui.separator();
                            ui.add_space(10.0);

                            // player position: three fields that together are one button wide
                            ui.label(
                                RichText::new("player position")
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(accent),
                            );
                            ui.add_space(4.0);

                            let total = ui.available_width();
                            let gap = 4.0;
                            let fw = ((total - gap * 2.0) / 3.0).max(40.0);

                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                for (i, axis) in AXES.iter().enumerate() {
                                    let axis: &'static str = *axis;
                                    let id = Id::new(("pos_axis", i));
                                    let focused = ui.memory(|m| m.has_focus(id));
                                    if !focused {
                                        self.pos_inputs[i] = pos_vals[i].clone().unwrap_or_default();
                                    }
                                    let resp = Frame::default()
                                        .fill(surface_bg)
                                        .stroke(Stroke::new(stroke_w, border_col))
                                        .rounding(Rounding::same(radius))
                                        .inner_margin(Margin::symmetric(6.0, 4.0))
                                        .show(ui, |ui| {
                                            ui.set_width(fw - 12.0);
                                            ui.add(
                                                TextEdit::singleline(&mut self.pos_inputs[i])
                                                    .id(id)
                                                    .frame(false)
                                                    .font(FontId::new(12.5, FontFamily::Monospace))
                                                    .text_color(ZINC_100)
                                                    .desired_width(f32::INFINITY),
                                            )
                                        })
                                        .inner;

                                    if resp.changed() {
                                        let cleaned = clean_number_input(&self.pos_inputs[i]);
                                        self.pos_inputs[i] = cleaned.clone();
                                        if cleaned.parse::<f64>().is_ok() {
                                            if self.replace_with(
                                                move |t: &str| position_span(t, axis),
                                                &cleaned,
                                            ) {
                                                self.status =
                                                    format!("player {axis} set to {cleaned}");
                                            }
                                        }
                                    }
                                }
                            });

                            ui.add_space(14.0);

                            // room name
                            ui.label(
                                RichText::new("room name")
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(accent),
                            );
                            ui.add_space(4.0);

                            let room_id = Id::new("room_name_field");
                            let room_focused = ui.memory(|m| m.has_focus(room_id));
                            if !room_focused {
                                self.room_name_input = room_raw.clone().unwrap_or_default();
                            }
                            let room_resp = Frame::default()
                                .fill(surface_bg)
                                .stroke(Stroke::new(stroke_w, border_col))
                                .rounding(Rounding::same(radius))
                                .inner_margin(Margin::symmetric(10.0, 8.0))
                                .show(ui, |ui| {
                                    ui.add(
                                        TextEdit::singleline(&mut self.room_name_input)
                                            .id(room_id)
                                            .frame(false)
                                            .font(FontId::new(13.0, FontFamily::Monospace))
                                            .text_color(ZINC_100)
                                            .desired_width(f32::INFINITY),
                                    )
                                })
                                .inner;

                            if room_resp.changed() && room_raw.is_some() {
                                let escaped = json_escape(&self.room_name_input);
                                if self.replace_with(
                                    |t: &str| string_value_span(t, "roomName"),
                                    &escaped,
                                ) {
                                    self.status = "room name updated".to_string();
                                }
                            }

                            ui.add_space(14.0);

                            // switches
                            self.switch_row(ui, ctx, "hardcore", "hardcore", hardcore);
                            let grav_label = match gravity {
                                Some(true) => "gravity: earth",
                                Some(false) => "gravity: space",
                                None => "gravity",
                            };
                            self.switch_row(ui, ctx, grav_label, "gravity", gravity);
                            self.switch_row(ui, ctx, "autosave", "autosaveEnabled", autosave);
                        }

                        ui.add_space(18.0);
                        ui.separator();
                        ui.add_space(10.0);

                        // ----- file -----
                        ui.label(
                            RichText::new(file_label)
                                .font(FontId::new(10.5, FontFamily::Monospace))
                                .color(ZINC_400),
                        );
                        ui.add_space(8.0);

                        let save_resp = ui.add(
                            egui::Button::new(
                                RichText::new("save modded file")
                                    .font(FontId::new(12.5, FontFamily::Monospace))
                                    .color(ZINC_950),
                            )
                            .fill(accent)
                            .stroke(Stroke::new(stroke_w, accent))
                            .rounding(Rounding::same(radius))
                            .min_size(Vec2::new(ui.available_width(), 32.0)),
                        );
                        self.button_feedback(ctx, &save_resp);
                        if save_resp.clicked() {
                            self.save_modded();
                        }

                        ui.add_space(6.0);

                        let can_revert = self.original_encoded.is_some();
                        let revert_resp = ui.add_enabled(
                            can_revert,
                            egui::Button::new(
                                RichText::new("revert to original")
                                    .font(FontId::new(12.5, FontFamily::Monospace))
                                    .color(ZINC_200),
                            )
                            .fill(ZINC_800)
                            .stroke(Stroke::new(stroke_w, border_col))
                            .rounding(Rounding::same(radius))
                            .min_size(Vec2::new(ui.available_width(), 32.0)),
                        );
                        self.button_feedback(ctx, &revert_resp);
                        if revert_resp.clicked() {
                            self.revert_to_original();
                        }
                    });
            });
    }

    // The settings panel. It opens from a dot, which becomes a line, which
    // stretches sideways and then opens up to the full panel.
    fn render_settings_panel(&mut self, ctx: &egui::Context) {
        let t = ctx.animate_bool_with_time(Id::new("settings_anim"), self.settings_open, REVEAL_SECS);
        if t <= 0.001 {
            return;
        }

        let screen = ctx.screen_rect();
        let height = SETTINGS_H.min((screen.height() - 80.0).max(160.0));
        let full = Rect::from_min_size(
            Pos2::new(screen.right() - 24.0 - SETTINGS_W, 64.0),
            Vec2::new(SETTINGS_W, height),
        );
        let reveal = reveal_rect(t, full);

        let accent = self.settings.accent_color;
        let surface_bg = self.settings.surface_bg;
        let border_col = self.settings.border_color;
        let stroke_w = self.settings.border_width;
        let radius = self.settings.corner_radius;
        let interactive = self.settings_open && !self.confirm_reset_open && t >= 0.999;

        egui::Area::new(Id::new("settings_area"))
            .order(Order::Foreground)
            .fixed_pos(full.min)
            .interactable(interactive)
            .show(ctx, |ui| {
                ui.set_min_size(full.size());
                ui.set_max_size(full.size());
                ui.set_clip_rect(reveal);

                paint_reveal(ui.painter(), reveal, t, accent, surface_bg, stroke_w, radius + 4.0);

                Frame::default()
                    .inner_margin(Margin::same(14.0))
                    .show(ui, |ui| {
                        ScrollArea::vertical()
                            .max_height(full.height() - 28.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 8.0;

                                // header
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("⚙ settings")
                                            .font(FontId::new(13.5, FontFamily::Monospace))
                                            .color(ZINC_100),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let close = ui.add(
                                                egui::Button::new(
                                                    RichText::new("×")
                                                        .font(FontId::new(13.0, FontFamily::Monospace))
                                                        .color(ZINC_400),
                                                )
                                                .fill(ZINC_800)
                                                .stroke(Stroke::new(1.0_f32, border_col))
                                                .rounding(Rounding::same(6.0)),
                                            );
                                            self.button_feedback(ctx, &close);
                                            if close.clicked() {
                                                self.set_settings_open(false);
                                            }
                                        },
                                    );
                                });

                                // --- colors ---
                                ui.label(
                                    RichText::new("colors")
                                        .font(FontId::new(11.0, FontFamily::Monospace))
                                        .color(self.settings.accent_color),
                                );

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("main bg")
                                            .font(FontId::new(12.0, FontFamily::Monospace))
                                            .color(ZINC_200),
                                    );
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.color_edit_button_srgba(&mut self.settings.main_bg);
                                    });
                                });

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("surface")
                                            .font(FontId::new(12.0, FontFamily::Monospace))
                                            .color(ZINC_200),
                                    );
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.color_edit_button_srgba(&mut self.settings.surface_bg);
                                    });
                                });

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("border")
                                            .font(FontId::new(12.0, FontFamily::Monospace))
                                            .color(ZINC_200),
                                    );
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.color_edit_button_srgba(&mut self.settings.border_color);
                                    });
                                });

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("accent")
                                            .font(FontId::new(12.0, FontFamily::Monospace))
                                            .color(ZINC_200),
                                    );
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.color_edit_button_srgba(&mut self.settings.accent_color);
                                    });
                                });

                                // Accent presets
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let presets: [(&str, Color32); 5] = [
                                        ("emerald", Color32::from_rgb(16, 185, 129)),
                                        ("sky", Color32::from_rgb(14, 165, 233)),
                                        ("violet", Color32::from_rgb(139, 92, 246)),
                                        ("rose", Color32::from_rgb(244, 63, 94)),
                                        ("amber", Color32::from_rgb(245, 158, 11)),
                                    ];
                                    for (name, col) in presets {
                                        let resp = ui.add(
                                            egui::Button::new(
                                                RichText::new(name)
                                                    .font(FontId::new(10.5, FontFamily::Monospace))
                                                    .color(ZINC_100),
                                            )
                                            .fill(ZINC_800)
                                            .stroke(Stroke::new(1.0_f32, col))
                                            .rounding(Rounding::same(5.0)),
                                        );
                                        self.button_feedback(ctx, &resp);
                                        if resp.clicked() {
                                            self.settings.accent_color = col;
                                        }
                                    }
                                });

                                ui.separator();

                                // --- visible controls ---
                                ui.label(
                                    RichText::new("visible controls")
                                        .font(FontId::new(11.0, FontFamily::Monospace))
                                        .color(self.settings.accent_color),
                                );

                                let toggles: [(&str, &mut bool); 7] = [
                                    ("key size", &mut self.settings.show_key_size),
                                    ("hexa", &mut self.settings.show_hexa),
                                    ("binary", &mut self.settings.show_binary),
                                    ("auto find", &mut self.settings.show_auto_find),
                                    ("deca", &mut self.settings.show_deca),
                                    ("copy", &mut self.settings.show_copy),
                                    ("swap", &mut self.settings.show_swap),
                                ];

                                egui::Grid::new("visibility_grid")
                                    .num_columns(2)
                                    .spacing([16.0, 6.0])
                                    .show(ui, |ui| {
                                        for (i, (label, flag)) in toggles.into_iter().enumerate() {
                                            ui.checkbox(
                                                flag,
                                                RichText::new(label)
                                                    .font(FontId::new(12.0, FontFamily::Monospace))
                                                    .color(ZINC_200),
                                            );
                                            if i % 2 == 1 {
                                                ui.end_row();
                                            }
                                        }
                                    });

                                ui.separator();

                                // --- file keys ---
                                ui.label(
                                    RichText::new("file keys")
                                        .font(FontId::new(11.0, FontFamily::Monospace))
                                        .color(self.settings.accent_color),
                                );
                                ui.label(
                                    RichText::new("key filled in when a file with this extension is opened")
                                        .font(FontId::new(10.5, FontFamily::Monospace))
                                        .color(ZINC_500),
                                );

                                let mut remove_idx: Option<usize> = None;
                                for i in 0..self.settings.file_keys.len() {
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            TextEdit::singleline(&mut self.settings.file_keys[i].ext)
                                                .desired_width(70.0)
                                                .hint_text(RichText::new("ext").color(ZINC_500)),
                                        );
                                        ui.add(
                                            TextEdit::singleline(&mut self.settings.file_keys[i].hex)
                                                .desired_width(110.0)
                                                .hint_text(RichText::new("hex key").color(ZINC_500)),
                                        );
                                        let del = ui.add(
                                            egui::Button::new(
                                                RichText::new("×")
                                                    .font(FontId::new(13.0, FontFamily::Monospace))
                                                    .color(ZINC_400),
                                            )
                                            .fill(ZINC_800)
                                            .stroke(Stroke::new(1.0_f32, border_col))
                                            .rounding(Rounding::same(6.0)),
                                        );
                                        self.button_feedback(ctx, &del);
                                        if del.clicked() {
                                            remove_idx = Some(i);
                                        }
                                    });
                                }
                                if let Some(i) = remove_idx {
                                    self.settings.file_keys.remove(i);
                                }

                                let add = ui.add(
                                    egui::Button::new(
                                        RichText::new("add file key")
                                            .font(FontId::new(12.0, FontFamily::Monospace))
                                            .color(ZINC_200),
                                    )
                                    .fill(ZINC_800)
                                    .stroke(Stroke::new(1.0_f32, border_col))
                                    .rounding(Rounding::same(6.0))
                                    .min_size(Vec2::new(ui.available_width(), 26.0)),
                                );
                                self.button_feedback(ctx, &add);
                                if add.clicked() {
                                    self.settings.file_keys.push(FileKey::default());
                                }

                                ui.separator();

                                // --- sound ---
                                ui.label(
                                    RichText::new("sound")
                                        .font(FontId::new(11.0, FontFamily::Monospace))
                                        .color(self.settings.accent_color),
                                );
                                ui.checkbox(
                                    &mut self.settings.sounds_on,
                                    RichText::new("sounds on")
                                        .font(FontId::new(12.0, FontFamily::Monospace))
                                        .color(ZINC_200),
                                );

                                ui.separator();

                                // --- shape & borders ---
                                ui.label(
                                    RichText::new("shape & borders")
                                        .font(FontId::new(11.0, FontFamily::Monospace))
                                        .color(self.settings.accent_color),
                                );

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("radius")
                                            .font(FontId::new(12.0, FontFamily::Monospace))
                                            .color(ZINC_200),
                                    );
                                    ui.add(egui::Slider::new(&mut self.settings.corner_radius, 0.0..=20.0));
                                });

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("stroke")
                                            .font(FontId::new(12.0, FontFamily::Monospace))
                                            .color(ZINC_200),
                                    );
                                    ui.add(egui::Slider::new(&mut self.settings.border_width, 1.0..=4.0));
                                });

                                ui.add_space(4.0);

                                let reset_resp = ui.add(
                                    egui::Button::new(
                                        RichText::new("reset defaults")
                                            .font(FontId::new(12.0, FontFamily::Monospace))
                                            .color(ZINC_200),
                                    )
                                    .fill(ZINC_800)
                                    .stroke(Stroke::new(1.0_f32, border_col))
                                    .rounding(Rounding::same(6.0))
                                    .min_size(Vec2::new(ui.available_width(), 28.0)),
                                );
                                self.button_feedback(ctx, &reset_resp);
                                if reset_resp.clicked() {
                                    self.set_confirm_open(true);
                                }
                            });
                    });
            });
    }

    // The reset confirmation. It uses the same dot, line, and open reveal as the
    // settings panel, centered on the screen, over a dimmed background.
    fn render_reset_confirm(&mut self, ctx: &egui::Context) {
        let t = ctx.animate_bool_with_time(Id::new("reset_confirm_anim"), self.confirm_reset_open, REVEAL_SECS);
        if t <= 0.001 {
            return;
        }

        let screen = ctx.screen_rect();
        let full = Rect::from_center_size(screen.center(), Vec2::new(CONFIRM_W, CONFIRM_H));
        let reveal = reveal_rect(t, full);

        let surface_bg = self.settings.surface_bg;
        let accent = self.settings.accent_color;
        let border_col = self.settings.border_color;
        let stroke_w = self.settings.border_width;
        let radius = self.settings.corner_radius;
        let interactive = self.confirm_reset_open && t >= 0.999;
        let dim_alpha = (150.0 * smoothstep(0.25, 1.0, t)) as u8;

        // Dimmed background. Clicking it cancels.
        let mut dim_clicked = false;
        egui::Area::new(Id::new("reset_confirm_dim"))
            .order(Order::Tooltip)
            .fixed_pos(Pos2::ZERO)
            .interactable(self.confirm_reset_open)
            .show(ctx, |ui| {
                let resp = ui.allocate_rect(screen, Sense::click());
                ui.painter()
                    .rect_filled(screen, 0.0, Color32::from_black_alpha(dim_alpha));
                if resp.clicked() {
                    dim_clicked = true;
                }
            });

        let mut choice: Option<bool> = None; // Some(true) = reset, Some(false) = cancel

        egui::Area::new(Id::new("reset_confirm_area"))
            .order(Order::Tooltip)
            .fixed_pos(full.min)
            .interactable(interactive)
            .show(ctx, |ui| {
                ui.set_min_size(full.size());
                ui.set_max_size(full.size());
                ui.set_clip_rect(reveal);

                paint_reveal(ui.painter(), reveal, t, accent, surface_bg, stroke_w, radius + 4.0);

                Frame::default()
                    .inner_margin(Margin::same(18.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("reset all settings?")
                                .font(FontId::new(14.0, FontFamily::Monospace))
                                .color(ZINC_100),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("colors, visible controls, file keys and sound go back to defaults.")
                                .font(FontId::new(11.5, FontFamily::Monospace))
                                .color(ZINC_400),
                        );
                        ui.add_space(14.0);

                        ui.horizontal(|ui| {
                            let cancel = ui.add(
                                egui::Button::new(
                                    RichText::new("cancel")
                                        .font(FontId::new(12.5, FontFamily::Monospace))
                                        .color(ZINC_200),
                                )
                                .fill(ZINC_800)
                                .stroke(Stroke::new(1.0_f32, border_col))
                                .rounding(Rounding::same(6.0))
                                .min_size(Vec2::new(120.0, 30.0)),
                            );
                            self.button_feedback(ctx, &cancel);
                            if cancel.clicked() {
                                choice = Some(false);
                            }

                            let reset = ui.add(
                                egui::Button::new(
                                    RichText::new("reset")
                                        .font(FontId::new(12.5, FontFamily::Monospace))
                                        .color(ZINC_950),
                                )
                                .fill(accent)
                                .stroke(Stroke::new(1.0_f32, accent))
                                .rounding(Rounding::same(6.0))
                                .min_size(Vec2::new(120.0, 30.0)),
                            );
                            self.button_feedback(ctx, &reset);
                            if reset.clicked() {
                                choice = Some(true);
                            }
                        });
                    });
            });

        if dim_clicked || choice == Some(false) {
            self.set_confirm_open(false);
        }
        if choice == Some(true) {
            self.settings = ThemeSettings::default();
            self.confirm_reset_open = false;
            self.sound(Sound::Reset);
        }
    }
}

impl eframe::App for XorDecoderApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let accent = self.settings.accent_color;
        let main_bg = self.settings.main_bg;
        let surface_bg = self.settings.surface_bg;
        let border_col = self.settings.border_color;
        let radius = self.settings.corner_radius;
        let stroke_w = self.settings.border_width;

        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = main_bg;
        visuals.window_fill = surface_bg;
        visuals.extreme_bg_color = main_bg;
        visuals.selection.bg_fill =
            Color32::from_rgba_premultiplied(accent.r(), accent.g(), accent.b(), 75);
        visuals.selection.stroke = Stroke::new(1.0_f32, accent);
        ctx.set_visuals(visuals);

        // Files dropped onto the window open the first one.
        let dropped: Option<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        if let Some(path) = dropped {
            self.open_file(path);
        }

        let (ctrl_f_pressed, esc_pressed) = ctx.input(|i| {
            let find = i.key_pressed(Key::F) && (i.modifiers.ctrl || i.modifiers.command);
            let esc = i.key_pressed(Key::Escape);
            (find, esc)
        });

        if ctrl_f_pressed {
            self.find_open = true;
            self.find_target = self.last_focused_field;
            self.request_find_focus = true;
            self.update_search_matches(false);
        }

        if esc_pressed {
            if self.confirm_reset_open {
                self.set_confirm_open(false);
            } else if self.settings_open {
                self.set_settings_open(false);
            } else if self.find_open {
                self.find_open = false;
            }
        }

        // Typing pop: plays on each key press while one of the text fields has focus.
        let typed = ctx.input(|i| {
            i.events.iter().any(|e| match e {
                egui::Event::Text(t) => !t.is_empty(),
                egui::Event::Key { pressed, .. } => *pressed,
                _ => false,
            })
        });
        let text_ids = [
            Id::new(FieldId::TopText),
            Id::new(FieldId::BottomText),
            Id::new(FieldId::KeySize),
            Id::new(FieldId::Hexa),
            Id::new(FieldId::Binary),
            Id::new(FieldId::Deca),
            Id::new("find_query_input"),
            Id::new("room_name_field"),
            Id::new(("pos_axis", 0usize)),
            Id::new(("pos_axis", 1usize)),
            Id::new(("pos_axis", 2usize)),
        ];
        if typed {
            if let Some(focused) = ctx.memory(|m| m.focused()) {
                if text_ids.contains(&focused) {
                    self.sound(Sound::Typing);
                }
            }
        }

        // Left side: modding panel. Must be added before the central panel.
        self.render_modding_panel(ctx);

        let mut top_rect = Rect::NOTHING;
        let mut bottom_rect = Rect::NOTHING;

        let top_highlight_active = self.find_open && self.find_target == FieldId::TopText;
        let bot_highlight_active = self.find_open && self.find_target == FieldId::BottomText;
        let matches_snapshot = self.search_matches.clone();
        let cur_match_snapshot = self.current_match_idx;
        let accent_bg = self.accent_highlight();

        egui::CentralPanel::default()
            .frame(
                Frame::default()
                    .fill(main_bg)
                    .inner_margin(Margin::same(24.0)),
            )
            .show(ctx, |ui| {
                let avail_w = ui.available_width();
                let avail_h = ui.available_height();
                let container_w = avail_w;

                let header_h = 52.0;
                let control_h = 38.0;
                let label_h = 16.0;
                let gap = 12.0;
                let card_chrome = 52.0;
                let textarea_h = ((avail_h
                    - header_h
                    - label_h
                    - control_h
                    - gap * 3.0
                    - card_chrome * 2.0)
                    / 2.0)
                    .max(60.0);

                ui.vertical(|ui| {
                    ui.set_width(container_w);
                    ui.set_height(avail_h);

                    // Header: logo, title, subtitle, and on the right: settings gear, open button
                    ui.horizontal(|ui| {
                        ui.set_height(header_h);

                        Frame::default()
                            .fill(ZINC_800)
                            .stroke(Stroke::new(stroke_w, border_col))
                            .rounding(Rounding::same(radius))
                            .inner_margin(Margin::symmetric(8.0, 6.0))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("</>")
                                        .font(FontId::new(14.0, FontFamily::Monospace))
                                        .color(accent),
                                );
                            });

                        ui.add_space(10.0);

                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new("xor decoder")
                                    .font(FontId::new(17.0, FontFamily::Proportional))
                                    .color(ZINC_100),
                            );
                            ui.label(
                                RichText::new("xor encryption & decryption utility")
                                    .font(FontId::new(11.5, FontFamily::Monospace))
                                    .color(ZINC_500),
                            );
                        });

                        // Right to left: the gear is added first so it sits at the far right,
                        // and the open button sits just to its left.
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let gear_border = if self.settings_open { accent } else { border_col };
                            let gear_fg = if self.settings_open { accent } else { ZINC_200 };
                            let gear_btn = egui::Button::new(
                                RichText::new("⚙")
                                    .font(FontId::new(15.0, FontFamily::Monospace))
                                    .color(gear_fg),
                            )
                            .fill(surface_bg)
                            .stroke(Stroke::new(stroke_w, gear_border))
                            .rounding(Rounding::same(radius))
                            .min_size(Vec2::new(34.0, 30.0));

                            let gear_resp = ui.add(gear_btn).on_hover_text("settings");
                            self.button_feedback(ctx, &gear_resp);
                            if gear_resp.clicked() {
                                let open = !self.settings_open;
                                self.set_settings_open(open);
                            }

                            let open_btn = egui::Button::new(
                                RichText::new("open")
                                    .font(FontId::new(13.0, FontFamily::Monospace))
                                    .color(ZINC_200),
                            )
                            .fill(surface_bg)
                            .stroke(Stroke::new(stroke_w, border_col))
                            .rounding(Rounding::same(radius))
                            .min_size(Vec2::new(64.0, 30.0));

                            let open_resp = ui.add(open_btn).on_hover_text("open a file");
                            self.button_feedback(ctx, &open_resp);
                            if open_resp.clicked() {
                                self.pick_and_open();
                            }
                        });
                    });

                    ui.add_space(gap);

                    // 1. ORIGINAL card
                    let top_id = Id::new(FieldId::TopText);
                    let top_focused = ui.memory(|m| m.has_focus(top_id));
                    if top_focused {
                        self.last_focused_field = FieldId::TopText;
                    }
                    let top_border = if top_focused { accent } else { border_col };
                    let top_chars = self.top_text.chars().count();
                    let top_bytes = self.top_text.len();
                    let top_label = match &self.opened_name {
                        Some(name) => format!("{} · {}", FieldId::TopText.label(self.is_swapped), name),
                        None => FieldId::TopText.label(self.is_swapped).to_string(),
                    };

                    let top_frame = Frame::default()
                        .fill(surface_bg)
                        .stroke(Stroke::new(stroke_w, top_border))
                        .rounding(Rounding::same(radius + 4.0))
                        .inner_margin(Margin::same(12.0))
                        .show(ui, |ui| {
                            ui.set_width((container_w - 24.0).max(10.0));

                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(top_label)
                                        .font(FontId::new(12.0, FontFamily::Monospace))
                                        .color(ZINC_200),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} characters / {} bytes",
                                                top_chars, top_bytes
                                            ))
                                            .font(FontId::new(11.0, FontFamily::Monospace))
                                            .color(ZINC_500),
                                        );
                                    },
                                );
                            });

                            ui.add_space(6.0);

                            ScrollArea::vertical()
                                .id_salt("top_scroll")
                                .max_height(textarea_h)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    let mut layouter =
                                        |ui: &egui::Ui, string: &str, wrap_width: f32| {
                                            let job = Self::build_highlighted_layout(
                                                string,
                                                ZINC_100,
                                                FontId::new(14.5, FontFamily::Monospace),
                                                wrap_width,
                                                top_highlight_active,
                                                &matches_snapshot,
                                                cur_match_snapshot,
                                                accent_bg,
                                            );
                                            ui.fonts(|f| f.layout_job(job))
                                        };

                                    let resp = ui.add(
                                        TextEdit::multiline(&mut self.top_text)
                                            .id(top_id)
                                            .frame(false)
                                            .font(FontId::new(14.5, FontFamily::Monospace))
                                            .text_color(ZINC_100)
                                            .hint_text(
                                                RichText::new(
                                                    "enter original text or hex / binary data here...",
                                                )
                                                .color(ZINC_500),
                                            )
                                            .desired_width(f32::INFINITY)
                                            .desired_rows(6)
                                            .layouter(&mut layouter),
                                    );

                                    if resp.changed() {
                                        self.compute_xor();
                                        if self.find_open
                                            && (self.find_target == FieldId::TopText
                                                || self.find_target == FieldId::BottomText)
                                        {
                                            self.update_search_matches(true);
                                        }
                                    }
                                });
                        });
                    top_rect = top_frame.response.rect;

                    ui.add_space(gap);

                    // 2. CONTROLS ROW (auto find sits in the middle)
                    let visible_count = self.settings.visible_controls_count();
                    if visible_count > 0 {
                        let col_gap = 10.0;
                        let col_w = ((container_w - col_gap * (visible_count as f32 - 1.0))
                            / visible_count as f32)
                            .max(40.0);
                        let item_sp = ui.spacing().item_spacing.y;

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = col_gap;

                            if self.settings.show_key_size {
                                ui.vertical(|ui| {
                                    ui.set_width(col_w);
                                    column_label(ui, "key size", col_w);
                                    let ks_resp = self.render_styled_input(
                                        ui,
                                        FieldId::KeySize,
                                        "e.g. 8, 16, 32",
                                        col_w,
                                        control_h,
                                    );
                                    if ks_resp.changed() {
                                        self.key_size_input.retain(|c| c.is_ascii_digit());
                                        self.manual_key_size = self
                                            .key_size_input
                                            .parse::<usize>()
                                            .ok()
                                            .filter(|&n| n > 0)
                                            .map(|n| n.min(4096));
                                        self.refresh_key();
                                        if self.find_open && self.find_target == FieldId::KeySize {
                                            self.update_search_matches(true);
                                        }
                                    }
                                });
                            }

                            if self.settings.show_hexa {
                                ui.vertical(|ui| {
                                    ui.set_width(col_w);
                                    column_label(ui, "hexa", col_w);
                                    let hex_resp = self.render_styled_input(
                                        ui,
                                        FieldId::Hexa,
                                        "hex key...",
                                        col_w,
                                        control_h,
                                    );
                                    if hex_resp.changed() {
                                        self.update_key_from(FieldId::Hexa);
                                        if self.find_open && self.find_target == FieldId::Hexa {
                                            self.update_search_matches(true);
                                        }
                                    }
                                });
                            }

                            if self.settings.show_binary {
                                ui.vertical(|ui| {
                                    ui.set_width(col_w);
                                    column_label(ui, "binary", col_w);
                                    let bin_resp = self.render_styled_input(
                                        ui,
                                        FieldId::Binary,
                                        "binary key...",
                                        col_w,
                                        control_h,
                                    );
                                    if bin_resp.changed() {
                                        self.update_key_from(FieldId::Binary);
                                        if self.find_open && self.find_target == FieldId::Binary {
                                            self.update_search_matches(true);
                                        }
                                    }
                                });
                            }

                            if self.settings.show_auto_find {
                                ui.vertical(|ui| {
                                    ui.set_width(col_w);
                                    ui.add_space(16.0 + item_sp);
                                    let find_btn = egui::Button::new(
                                        RichText::new("auto find")
                                            .font(FontId::new(13.0, FontFamily::Monospace))
                                            .color(ZINC_950),
                                    )
                                    .fill(accent)
                                    .stroke(Stroke::new(stroke_w, accent))
                                    .rounding(Rounding::same(radius))
                                    .min_size(Vec2::new(col_w, control_h));
                                    let find_resp = ui
                                        .add(find_btn)
                                        .on_hover_text("find the key that makes the input look most like json");
                                    self.button_feedback(ctx, &find_resp);
                                    if find_resp.clicked() {
                                        self.run_auto_find();
                                        if self.find_open
                                            && (self.find_target == FieldId::TopText
                                                || self.find_target == FieldId::BottomText)
                                        {
                                            self.update_search_matches(true);
                                        }
                                    }
                                });
                            }

                            if self.settings.show_deca {
                                ui.vertical(|ui| {
                                    ui.set_width(col_w);
                                    column_label(ui, "deca", col_w);
                                    let dec_resp = self.render_styled_input(
                                        ui,
                                        FieldId::Deca,
                                        "decimal key...",
                                        col_w,
                                        control_h,
                                    );
                                    if dec_resp.changed() {
                                        self.update_key_from(FieldId::Deca);
                                        if self.find_open && self.find_target == FieldId::Deca {
                                            self.update_search_matches(true);
                                        }
                                    }
                                });
                            }

                            if self.settings.show_copy {
                                ui.vertical(|ui| {
                                    ui.set_width(col_w);
                                    ui.add_space(16.0 + item_sp);

                                    let is_copied = self
                                        .copied_until
                                        .map(|t| Instant::now() < t)
                                        .unwrap_or(false);
                                    if is_copied {
                                        ctx.request_repaint_after(Duration::from_millis(100));
                                    }

                                    let copy_label = if is_copied { "copied!" } else { "copy" };
                                    let copy_border = if is_copied { accent } else { border_col };
                                    let copy_text_col = if is_copied { accent } else { ZINC_200 };

                                    let copy_btn = egui::Button::new(
                                        RichText::new(copy_label)
                                            .font(FontId::new(13.0, FontFamily::Monospace))
                                            .color(copy_text_col),
                                    )
                                    .fill(surface_bg)
                                    .stroke(Stroke::new(stroke_w, copy_border))
                                    .rounding(Rounding::same(radius))
                                    .min_size(Vec2::new(col_w, control_h));

                                    let copy_resp = ui.add(copy_btn);
                                    self.button_feedback(ctx, &copy_resp);
                                    if copy_resp.clicked() && !self.bottom_text.is_empty() {
                                        ctx.copy_text(self.bottom_text.clone());
                                        self.copied_until =
                                            Some(Instant::now() + Duration::from_millis(1200));
                                    }
                                });
                            }

                            if self.settings.show_swap {
                                ui.vertical(|ui| {
                                    ui.set_width(col_w);
                                    ui.add_space(16.0 + item_sp);

                                    let swap_btn = egui::Button::new(
                                        RichText::new("swap")
                                            .font(FontId::new(13.0, FontFamily::Monospace))
                                            .color(ZINC_200),
                                    )
                                    .fill(surface_bg)
                                    .stroke(Stroke::new(stroke_w, border_col))
                                    .rounding(Rounding::same(radius))
                                    .min_size(Vec2::new(col_w, control_h));

                                    let swap_resp = ui.add(swap_btn);
                                    self.button_feedback(ctx, &swap_resp);
                                    if swap_resp.clicked() {
                                        self.is_swapped = !self.is_swapped;
                                        self.top_text = std::mem::take(&mut self.bottom_text);
                                        self.compute_xor();
                                        if self.find_open
                                            && (self.find_target == FieldId::TopText
                                                || self.find_target == FieldId::BottomText)
                                        {
                                            self.update_search_matches(false);
                                        }
                                    }
                                });
                            }
                        });

                        ui.add_space(gap);
                    }

                    // 3. DECODED OUTPUT card
                    let bot_id = Id::new(FieldId::BottomText);
                    let bot_focused = ui.memory(|m| m.has_focus(bot_id));
                    if bot_focused {
                        self.last_focused_field = FieldId::BottomText;
                    }
                    let bot_border = if bot_focused { ZINC_500 } else { border_col };
                    let bot_label = FieldId::BottomText.label(self.is_swapped);
                    let bot_status = self.status.clone();

                    let bot_frame = Frame::default()
                        .fill(surface_bg)
                        .stroke(Stroke::new(stroke_w, bot_border))
                        .rounding(Rounding::same(radius + 4.0))
                        .inner_margin(Margin::same(12.0))
                        .show(ui, |ui| {
                            ui.set_width((container_w - 24.0).max(10.0));

                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(bot_label)
                                        .font(FontId::new(12.0, FontFamily::Monospace))
                                        .color(ZINC_200),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if !bot_status.is_empty() {
                                            ui.label(
                                                RichText::new(&bot_status)
                                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                                    .color(EMERALD_400),
                                            );
                                        }
                                    },
                                );
                            });

                            ui.add_space(6.0);

                            ScrollArea::vertical()
                                .id_salt("bottom_scroll")
                                .max_height(textarea_h)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    let mut layouter =
                                        |ui: &egui::Ui, string: &str, wrap_width: f32| {
                                            let job = Self::build_highlighted_layout(
                                                string,
                                                EMERALD_300,
                                                FontId::new(14.5, FontFamily::Monospace),
                                                wrap_width,
                                                bot_highlight_active,
                                                &matches_snapshot,
                                                cur_match_snapshot,
                                                accent_bg,
                                            );
                                            ui.fonts(|f| f.layout_job(job))
                                        };

                                    let mut readonly_buf = self.bottom_text.clone();
                                    ui.add(
                                        TextEdit::multiline(&mut readonly_buf)
                                            .id(bot_id)
                                            .frame(false)
                                            .interactive(true)
                                            .font(FontId::new(14.5, FontFamily::Monospace))
                                            .text_color(EMERALD_300)
                                            .hint_text(
                                                RichText::new("decoded output will appear here...")
                                                    .color(ZINC_500),
                                            )
                                            .desired_width(f32::INFINITY)
                                            .desired_rows(6)
                                            .layouter(&mut layouter),
                                    );
                                });
                        });
                    bottom_rect = bot_frame.response.rect;
                });
            });

        // Settings panel and reset confirmation (confirmation sits on top)
        self.render_settings_panel(ctx);
        self.render_reset_confirm(ctx);

        // Save settings to disk whenever they changed this frame
        if self.settings != self.last_saved_settings {
            save_settings(&self.settings);
            self.last_saved_settings = self.settings.clone();
        }

        // 4. FLOATING DRAGGABLE & RESIZABLE FIND BAR (Ctrl+F / Cmd+F)
        if self.find_open {
            let screen = ctx.screen_rect();
            let default_pos = match self.find_target {
                FieldId::BottomText => Pos2::new(
                    (bottom_rect.right() - self.find_bar_size.x - 10.0).max(8.0),
                    (bottom_rect.top() + 8.0).max(8.0),
                ),
                _ => Pos2::new(
                    (top_rect.right() - self.find_bar_size.x - 10.0).max(8.0),
                    (top_rect.top() + 8.0).max(8.0),
                ),
            };

            let pos = self.find_bar_pos.unwrap_or(default_pos);
            let clamped_pos = Pos2::new(
                pos.x.clamp(8.0, (screen.width() - self.find_bar_size.x - 8.0).max(8.0)),
                pos.y.clamp(8.0, (screen.height() - self.find_bar_size.y - 8.0).max(8.0)),
            );

            let area_resp = egui::Area::new(Id::new("floating_find_bar"))
                .order(Order::Foreground)
                .current_pos(clamped_pos)
                .movable(true)
                .show(ctx, |ui| {
                    let frame = Frame::default()
                        .fill(surface_bg)
                        .stroke(Stroke::new(stroke_w, ZINC_600))
                        .rounding(Rounding::same(radius + 4.0))
                        .inner_margin(Margin::symmetric(10.0, 8.0))
                        .shadow(egui::Shadow {
                            offset: Vec2::new(0.0, 8.0),
                            blur: 20.0,
                            spread: 2.0,
                            color: Color32::from_black_alpha(180),
                        });

                    frame.show(ui, |ui| {
                        ui.set_min_width(280.0);
                        ui.set_width(self.find_bar_size.x);

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;

                            ui.label(
                                RichText::new("⋮⋮")
                                    .font(FontId::new(13.0, FontFamily::Monospace))
                                    .color(ZINC_500),
                            );

                            Frame::default()
                                .fill(ZINC_800)
                                .stroke(Stroke::new(1.0_f32, border_col))
                                .rounding(Rounding::same(6.0))
                                .inner_margin(Margin::symmetric(7.0, 3.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(self.find_target.label(self.is_swapped))
                                            .font(FontId::new(11.5, FontFamily::Monospace))
                                            .color(EMERALD_400),
                                    );
                                });

                            let find_input_id = Id::new("find_query_input");
                            let input_w = (ui.available_width() - 165.0).max(95.0);

                            let mut query_changed = false;
                            Frame::default()
                                .fill(main_bg)
                                .stroke(Stroke::new(1.0_f32, border_col))
                                .rounding(Rounding::same(7.0))
                                .inner_margin(Margin::symmetric(8.0, 4.0))
                                .show(ui, |ui| {
                                    let te = TextEdit::singleline(&mut self.find_query)
                                        .id(find_input_id)
                                        .frame(false)
                                        .font(FontId::new(12.0, FontFamily::Monospace))
                                        .text_color(ZINC_100)
                                        .hint_text(RichText::new("find...").color(ZINC_500))
                                        .desired_width(input_w);
                                    let r = ui.add(te);
                                    if self.request_find_focus {
                                        r.request_focus();
                                        self.request_find_focus = false;
                                    }
                                    if r.changed() {
                                        query_changed = true;
                                    }
                                    if r.has_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                                        let shift = ui.input(|i| i.modifiers.shift);
                                        self.step_match(if shift { -1 } else { 1 });
                                    }
                                });

                            if query_changed {
                                self.update_search_matches(false);
                            }

                            let count_text = if self.search_matches.is_empty() {
                                "0/0".to_string()
                            } else {
                                format!(
                                    "{}/{}",
                                    self.current_match_idx.unwrap_or(0) + 1,
                                    self.search_matches.len()
                                )
                            };
                            ui.label(
                                RichText::new(count_text)
                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                    .color(ZINC_400),
                            );

                            let (case_bg, case_border, case_fg) = if self.match_case {
                                (Color32::from_rgb(6, 78, 59), accent, EMERALD_400)
                            } else {
                                (ZINC_800, border_col, ZINC_400)
                            };
                            let case_btn = egui::Button::new(
                                RichText::new("Aa")
                                    .font(FontId::new(11.5, FontFamily::Monospace))
                                    .color(case_fg),
                            )
                            .fill(case_bg)
                            .stroke(Stroke::new(1.0_f32, case_border))
                            .rounding(Rounding::same(6.0));

                            if ui.add(case_btn).on_hover_text("match case").clicked() {
                                self.match_case = !self.match_case;
                                self.update_search_matches(false);
                            }

                            let prev_btn = egui::Button::new(
                                RichText::new("↑")
                                    .font(FontId::new(12.0, FontFamily::Monospace))
                                    .color(ZINC_200),
                            )
                            .fill(ZINC_800)
                            .stroke(Stroke::new(1.0_f32, border_col))
                            .rounding(Rounding::same(6.0));
                            if ui.add(prev_btn).clicked() {
                                self.step_match(-1);
                            }

                            let next_btn = egui::Button::new(
                                RichText::new("↓")
                                    .font(FontId::new(12.0, FontFamily::Monospace))
                                    .color(ZINC_200),
                            )
                            .fill(ZINC_800)
                            .stroke(Stroke::new(1.0_f32, border_col))
                            .rounding(Rounding::same(6.0));
                            if ui.add(next_btn).clicked() {
                                self.step_match(1);
                            }

                            let close_btn = egui::Button::new(
                                RichText::new("×")
                                    .font(FontId::new(13.0, FontFamily::Monospace))
                                    .color(ZINC_400),
                            )
                            .fill(ZINC_800)
                            .stroke(Stroke::new(1.0_f32, border_col))
                            .rounding(Rounding::same(6.0));
                            if ui.add(close_btn).clicked() {
                                self.find_open = false;
                            }
                        });

                        let bar_rect = ui.max_rect();
                        let grip_rect = Rect::from_min_size(
                            Pos2::new(bar_rect.right() - 10.0, bar_rect.bottom() - 10.0),
                            Vec2::new(12.0, 12.0),
                        );
                        let grip_resp =
                            ui.interact(grip_rect, Id::new("find_bar_resize_se"), Sense::drag());
                        if grip_resp.dragged() {
                            let delta = grip_resp.drag_delta();
                            self.find_bar_size.x =
                                (self.find_bar_size.x + delta.x).clamp(320.0, 760.0);
                        }
                    });
                });

            if area_resp.response.dragged() {
                self.find_bar_pos = Some(area_resp.response.rect.min);
            }
        }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("xor decoder")
            .with_inner_size([1040.0, 680.0])
            .with_min_inner_size([840.0, 520.0]),
        ..Default::default()
    };

    eframe::run_native(
        "xor decoder",
        options,
        Box::new(|_cc| Ok(Box::new(XorDecoderApp::new()))),
    )
}