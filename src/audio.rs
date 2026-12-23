use std::process::Command;

pub const DEFAULT_SINK: &str = "@DEFAULT_AUDIO_SINK@";
pub const DEFAULT_SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";

#[derive(Clone, Copy, Debug)]
pub struct VolumeState {
    pub level: f64,
    pub muted: bool,
}

pub fn read_volume(target: &str) -> Option<VolumeState> {
    let out = Command::new("wpctl")
        .args(["get-volume", target])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let rest = text.split_once("Volume:")?.1;
    let muted = rest.contains("[MUTED]");
    let level = rest.split_whitespace().next()?.parse::<f64>().ok()?;
    Some(VolumeState { level, muted })
}

pub fn sink_icon(level: f64, muted: bool) -> &'static str {
    if muted {
        "󰖁"
    } else if level < 0.34 {
        "󰕿"
    } else if level < 0.67 {
        "󰖀"
    } else {
        "󰕾"
    }
}

pub fn mic_icon(muted: bool) -> &'static str {
    if muted {
        "󰍭"
    } else {
        "󰍬"
    }
}
