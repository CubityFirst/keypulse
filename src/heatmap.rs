//! Click and hover heatmaps, one per display.
//!
//! The input hook reports where buttons went down and how long the pointer rested at each
//! position ([`Event`]). The sync thread bins those into a coarse grid per display
//! ([`Heatmap::record`]) and renders each grid into a live [`Pixels`] image the window shows.
//! [`Picture`] redraws those at the displays' own resolution, to save as a PNG.
//!
//! Heatmaps stay on this computer (`heatmap.json`); they are never uploaded. They hold
//! positions only, binned into cells, with no timing or order.

use std::collections::BTreeMap;

use rune::Pixels;
use serde::{Deserialize, Serialize};

/// Grid cells across every display; rows follow the display's aspect ratio.
const COLS: usize = 160;
/// A single rest longer than this counts as this long, so a pointer left alone while you're
/// away doesn't swamp the hover map.
pub const LINGER_CAP_MS: u32 = 60_000;
/// Blur radius (Gaussian sigma, in cells) when rendering each map.
const CLICK_SIGMA: f32 = 1.6;
const HOVER_SIGMA: f32 = 1.2;

/// What the input hook reports, in physical screen pixels of the virtual desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A mouse button went down here.
    Click { x: i32, y: i32 },
    /// The pointer rested here for `ms` before moving on.
    Dwell { x: i32, y: i32, ms: u32 },
}

/// A display's rectangle on the virtual desktop, in physical pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monitor {
    /// The OS device name (`\\.\DISPLAY1`).
    pub device: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub primary: bool,
}

impl Monitor {
    /// Grids are kept per display and resolution, so a resolution change starts a fresh map
    /// instead of stretching the old one.
    fn key(&self) -> String {
        format!("{}@{}x{}", self.device, self.w, self.h)
    }

    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }

    /// How far outside it `(x, y)` is, squared.
    fn distance(&self, x: i32, y: i32) -> i64 {
        let outside = |at: i32, start: i32, size: i32| (at - at.clamp(start, start + size.max(1) - 1)) as i64;
        outside(x, self.x, self.w).pow(2) + outside(y, self.y, self.h).pow(2)
    }
}

/// One of the two heatmaps: where buttons were pressed, or where the pointer rested.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layer {
    #[default]
    Clicks,
    Hover,
}

/// One display's counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    /// Button presses per cell, rows top first.
    pub clicks: Vec<u64>,
    /// Milliseconds the pointer rested in each cell.
    pub dwell_ms: Vec<u64>,
}

impl Grid {
    fn for_size(w: i32, h: i32) -> Self {
        let rows = ((COLS as f64 * h.max(1) as f64 / w.max(1) as f64).round() as usize).clamp(1, COLS * 4);
        Self { cols: COLS, rows, clicks: vec![0; COLS * rows], dwell_ms: vec![0; COLS * rows] }
    }

    fn is_valid(&self) -> bool {
        let n = self.cols.checked_mul(self.rows).unwrap_or(0);
        n > 0 && self.clicks.len() == n && self.dwell_ms.len() == n
    }

    fn cell(&self, m: &Monitor, x: i32, y: i32) -> usize {
        let cx = ((x - m.x) as i64 * self.cols as i64 / m.w.max(1) as i64).clamp(0, self.cols as i64 - 1);
        let cy = ((y - m.y) as i64 * self.rows as i64 / m.h.max(1) as i64).clamp(0, self.rows as i64 - 1);
        cy as usize * self.cols + cx as usize
    }

    fn clear(&mut self, layer: Layer) {
        match layer {
            Layer::Clicks => self.clicks.fill(0),
            Layer::Hover => self.dwell_ms.fill(0),
        }
    }
}

/// The contents of `heatmap.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HeatSaved {
    /// Grids by display and resolution ([`Monitor::key`]), including displays not connected now.
    pub displays: BTreeMap<String, Grid>,
}

impl HeatSaved {
    /// Zeroes one heatmap on every grid.
    pub fn clear(&mut self, layer: Layer) {
        self.displays.values_mut().for_each(|grid| grid.clear(layer));
    }
}

/// One display as the window draws it.
#[derive(Clone)]
pub struct Display {
    /// `1`, `2`, … numbered left to right, top to bottom.
    pub number: usize,
    pub primary: bool,
    /// `[x, y, w, h]` on the virtual desktop, in physical pixels.
    pub rect: [i32; 4],
    pub clicks: Pixels,
    pub hover: Pixels,
}

/// What the window needs to draw the heatmaps. The images update in place; the rest changes
/// only when displays are connected, moved or resized, or the totals change.
#[derive(Clone, Default)]
pub struct HeatView {
    pub displays: Vec<Display>,
    pub clicks: u64,
    pub dwell_ms: u64,
}

/// What [`HeatView::signature`] compares: each display's number, primary flag and rectangle,
/// the click total, and whole minutes of rests.
pub type HeatSignature = (Vec<(usize, bool, [i32; 4])>, u64, u64);

impl HeatView {
    /// Everything the window shows but the image contents, to tell whether it needs a new copy.
    /// Rest time is shown in whole minutes, so it's compared in whole minutes.
    pub fn signature(&self) -> HeatSignature {
        let displays = self.displays.iter().map(|d| (d.number, d.primary, d.rect)).collect();
        (displays, self.clicks, self.dwell_ms / 60_000)
    }
}

struct Layers {
    clicks: Pixels,
    hover: Pixels,
}

/// The grids for every display, the current display layout, and their rendered images.
/// Owned by the sync thread.
pub struct Heatmap {
    saved: HeatSaved,
    /// The displays connected now, each with its [`Monitor::key`], as every rest looks one up.
    monitors: Vec<(String, Monitor)>,
    images: BTreeMap<String, Layers>,
    /// Changed since the last save.
    unsaved: bool,
    /// Changed since the last render.
    stale: bool,
}

impl Heatmap {
    pub fn new(mut saved: HeatSaved) -> Self {
        saved.displays.retain(|_, grid| grid.is_valid());
        Self { saved, monitors: Vec::new(), images: BTreeMap::new(), unsaved: false, stale: true }
    }

    pub fn saved(&self) -> &HeatSaved {
        &self.saved
    }

    /// Swaps in the grids of a backup, keeping the displays connected now.
    pub fn replace(&mut self, saved: HeatSaved) {
        let monitors = std::mem::take(&mut self.monitors);
        self.saved = Self::new(saved).saved;
        self.set_monitors(monitors.into_iter().map(|(_, m)| m).collect());
        self.unsaved = true;
        self.stale = true;
    }

    /// Takes the unsaved flag: `true` if anything changed since the last call.
    pub fn take_unsaved(&mut self) -> bool {
        std::mem::take(&mut self.unsaved)
    }

    /// The save after [`Self::take_unsaved`] failed: there's still something to save.
    pub fn still_unsaved(&mut self) {
        self.unsaved = true;
    }

    pub fn is_stale(&self) -> bool {
        self.stale
    }

    /// Updates the display layout. Returns whether it changed.
    pub fn set_monitors(&mut self, mut monitors: Vec<Monitor>) -> bool {
        monitors.retain(|m| m.w > 0 && m.h > 0);
        monitors.sort_by_key(|m| (m.x, m.y));
        if monitors.iter().eq(self.monitors.iter().map(|(_, m)| m)) {
            return false;
        }
        self.monitors = monitors.into_iter().map(|m| (m.key(), m)).collect();
        for (key, m) in &self.monitors {
            self.saved.displays.entry(key.clone()).or_insert_with(|| Grid::for_size(m.w, m.h));
            self.images.entry(key.clone()).or_insert_with(|| Layers { clicks: Pixels::new(), hover: Pixels::new() });
        }
        self.stale = true;
        true
    }

    /// Bins one event into the grid of the display it happened on.
    pub fn record(&mut self, event: Event) {
        let (x, y) = match event {
            Event::Click { x, y } | Event::Dwell { x, y, .. } => (x, y),
        };
        // A pointer pushed against the edge of the desktop is reported just past it while it
        // moves, so a rest counts on the nearest display. Clicks are always reported on one.
        let on = self.monitors.iter().find(|(_, m)| m.contains(x, y));
        let nearest = || self.monitors.iter().min_by_key(|(_, m)| m.distance(x, y));
        let Some((key, monitor)) = on.or_else(|| nearest().filter(|_| matches!(event, Event::Dwell { .. }))) else { return };
        let Some(grid) = self.saved.displays.get_mut(key) else { return };
        let cell = grid.cell(monitor, x, y);
        match event {
            Event::Click { .. } => grid.clicks[cell] += 1,
            Event::Dwell { ms, .. } => grid.dwell_ms[cell] += ms.min(LINGER_CAP_MS) as u64,
        }
        self.unsaved = true;
        self.stale = true;
    }

    /// Zeroes one heatmap on every grid, including those of displays not connected now.
    pub fn clear(&mut self, layer: Layer) {
        self.saved.clear(layer);
        self.unsaved = true;
        self.stale = true;
    }

    /// Redraws the images of the connected displays and returns what the window shows.
    /// All displays share one scale, so a quiet display looks quiet next to a busy one.
    pub fn render(&mut self) -> HeatView {
        self.stale = false;
        let shown: Vec<(&Monitor, &Grid, &Layers)> = self
            .monitors
            .iter()
            .filter_map(|(key, m)| Some((m, self.saved.displays.get(key)?, self.images.get(key)?)))
            .collect();
        let clicks: Vec<Vec<f32>> = shown.iter().map(|(_, g, _)| blur_counts(&g.clicks, g.cols, g.rows, CLICK_SIGMA)).collect();
        let hover: Vec<Vec<f32>> = shown.iter().map(|(_, g, _)| blur_counts(&g.dwell_ms, g.cols, g.rows, HOVER_SIGMA)).collect();
        let (clicks_full, hover_full) = (full_strength(&clicks), full_strength(&hover));

        let mut view = HeatView::default();
        for (i, (m, grid, layers)) in shown.iter().enumerate() {
            let (w, h) = (grid.cols as u32, grid.rows as u32);
            layers.clicks.set(w, h, shade(&clicks[i], clicks_full));
            layers.hover.set(w, h, shade(&hover[i], hover_full));
            view.clicks += grid.clicks.iter().sum::<u64>();
            view.dwell_ms += grid.dwell_ms.iter().sum::<u64>();
            view.displays.push(Display {
                number: i + 1,
                primary: m.primary,
                rect: [m.x, m.y, m.w, m.h],
                clicks: layers.clicks.clone(),
                hover: layers.hover.clone(),
            });
        }
        view
    }
}

fn blur_counts(values: &[u64], cols: usize, rows: usize, sigma: f32) -> Vec<f32> {
    blur(&values.iter().map(|&v| v as f32).collect::<Vec<_>>(), cols, rows, sigma)
}

/// The heat drawn at full strength: the 99th percentile of the warm cells across `maps`, rather
/// than the hottest one, so a few tiny hotspots (a close button, the Start button) don't fade
/// out everything else.
fn full_strength(maps: &[Vec<f32>]) -> f32 {
    let mut warm: Vec<f32> = maps.iter().flatten().copied().filter(|&v| v > 0.0).collect();
    if warm.is_empty() {
        return 0.0;
    }
    let i = (warm.len() - 1) * 99 / 100;
    *warm.select_nth_unstable_by(i, f32::total_cmp).1
}

/// Shades blurred heat as a white RGBA image whose alpha is the heat, on a log curve so quieter
/// areas still show. The window tints it to suit the theme.
fn shade(heat: &[f32], full: f32) -> Vec<u8> {
    const K: f32 = 24.0;
    let mut rgba = Vec::with_capacity(heat.len() * 4);
    for &v in heat {
        let t = if full > 0.0 { (1.0 + K * (v / full).min(1.0)).ln() / (1.0 + K).ln() } else { 0.0 };
        rgba.extend_from_slice(&[255, 255, 255, (t.clamp(0.0, 1.0) * 235.0).round() as u8]);
    }
    rgba
}

/// Separable Gaussian blur. Weights are renormalised at the edges, so a hotspot against a
/// screen edge (a taskbar, a tab strip) keeps its strength.
fn blur(src: &[f32], cols: usize, rows: usize, sigma: f32) -> Vec<f32> {
    let r = (sigma * 3.0).ceil() as isize;
    let kernel: Vec<f32> = (-r..=r).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
    let pass = |src: &[f32], horizontal: bool| -> Vec<f32> {
        let mut out = vec![0.0; src.len()];
        for y in 0..rows as isize {
            for x in 0..cols as isize {
                let (mut acc, mut weight) = (0.0, 0.0);
                for (k, w) in (-r..=r).zip(&kernel) {
                    let (sx, sy) = if horizontal { (x + k, y) } else { (x, y + k) };
                    if sx >= 0 && sy >= 0 && sx < cols as isize && sy < rows as isize {
                        acc += src[sy as usize * cols + sx as usize] * w;
                        weight += w;
                    }
                }
                out[y as usize * cols + x as usize] = acc / weight;
            }
        }
        out
    };
    pass(&pass(src, true), false)
}

/// The rectangle around every display, `[x, y, w, h]` in physical pixels.
pub fn desktop_bounds(displays: &[Display]) -> Option<[i32; 4]> {
    let first = displays.first()?.rect;
    let (mut x0, mut y0, mut x1, mut y1) = (first[0], first[1], first[0] + first[2], first[1] + first[3]);
    for d in &displays[1..] {
        let [x, y, w, h] = d.rect;
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + w), y1.max(y + h));
    }
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1 - x0, y1 - y0])
}

/// The colours of a [`Picture`], as sRGB bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inks {
    /// Around displays that don't fill the picture between them.
    pub ground: [u8; 3],
    /// A display where nothing happened.
    pub display: [u8; 3],
    /// The outline of each display, when there's more than one.
    pub edge: [u8; 3],
    /// Full heat.
    pub heat: [u8; 3],
}

/// One heatmap at full size: a pixel of the picture for every pixel of the displays in it, laid
/// out as they're arranged.
#[derive(Clone)]
pub struct Picture {
    pub displays: Vec<Display>,
    pub layer: Layer,
    pub inks: Inks,
}

impl Picture {
    /// The outline's thickness in pixels, inside each display.
    const EDGE: usize = 3;

    /// Draws the heat as it is now and encodes it as a PNG. Slow (every pixel of every display),
    /// so call it off the UI and sync threads.
    pub fn png(&self) -> Result<Vec<u8>, String> {
        let (width, height, rgba) = self.draw()?;
        rune::encode_png_rgba8(width, height, &rgba).map_err(|err| err.to_string())
    }

    /// The picture as RGBA, rows top first, after its width and height.
    fn draw(&self) -> Result<(u32, u32, Vec<u8>), String> {
        let [left, top, width, height] = desktop_bounds(&self.displays).ok_or("no displays to draw")?;
        let (width, height) = (width as usize, height as usize);
        let [r, g, b] = self.inks.ground;
        let mut rgba = [r, g, b, 255].repeat(width * height);
        for d in &self.displays {
            let pixels = match self.layer {
                Layer::Clicks => &d.clicks,
                Layer::Hover => &d.hover,
            };
            let (cols, rows, heat) = pixels.to_rgba().ok_or("the heatmap isn't ready yet")?;
            let heat: Vec<f32> = heat.as_chunks::<4>().0.iter().map(|px| px[3] as f32 / 255.0).collect();
            let [x, y, w, h] = [d.rect[0] - left, d.rect[1] - top, d.rect[2], d.rect[3]].map(|v| v as usize);
            let edge = if self.displays.len() > 1 { Self::EDGE } else { 0 };
            let (across, down) = (cubic(cols as usize, w), cubic(rows as usize, h));
            for (py, (rows, weights)) in down.iter().enumerate() {
                let line: Vec<f32> = (0..cols as usize).map(|c| (0..4).map(|k| heat[rows[k] * cols as usize + c] * weights[k]).sum()).collect();
                let start = ((y + py) * width + x) * 4;
                for (px, (out, (cells, weights))) in rgba[start..start + w * 4].as_chunks_mut::<4>().0.iter_mut().zip(&across).enumerate() {
                    let on_edge = px < edge || py < edge || px + edge >= w || py + edge >= h;
                    let under = if on_edge { self.inks.edge } else { self.inks.display };
                    let level: f32 = (0..4).map(|k| line[cells[k]] * weights[k]).sum();
                    for c in 0..3 {
                        let (from, to) = (under[c] as f32, self.inks.heat[c] as f32);
                        out[c] = (from + (to - from) * level).round() as u8;
                    }
                }
            }
        }
        Ok((width as u32, height as u32, rgba))
    }
}

/// For each of `n` pixels along a side of `cells` cells, the four nearest cells and how much of
/// each to take: a cubic B-spline, which has no visible cell edges at any size.
fn cubic(cells: usize, n: usize) -> Vec<([usize; 4], [f32; 4])> {
    let at = |i: f32| i.clamp(0.0, cells as f32 - 1.0) as usize;
    (0..n)
        .map(|p| {
            let u = (p as f32 + 0.5) * cells as f32 / n as f32 - 0.5;
            let (i, f) = (u.floor(), u - u.floor());
            let weights = [(1.0 - f).powi(3), 3.0 * f.powi(3) - 6.0 * f * f + 4.0, -3.0 * f.powi(3) + 3.0 * f * f + 3.0 * f + 1.0, f.powi(3)];
            ([at(i - 1.0), at(i), at(i + 1.0), at(i + 2.0)], weights.map(|w| w / 6.0))
        })
        .collect()
}

/// Two displays of made-up activity, for headless renders (`--scene clicks`, `--scene hover`).
pub fn demo() -> HeatView {
    let mut heat = Heatmap::new(HeatSaved::default());
    heat.set_monitors(vec![
        Monitor { device: r"\\.\DISPLAY1".into(), x: 0, y: 0, w: 2560, h: 1440, primary: true },
        Monitor { device: r"\\.\DISPLAY2".into(), x: 2560, y: 180, w: 1920, h: 1080, primary: false },
    ]);
    // (x, y, spread, weight): tab strips, close buttons, taskbar, an editor and a chat.
    let spots: [(i32, i32, i32, u32); 10] = [
        (300, 20, 220, 40),
        (2530, 12, 10, 25),
        (40, 1420, 14, 30),
        (900, 1420, 260, 20),
        (1100, 600, 520, 6),
        (420, 300, 120, 12),
        (3400, 500, 380, 8),
        (4300, 1180, 70, 18),
        (2700, 220, 40, 14),
        (1600, 900, 300, 5),
    ];
    let mut seed = 0x2545_f491_u32;
    let mut rand = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32
    };
    for &(cx, cy, spread, weight) in &spots {
        for _ in 0..weight * 40 {
            // Sum of uniforms: a cheap bell curve around the spot.
            let dx = ((rand() + rand() + rand()) / 1.5 - 1.0) * spread as f32;
            let dy = ((rand() + rand() + rand()) / 1.5 - 1.0) * spread as f32 * 0.6;
            let (x, y) = (cx + dx as i32, cy + dy as i32);
            heat.record(Event::Click { x, y });
            heat.record(Event::Dwell { x, y, ms: (rand() * 4000.0) as u32 });
        }
    }
    heat.render()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_displays() -> Vec<Monitor> {
        vec![
            Monitor { device: "B".into(), x: 1920, y: 0, w: 1280, h: 1024, primary: false },
            Monitor { device: "A".into(), x: 0, y: 0, w: 1920, h: 1080, primary: true },
        ]
    }

    #[test]
    fn events_land_on_the_right_display_and_cell() {
        let mut heat = Heatmap::new(HeatSaved::default());
        assert!(heat.set_monitors(two_displays()));
        assert!(!heat.set_monitors(two_displays()), "same layout is not a change");

        heat.record(Event::Click { x: 0, y: 0 });
        heat.record(Event::Click { x: 1919, y: 1079 });
        heat.record(Event::Click { x: 1920, y: 0 });
        heat.record(Event::Click { x: -5, y: 10 }); // off every display: dropped
        heat.record(Event::Dwell { x: 1925, y: 5, ms: 900_000 }); // cells are 8 px wide here

        heat.record(Event::Dwell { x: 3206, y: 1030, ms: 40 }); // pushed past the bottom right corner

        let a = &heat.saved().displays["A@1920x1080"];
        assert_eq!((a.cols, a.rows), (160, 90));
        assert_eq!(a.clicks[0], 1);
        assert_eq!(a.clicks[a.clicks.len() - 1], 1);
        let b = &heat.saved().displays["B@1280x1024"];
        assert_eq!(b.rows, 128);
        assert_eq!(b.clicks[0], 1);
        assert_eq!(b.dwell_ms[0], LINGER_CAP_MS as u64, "long rests are capped");
        assert_eq!(b.dwell_ms[b.dwell_ms.len() - 1], 40);
        assert!(heat.take_unsaved());
        assert!(!heat.take_unsaved());
    }

    #[test]
    fn render_numbers_displays_left_to_right() {
        let mut heat = Heatmap::new(HeatSaved::default());
        heat.set_monitors(two_displays());
        heat.record(Event::Click { x: 100, y: 100 });
        let view = heat.render();
        assert!(!heat.is_stale());
        assert_eq!(view.displays.len(), 2);
        assert_eq!(view.displays[0].rect, [0, 0, 1920, 1080]);
        assert!(view.displays[0].primary);
        assert_eq!(view.clicks, 1);
        let (w, h) = view.displays[0].clicks.size();
        assert_eq!((w, h), (160, 90));
    }

    #[test]
    fn render_peaks_at_the_hottest_cell_and_blurs_around_it() {
        let mut values = vec![0u64; 9 * 9];
        values[4 * 9 + 4] = 10;
        let heat = blur_counts(&values, 9, 9, 1.2);
        let rgba = shade(&heat, full_strength(std::slice::from_ref(&heat)));
        let alpha = |x: usize, y: usize| rgba[(y * 9 + x) * 4 + 3];
        assert_eq!(alpha(4, 4), 235);
        // The top 1% saturates; beyond it the heat falls off with distance.
        assert!(alpha(4, 4) > alpha(6, 4) && alpha(6, 4) > alpha(8, 4));
        assert_eq!(full_strength(&[vec![0.0; 4]]), 0.0);
        assert_eq!(shade(&[0.0; 4], 0.0)[3], 0, "an empty map is transparent");
    }

    #[test]
    fn displays_share_one_scale() {
        let mut heat = Heatmap::new(HeatSaved::default());
        heat.set_monitors(two_displays());
        for _ in 0..50 {
            heat.record(Event::Click { x: 960, y: 540 }); // display A: busy
        }
        heat.record(Event::Click { x: 2560, y: 512 }); // display B: one click
        let view = heat.render();
        let peak = |p: &Pixels| p.to_rgba().unwrap().2.chunks(4).map(|px| px[3]).max().unwrap();
        assert!(peak(&view.displays[0].clicks) > peak(&view.displays[1].clicks));
    }

    #[test]
    fn desktop_bounds_cover_every_display() {
        assert_eq!(desktop_bounds(&demo().displays), Some([0, 0, 4480, 1440]));
        assert_eq!(desktop_bounds(&[]), None);
    }

    #[test]
    fn pictures_are_full_size_and_put_heat_where_it_happened() {
        let mut heat = Heatmap::new(HeatSaved::default());
        heat.set_monitors(vec![
            Monitor { device: "A".into(), x: -320, y: 0, w: 320, h: 180, primary: false },
            Monitor { device: "B".into(), x: 0, y: 60, w: 640, h: 360, primary: true },
        ]);
        heat.record(Event::Click { x: 480, y: 150 });
        let displays = heat.render().displays;
        let inks = Inks { ground: [0; 3], display: [20; 3], edge: [40; 3], heat: [250; 3] };
        let draw = |displays: Vec<Display>, layer| {
            let (w, h, rgba) = Picture { displays, layer, inks }.draw().unwrap();
            (w, h, move |x: u32, y: u32| rgba[((y * w + x) * 4) as usize])
        };

        let (w, h, at) = draw(displays.clone(), Layer::Clicks);
        assert_eq!((w, h), (960, 420), "everything between the displays' outer edges");
        assert_eq!(at(100, 300), 0, "below the short display");
        assert_eq!(at(100, 100), 20, "a display nobody clicked");
        assert_eq!(at(320, 200), 40, "the edge between displays");
        assert!(at(320 + 480, 150) > 200, "the click");

        let (w, h, at) = draw(vec![displays[1].clone()], Layer::Clicks);
        assert_eq!((w, h), (640, 360));
        assert!(at(480, 90) > 200, "the click, from its own display's corner");
        assert_eq!(at(0, 0), 20, "no outline around a display on its own");

        let (_, _, at) = draw(vec![displays[1].clone()], Layer::Hover);
        assert_eq!(at(480, 90), 20, "clicks aren't on the hover picture");
    }

    #[test]
    fn counts_follow_each_display_as_the_layout_changes() {
        let at = |device: &str, x, w, h| Monitor { device: device.into(), x, y: 0, w, h, primary: x == 0 };
        let count = |heat: &Heatmap| heat.saved().displays.iter().map(|(key, g)| (key.clone(), g.clicks.iter().sum(), g.dwell_ms.iter().sum())).collect::<Vec<(String, u64, u64)>>();
        // A click on whatever is at the left, and a rest just past the right edge of the desktop.
        let both = |heat: &mut Heatmap| {
            heat.record(Event::Click { x: 0, y: 0 });
            heat.record(Event::Dwell { x: 5_000, y: 0, ms: 1 });
        };
        let mut heat = Heatmap::new(HeatSaved::default());
        both(&mut heat); // before the displays are known: nowhere to count it
        heat.set_monitors(vec![at("A", 0, 1920, 1080), at("B", 1920, 1920, 1080)]);
        both(&mut heat);
        assert_eq!(count(&heat), [("A@1920x1080".into(), 1, 0), ("B@1920x1080".into(), 0, 1)]);
        heat.set_monitors(vec![at("B", 0, 1920, 1080), at("A", 1920, 1920, 1080)]); // moved past each other
        both(&mut heat);
        assert_eq!(count(&heat), [("A@1920x1080".into(), 1, 1), ("B@1920x1080".into(), 1, 1)]);
        heat.set_monitors(vec![at("B", 0, 1280, 720), at("C", 1280, 1920, 1080)]); // resized, and swapped for another
        both(&mut heat);
        let (a, b) = (("A@1920x1080".to_owned(), 1, 1), ("B@1920x1080".to_owned(), 1, 1));
        assert_eq!(count(&heat), [a.clone(), ("B@1280x720".into(), 1, 0), b.clone(), ("C@1920x1080".into(), 0, 1)]);
        let backup = heat.saved().clone();
        heat.set_monitors(vec![at("A", 0, 1920, 1080)]); // back as it was, alone
        both(&mut heat);
        assert_eq!(count(&heat)[0], ("A@1920x1080".into(), 2, 2));

        // A backup from before: the display connected now carries on from there.
        heat.replace(backup);
        both(&mut heat);
        assert_eq!((count(&heat)[0].clone(), heat.saved().displays.len()), (("A@1920x1080".into(), 2, 2), 4));
        // One that never saw it.
        heat.replace(HeatSaved::default());
        both(&mut heat);
        assert_eq!(count(&heat), [a]);
        heat.clear(Layer::Clicks);
        both(&mut heat);
        assert_eq!(count(&heat), [("A@1920x1080".into(), 1, 2)]);
        let view = heat.render();
        assert_eq!((view.displays.len(), view.clicks, view.dwell_ms), (1, 1, 2));
    }

    #[test]
    fn clear_and_invalid_grids() {
        let mut saved = HeatSaved::default();
        saved.displays.insert("broken".into(), Grid { cols: 4, rows: 4, clicks: vec![1], dwell_ms: vec![] });
        let mut heat = Heatmap::new(saved);
        assert!(heat.saved().displays.is_empty(), "malformed grids are dropped on load");
        heat.set_monitors(two_displays());
        heat.record(Event::Click { x: 10, y: 10 });
        heat.record(Event::Dwell { x: 10, y: 10, ms: 2_000 });
        heat.clear(Layer::Clicks);
        let view = heat.render();
        assert_eq!(view.clicks, 0);
        assert_eq!(view.dwell_ms, 2_000, "clearing clicks keeps the hover heatmap");
        heat.clear(Layer::Hover);
        assert_eq!(heat.render().dwell_ms, 0);
    }
}
