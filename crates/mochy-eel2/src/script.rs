//! What Mochy reads out of a Liveprog script before it runs (port of
//! Android `LiveprogScript.kt` and the section splitter in `liveprog.cpp`):
//! its description, its knobs and its `@init` / `@sample` / `@slider` /
//! `@block` sections.

use std::sync::OnceLock;

use regex::Regex;

/// One knob a script declares, in JamesDSP's `dB:-8<-30,15,1>Volume` or
/// JSFX's `slider1:gain=0<-24,24,0.1{A,B}>Gain` form.
#[derive(Debug, Clone, PartialEq)]
pub struct Knob {
    pub variable: String,
    pub name: String,
    pub default: f32,
    pub min: f32,
    pub max: f32,
    pub step: Option<f32>,
    pub choices: Vec<String>,
}

impl Knob {
    /// A whole-number knob (step ≥ 1 and integral) or a list of choices.
    pub fn is_stepped(&self) -> bool {
        !self.choices.is_empty() || self.step.is_some_and(|s| s >= 1.0 && s.fract() == 0.0)
    }

    /// `v` held to the knob's range and snapped to its step.
    pub fn snap(&self, v: f32) -> f32 {
        let mut v = if v.is_finite() { v.clamp(self.min, self.max) } else { self.default };
        if let Some(step) = self.step.filter(|s| *s > 0.0) {
            v = (self.min + ((v - self.min) / step).round() * step).clamp(self.min, self.max);
        }
        if !self.choices.is_empty() {
            v = v.round();
        }
        v
    }
}

/// A parsed script: everything declared above the first section.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScriptInfo {
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub knobs: Vec<Knob>,
    /// With `@slider` the knobs are worked out live; without it `@init` is run again.
    pub has_slider: bool,
    pub has_sample: bool,
}

impl ScriptInfo {
    pub fn defaults(&self) -> Vec<f32> {
        self.knobs.iter().map(|k| k.default).collect()
    }

    pub fn vars(&self) -> Vec<String> {
        self.knobs.iter().map(|k| k.variable.clone()).collect()
    }
}

fn knob_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^\s*([A-Za-z_][\w.]*)\s*:\s*(?:([A-Za-z_][\w.]*)\s*=\s*)?(-?\d*\.?\d+)\s*<\s*(-?\d*\.?\d+)\s*,\s*(-?\d*\.?\d+)\s*(?:,\s*(-?\d*\.?\d+))?\s*(?:\{([^}]*)\})?\s*>\s*(.*)$",
        )
        .expect("knob regex")
    })
}

fn desc_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*desc\s*:\s*(.+)$").expect("desc regex"))
}

fn tags_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[\W/]*tags\s*:\s*(.+)$").expect("tags regex"))
}

/// Reads a script's header (Android `LiveprogScript.parse`).
pub fn parse(text: &str) -> ScriptInfo {
    let mut info = ScriptInfo::default();
    let mut in_section = false;
    for raw in text.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix('@') {
            in_section = true;
            let name = rest.split([' ', '\t']).next().unwrap_or("");
            match name {
                "slider" => info.has_slider = true,
                "sample" => info.has_sample = true,
                _ => {}
            }
            continue;
        }
        // knobs and the description are declared above the first section
        if in_section {
            continue;
        }
        if info.description.is_none()
            && let Some(c) = desc_re().captures(line)
        {
            info.description = Some(c[1].trim().to_string());
        }
        if let Some(c) = tags_re().captures(line) {
            info.tags = c[1].split_whitespace().map(str::to_string).collect();
        }
        let Some(m) = knob_re().captures(line) else { continue };
        let key = &m[1];
        let variable = m.get(2).map(|g| g.as_str()).filter(|s| !s.is_empty()).unwrap_or(key).to_string();
        let (Ok(min), Ok(max)) = (m[4].parse::<f32>(), m[5].parse::<f32>()) else { continue };
        if max <= min {
            continue;
        }
        let choices: Vec<String> = m
            .get(7)
            .map(|g| g.as_str().split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        // jsfx hides a slider whose name starts with '-'; it still sets its variable
        let name = m.get(8).map(|g| g.as_str().trim()).unwrap_or("");
        let name = name.strip_prefix('-').unwrap_or(name);
        let name = if name.is_empty() { variable.clone() } else { name.to_string() };
        let default = m[3].parse::<f32>().unwrap_or(min).clamp(min, max);
        let step = m.get(6).and_then(|g| g.as_str().parse::<f32>().ok());
        if info.knobs.iter().any(|k| k.variable == variable) {
            continue;
        }
        info.knobs.push(Knob { variable, name, default, min, max, step, choices });
    }
    info
}

/// A script's sections, with the line each starts on so errors point at the right place.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sections {
    pub init: String,
    pub sample: String,
    pub slider: String,
    pub block: String,
    pub init_line: i32,
    pub sample_line: i32,
    pub slider_line: i32,
    pub block_line: i32,
}

/// Splits a script the way JamesDSP and JSFX write them; `@gfx`,
/// `@serialize` and anything else has no meaning here and is skipped.
pub fn split(text: &str) -> Sections {
    #[derive(Clone, Copy)]
    enum Cur {
        None,
        Init,
        Sample,
        Slider,
        Block,
    }
    let mut out = Sections::default();
    let mut cur = Cur::None;
    for (line, row) in text.split('\n').enumerate() {
        let trimmed = row.trim_start_matches([' ', '\t', '\r']);
        if trimmed.starts_with('@') {
            let name = trimmed.split([' ', '\t', '\r']).next().unwrap_or("");
            let at = line as i32 + 1;
            cur = match name {
                "@init" => {
                    out.init_line = at;
                    Cur::Init
                }
                "@sample" => {
                    out.sample_line = at;
                    Cur::Sample
                }
                "@slider" => {
                    out.slider_line = at;
                    Cur::Slider
                }
                "@block" => {
                    out.block_line = at;
                    Cur::Block
                }
                _ => Cur::None,
            };
            continue;
        }
        let target = match cur {
            Cur::None => continue,
            Cur::Init => &mut out.init,
            Cur::Sample => &mut out.sample,
            Cur::Slider => &mut out.slider,
            Cur::Block => &mut out.block,
        };
        target.push_str(row);
        target.push('\n');
    }
    out
}

pub(crate) fn is_blank(s: &str) -> bool {
    s.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\n'))
}

/// A JamesDSP script sets its knobs' defaults in `@init` (`dB = -8;`), so a
/// knob's value is written there instead (first assignment of each).
pub fn with_values(init: &str, vars: &[String], values: &[f32]) -> String {
    let mut out = init.to_string();
    for (var, value) in vars.iter().zip(values) {
        if var.is_empty() {
            continue;
        }
        let pattern = format!(r"(^|[^A-Za-z0-9_.]){}\s*=\s*-?[0-9]+(\.[0-9]*)?\s*;", regex::escape(var));
        let Ok(re) = Regex::new(&pattern) else { continue };
        let replacement = format!("{var} = {};", fmt_g9(*value));
        out = re.replacen(&out, 1, |c: &regex::Captures| format!("{}{}", &c[1], replacement)).into_owned();
    }
    out
}

/// `%.9g`-style: enough digits to round-trip an f32, no trailing zeros.
fn fmt_g9(v: f32) -> String {
    let v = v as f64;
    let s = format!("{v:.9}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "desc: Simple gain\n//tags: gain utility\ndB:-8<-30,15,1>Volume\nslider2:mode=1<0,2,1{Off,Soft,Hard}>Mode\n\n@init\ndB = -8;\ngain = 10^(dB/20);\n@slider\ngain = 10^(dB/20);\n@sample\nspl0 *= gain;\nspl1 *= gain;\n";

    #[test]
    fn parses_knobs_and_header() {
        let info = parse(SCRIPT);
        assert_eq!(info.description.as_deref(), Some("Simple gain"));
        assert_eq!(info.tags, vec!["gain", "utility"]);
        assert!(info.has_slider && info.has_sample);
        assert_eq!(info.knobs.len(), 2);
        let k = &info.knobs[0];
        assert_eq!((k.variable.as_str(), k.name.as_str(), k.default, k.min, k.max, k.step), ("dB", "Volume", -8.0, -30.0, 15.0, Some(1.0)));
        let m = &info.knobs[1];
        assert_eq!(m.variable, "mode");
        assert_eq!(m.choices, vec!["Off", "Soft", "Hard"]);
        assert!(m.is_stepped());
        assert_eq!(m.snap(1.6), 2.0);
    }

    #[test]
    fn ignores_bad_ranges_and_knobs_inside_sections() {
        let info = parse("a:1<5,2>Bad\n@init\nb:1<0,2>Late\n");
        assert!(info.knobs.is_empty());
    }

    #[test]
    fn splits_sections_with_lines() {
        let s = split(SCRIPT);
        assert_eq!(s.init_line, 6);
        assert_eq!(s.slider_line, 9);
        assert_eq!(s.sample_line, 11);
        assert!(s.sample.contains("spl0 *= gain;"));
        assert!(s.block.is_empty());
    }

    #[test]
    fn writes_knob_values_into_init() {
        let out = with_values("dB = -8;\nxdB = 3;\n", &["dB".into()], &[-2.5]);
        assert!(out.starts_with("dB = -2.5;"), "{out}");
        assert!(out.contains("xdB = 3;"));
        let out = with_values("a=1; dB=4; dB=5;", &["dB".into()], &[7.0]);
        assert_eq!(out, "a=1; dB = 7; dB=5;");
    }
}
