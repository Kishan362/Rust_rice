use chrono::{Datelike, Duration as ChronoDuration, Local, Months, NaiveDate};
use gtk4::prelude::*;
use gtk4::{
    glib, Align, Box as GtkBox, Button, Grid, Label, Orientation, ProgressBar, Separator,
};
use std::cell::{Cell, RefCell};
use std::process::Command;
use std::rc::Rc;
use std::time::Instant;

#[derive(Clone)]
struct BarRow {
    bar: ProgressBar,
    value: Label,
}

#[derive(Clone)]
pub struct VitalsPanel {
    pub widget: GtkBox,
    set_active: Rc<dyn Fn(bool)>,
}

impl VitalsPanel {
    pub fn set_active(&self, active: bool) {
        (self.set_active)(active);
    }
}

fn label(text: &str, class: &str) -> Label {
    let l = Label::new(Some(text));
    l.add_css_class(class);
    l
}

fn add_bar_row(grid: &Grid, row: i32, icon: &str, name: &str) -> BarRow {
    let icon_l = label(icon, "vital-icon");
    let name_l = label(name, "vital-name");
    name_l.set_xalign(0.0);
    name_l.set_width_chars(9);

    let bar = ProgressBar::new();
    bar.add_css_class("vital-bar");
    bar.set_valign(Align::Center);
    bar.set_hexpand(true);
    bar.set_size_request(140, -1);

    let value = label("", "vital-value");
    value.set_xalign(1.0);
    value.set_width_chars(21);

    grid.attach(&icon_l, 0, row, 1, 1);
    grid.attach(&name_l, 1, row, 1, 1);
    grid.attach(&bar, 2, row, 1, 1);
    grid.attach(&value, 3, row, 1, 1);
    BarRow { bar, value }
}

fn add_text_row(grid: &Grid, row: i32, icon: &str, name: &str) -> Label {
    let icon_l = label(icon, "vital-icon");
    let name_l = label(name, "vital-name");
    name_l.set_xalign(0.0);
    name_l.set_width_chars(9);

    let value = label("", "vital-value");
    value.set_xalign(1.0);
    value.set_width_chars(21);
    value.set_hexpand(true);

    grid.attach(&icon_l, 0, row, 1, 1);
    grid.attach(&name_l, 1, row, 1, 1);
    grid.attach(&value, 2, row, 2, 1);
    value
}

#[derive(Default)]
struct Samples {
    cpu_total: u64,
    cpu_idle: u64,
    net_rx: u64,
    net_tx: u64,
    net_at: Option<Instant>,
}

fn cpu_sample() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    let line = text.lines().next()?;
    let vals: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|v| v.parse().ok())
        .collect();
    if vals.len() < 4 {
        return None;
    }
    let idle = vals[3] + vals.get(4).copied().unwrap_or(0);
    Some((vals.iter().sum(), idle))
}

fn net_sample() -> (u64, u64) {
    let text = std::fs::read_to_string("/proc/net/dev").unwrap_or_default();
    let mut rx = 0u64;
    let mut tx = 0u64;
    for line in text.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        if iface.trim() == "lo" {
            continue;
        }
        let vals: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        if vals.len() >= 9 {
            rx += vals[0];
            tx += vals[8];
        }
    }
    (rx, tx)
}

fn meminfo() -> (u64, u64, u64, u64) {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let (mut total, mut avail, mut swap_total, mut swap_free) = (0, 0, 0, 0);
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let key = it.next().unwrap_or("");
        let val: u64 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        match key {
            "MemTotal:" => total = val,
            "MemAvailable:" => avail = val,
            "SwapTotal:" => swap_total = val,
            "SwapFree:" => swap_free = val,
            _ => {}
        }
    }
    (total, avail, swap_total, swap_free)
}

fn max_temp() -> Option<f64> {
    let dir = std::fs::read_dir("/sys/class/thermal").ok()?;
    let mut max = None::<f64>;
    for entry in dir.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with("thermal_zone")
        {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(entry.path().join("temp")) else {
            continue;
        };
        let Ok(milli) = raw.trim().parse::<f64>() else {
            continue;
        };
        let c = milli / 1000.0;
        if c > 0.0 && c < 150.0 {
            max = Some(max.map_or(c, |m: f64| m.max(c)));
        }
    }
    max
}

fn disk_usage() -> Option<(u64, u64)> {
    let out = Command::new("df").args(["-B1", "/"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().last()?;
    let mut f = line.split_whitespace();
    let _fs = f.next()?;
    let total: u64 = f.next()?.parse().ok()?;
    let used: u64 = f.next()?.parse().ok()?;
    Some((used, total))
}

fn load_and_tasks() -> (String, String) {
    let text = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let f: Vec<&str> = text.split_whitespace().collect();
    let load = format!(
        "{} {} {}",
        f.first().unwrap_or(&"?"),
        f.get(1).unwrap_or(&"?"),
        f.get(2).unwrap_or(&"?")
    );
    let tasks = f
        .get(3)
        .map(|s| s.replace('/', " / "))
        .unwrap_or_else(|| "?".into());
    (load, tasks)
}

fn uptime() -> String {
    let text = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
    let secs = text
        .split_whitespace()
        .next()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0) as u64;
    let d = secs / 86_400;
    let h = (secs % 86_400) / 3_600;
    let m = (secs % 3_600) / 60;
    if d > 0 {
        format!("{d}d {h:02}:{m:02}")
    } else {
        format!("{h}h {m:02}m")
    }
}

fn battery() -> Option<(u8, String)> {
    let base = std::path::Path::new("/sys/class/power_supply");
    for entry in std::fs::read_dir(base).ok()?.flatten() {
        let p = entry.path();
        let kind = std::fs::read_to_string(p.join("type")).unwrap_or_default();
        if kind.trim() != "Battery" {
            continue;
        }
        let cap: u8 = std::fs::read_to_string(p.join("capacity"))
            .ok()?
            .trim()
            .parse()
            .ok()?;
        let status = std::fs::read_to_string(p.join("status"))
            .unwrap_or_default()
            .trim()
            .to_string();
        return Some((cap, status));
    }
    None
}

fn gib(kb: u64) -> f64 {
    kb as f64 / 1024.0 / 1024.0
}

fn rate(bytes_per_s: f64) -> String {
    if bytes_per_s >= 1024.0 * 1024.0 {
        format!("{:.1}M/s", bytes_per_s / 1024.0 / 1024.0)
    } else if bytes_per_s >= 1024.0 {
        format!("{:.0}K/s", bytes_per_s / 1024.0)
    } else {
        format!("{bytes_per_s:.0}B/s")
    }
}

fn set_severity(target: &Label, level: u8) {
    target.remove_css_class("vital-warn");
    target.remove_css_class("vital-crit");
    match level {
        1 => target.add_css_class("vital-warn"),
        2 => target.add_css_class("vital-crit"),
        _ => {}
    }
}

fn rebuild_calendar(days: &Grid, title: &Label, first: NaiveDate, today: NaiveDate) {
    title.set_text(&first.format("%B %Y").to_string());
    while let Some(c) = days.first_child() {
        days.remove(&c);
    }
    let offset = first.weekday().num_days_from_monday() as i64;
    let start = first - ChronoDuration::days(offset);
    for i in 0..42 {
        let date = start + ChronoDuration::days(i);
        let l = Label::new(Some(&date.day().to_string()));
        l.add_css_class("cal-day");
        if date.month() != first.month() {
            l.add_css_class("cal-other");
        }
        if date == today {
            l.add_css_class("cal-today");
        }
        l.set_halign(Align::Center);
        l.set_valign(Align::Center);
        days.attach(&l, (i % 7) as i32, (i / 7) as i32, 1, 1);
    }
}

fn build_calendar() -> GtkBox {
    let cal = GtkBox::new(Orientation::Vertical, 6);
    cal.set_size_request(230, -1);
    cal.add_css_class("calendar");

    let header = GtkBox::new(Orientation::Horizontal, 4);
    let prev = Button::with_label("‹");
    prev.add_css_class("cal-nav");
    let title = Label::new(None);
    title.add_css_class("cal-title");
    title.set_hexpand(true);
    title.set_halign(Align::Center);
    let next = Button::with_label("›");
    next.add_css_class("cal-nav");
    header.append(&prev);
    header.append(&title);
    header.append(&next);
    cal.append(&header);

    let weekdays = Grid::new();
    weekdays.set_column_homogeneous(true);
    for (i, d) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"]
        .iter()
        .enumerate()
    {
        let l = Label::new(Some(d));
        l.add_css_class("cal-weekday");
        l.set_halign(Align::Center);
        weekdays.attach(&l, i as i32, 0, 1, 1);
    }
    cal.append(&weekdays);

    let days = Grid::new();
    days.set_column_homogeneous(true);
    days.set_row_homogeneous(true);
    days.set_row_spacing(2);
    days.set_column_spacing(2);
    cal.append(&days);

    let today = Local::now().date_naive();
    let first = today.with_day(1).unwrap();
    let view = Rc::new(RefCell::new(first));
    rebuild_calendar(&days, &title, first, today);

    {
        let view = view.clone();
        let days = days.clone();
        let title = title.clone();
        prev.connect_clicked(move |_| {
            let mut v = view.borrow_mut();
            if let Some(m) = v.checked_sub_months(Months::new(1)) {
                *v = m;
                rebuild_calendar(&days, &title, m, today);
            }
        });
    }
    {
        let view = view.clone();
        let days = days.clone();
        let title = title.clone();
        next.connect_clicked(move |_| {
            let mut v = view.borrow_mut();
            if let Some(m) = v.checked_add_months(Months::new(1)) {
                *v = m;
                rebuild_calendar(&days, &title, m, today);
            }
        });
    }

    cal
}

pub fn build() -> VitalsPanel {
    let panel = GtkBox::new(Orientation::Horizontal, 14);
    panel.add_css_class("vitals-panel");
    panel.set_size_request(720, -1);

    let calendar = build_calendar();
    panel.append(&calendar);
    panel.append(&Separator::new(Orientation::Vertical));

    let vitals_col = GtkBox::new(Orientation::Vertical, 0);
    vitals_col.set_hexpand(true);
    let grid = Grid::builder()
        .row_spacing(7)
        .column_spacing(10)
        .hexpand(true)
        .build();
    vitals_col.append(&grid);
    panel.append(&vitals_col);

    let cpu = add_bar_row(&grid, 0, "󰻠", "CPU");
    let mem = add_bar_row(&grid, 1, "󰍛", "Memory");
    let swap = add_bar_row(&grid, 2, "󰓦", "Swap");
    let disk = add_bar_row(&grid, 3, "󰋊", "Disk /");
    let net = add_text_row(&grid, 4, "󰖟", "Network");
    let load = add_text_row(&grid, 5, "󰓅", "Load");
    let tasks = add_text_row(&grid, 6, "󰙅", "Tasks");
    let up = add_text_row(&grid, 7, "󰔚", "Uptime");
    let batt = add_text_row(&grid, 8, "󰁹", "Battery");

    let samples = Rc::new(RefCell::new(Samples::default()));
    {
        let mut st = samples.borrow_mut();
        if let Some((total, idle)) = cpu_sample() {
            st.cpu_total = total;
            st.cpu_idle = idle;
        }
        let (rx, tx) = net_sample();
        st.net_rx = rx;
        st.net_tx = tx;
        st.net_at = Some(Instant::now());
    }

    let active = Rc::new(Cell::new(false));
    let ticks = Rc::new(Cell::new(0u64));
    let disk_cache: Rc<Cell<Option<(u64, u64)>>> = Rc::new(Cell::new(None));
    let disk_in_flight: Rc<Cell<bool>> = Rc::new(Cell::new(false));

    let update: Rc<dyn Fn()> = {
        let samples = samples.clone();
        let active = active.clone();
        let ticks = ticks.clone();
        let disk_cache = disk_cache.clone();
        let disk_in_flight = disk_in_flight.clone();
        Rc::new(move || {
            let mut st = samples.borrow_mut();

            // CPU usage since the previous tick.
            let mut cpu_pct = None;
            if let Some((total, idle)) = cpu_sample() {
                let dt = total.saturating_sub(st.cpu_total);
                let di = idle.saturating_sub(st.cpu_idle);
                if dt > 0 {
                    cpu_pct = Some((100.0 * (1.0 - di as f64 / dt as f64)).clamp(0.0, 100.0));
                }
                st.cpu_total = total;
                st.cpu_idle = idle;
            }

            // Network bytes/second since the previous tick.
            let (rx, tx) = net_sample();
            let now = Instant::now();
            let (rx_rate, tx_rate) = match st.net_at {
                Some(at) => {
                    let secs = now.duration_since(at).as_secs_f64().max(0.001);
                    (
                        rx.saturating_sub(st.net_rx) as f64 / secs,
                        tx.saturating_sub(st.net_tx) as f64 / secs,
                    )
                }
                None => (0.0, 0.0),
            };
            st.net_rx = rx;
            st.net_tx = tx;
            st.net_at = Some(now);
            drop(st);

            if !active.get() {
                return;
            }

            let (total, avail, swap_total, swap_free) = meminfo();
            let used = total.saturating_sub(avail);
            let mem_frac = if total > 0 {
                used as f64 / total as f64
            } else {
                0.0
            };
            mem.bar.set_fraction(mem_frac);
            mem.value
                .set_text(&format!("{:.1}/{:.1} GiB", gib(used), gib(total)));
            set_severity(
                &mem.value,
                if mem_frac >= 0.90 {
                    2
                } else if mem_frac >= 0.75 {
                    1
                } else {
                    0
                },
            );

            let swap_used = swap_total.saturating_sub(swap_free);
            if swap_total > 0 {
                let frac = swap_used as f64 / swap_total as f64;
                swap.bar.set_fraction(frac);
                swap.value.set_text(&format!(
                    "{:.1}/{:.1} GiB",
                    gib(swap_used),
                    gib(swap_total)
                ));
                set_severity(
                    &swap.value,
                    if frac >= 0.90 {
                        2
                    } else if frac >= 0.75 {
                        1
                    } else {
                        0
                    },
                );
            } else {
                swap.bar.set_fraction(0.0);
                swap.value.set_text("none");
                set_severity(&swap.value, 0);
            }

            let temp = max_temp();
            let cpu_text = match (cpu_pct, temp) {
                (Some(p), Some(t)) => format!("{p:.0}% · {t:.0}°C"),
                (Some(p), None) => format!("{p:.0}%"),
                (None, Some(t)) => format!("— · {t:.0}°C"),
                (None, None) => "—".into(),
            };
            if let Some(p) = cpu_pct {
                cpu.bar.set_fraction(p / 100.0);
            }
            cpu.value.set_text(&cpu_text);
            set_severity(
                &cpu.value,
                match temp {
                    Some(t) if t >= 85.0 => 2,
                    Some(t) if t >= 70.0 => 1,
                    _ => 0,
                },
            );

            ticks.set(ticks.get() + 1);
            if (disk_cache.get().is_none() || ticks.get() % 5 == 0) && !disk_in_flight.get() {
                disk_in_flight.set(true);
                let (tx, rx) = std::sync::mpsc::channel::<Option<(u64, u64)>>();
                std::thread::spawn(move || {
                    let _ = tx.send(disk_usage());
                });
                let disk_cache_t = disk_cache.clone();
                let disk_in_flight_t = disk_in_flight.clone();
                let disk_row_t = disk.clone();
                glib::timeout_add_local(std::time::Duration::from_millis(30), move || {
                    match rx.try_recv() {
                        Ok(res) => {
                            disk_in_flight_t.set(false);
                            if let Some((d_used, d_total)) = res {
                                disk_cache_t.set(Some((d_used, d_total)));
                                let frac = d_used as f64 / d_total as f64;
                                disk_row_t.bar.set_fraction(frac);
                                disk_row_t.value.set_text(&format!(
                                    "{:.0}% {:.0}/{:.0} GiB",
                                    frac * 100.0,
                                    d_used as f64 / 1024.0 / 1024.0 / 1024.0,
                                    d_total as f64 / 1024.0 / 1024.0 / 1024.0
                                ));
                                set_severity(
                                    &disk_row_t.value,
                                    if frac >= 0.90 {
                                        2
                                    } else if frac >= 0.75 {
                                        1
                                    } else {
                                        0
                                    },
                                );
                            }
                            glib::ControlFlow::Break
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            disk_in_flight_t.set(false);
                            glib::ControlFlow::Break
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                    }
                });
            }
            if let Some((d_used, d_total)) = disk_cache.get() {
                let frac = d_used as f64 / d_total as f64;
                disk.bar.set_fraction(frac);
                disk.value.set_text(&format!(
                    "{:.0}% {:.0}/{:.0} GiB",
                    frac * 100.0,
                    d_used as f64 / 1024.0 / 1024.0 / 1024.0,
                    d_total as f64 / 1024.0 / 1024.0 / 1024.0
                ));
                set_severity(
                    &disk.value,
                    if frac >= 0.90 {
                        2
                    } else if frac >= 0.75 {
                        1
                    } else {
                        0
                    },
                );
            }

            net.set_text(&format!(
                "↓ {}  ↑ {}",
                rate(rx_rate),
                rate(tx_rate)
            ));

            let (load_text, tasks_text) = load_and_tasks();
            load.set_text(&load_text);
            tasks.set_text(&tasks_text);
            up.set_text(&uptime());

            match battery() {
                Some((cap, status)) => {
                    batt.set_text(&format!("{cap}% · {status}"));
                    let charging = status.eq_ignore_ascii_case("Charging")
                        || status.eq_ignore_ascii_case("Full");
                    set_severity(
                        &batt,
                        if charging {
                            0
                        } else if cap <= 15 {
                            2
                        } else if cap <= 30 {
                            1
                        } else {
                            0
                        },
                    );
                }
                None => {
                    batt.set_text("No battery");
                    set_severity(&batt, 0);
                }
            }
        })
    };

    {
        let update = update.clone();
        glib::timeout_add_seconds_local(1, move || {
            update();
            glib::ControlFlow::Continue
        });
    }

    let set_active: Rc<dyn Fn(bool)> = {
        let active = active.clone();
        let update = update.clone();
        Rc::new(move |on: bool| {
            let was = active.get();
            active.set(on);
            if on && !was {
                update();
            }
        })
    };

    VitalsPanel {
        widget: panel,
        set_active,
    }
}
