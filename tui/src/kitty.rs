//! Kitty graphics with Unicode placeholders: each image is transmitted once as a virtual
//! placement, then drawn by ordinary text cells, so it scrolls and redraws with the TUI.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder as _, RgbaImage};

use crate::images::{self, Image};

// Terminals silently drop old images past a memory limit (Rex keeps about 128 MB), so free ours first.
const BUDGET: usize = 96 << 20;

struct Placed {
    key: (String, usize, usize),
    bytes: usize,
    used: u64,
}

struct State {
    pending: Vec<String>,
    ids: HashMap<(String, usize, usize), u32>,
    next_id: u32,
    images: HashMap<u32, Placed>,
    bytes: usize,
    budget: usize,
    // Images used in the current frame are never freed.
    tick: u64,
    // Lets views holding placeholders know to re-render.
    evictions: u64,
}

impl Default for State {
    fn default() -> Self {
        State {
            pending: Vec::new(),
            ids: HashMap::new(),
            next_id: 1,
            images: HashMap::new(),
            bytes: 0,
            budget: BUDGET,
            tick: 0,
            evictions: 0,
        }
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// Drains the queued transmissions; write them before the frame that uses them.
pub fn take_pending() -> String {
    STATE.with_borrow_mut(|s| std::mem::take(&mut s.pending).concat())
}

pub fn begin_frame() {
    STATE.with_borrow_mut(|s| s.tick += 1);
}

pub fn evictions() -> u64 {
    STATE.with_borrow(|s| s.evictions)
}

/// Deletes every image we transmitted; write on exit.
pub fn free_all_sequence() -> Option<&'static str> {
    let sent = STATE.with_borrow(|s| s.next_id > 1);
    (images::kitty_enabled() && sent).then_some(FREE_ALL)
}

pub const FREE_ALL: &str = "\x1b_Ga=d,d=A,q=2\x1b\\";
/// Whether any image went to the terminal; what a signal handler can read.
pub static SENT: AtomicBool = AtomicBool::new(false);

/// Forgets what the terminal holds, so each image is sent again when next drawn.
pub fn forget() {
    STATE.with_borrow_mut(|s| {
        s.ids.clear();
        s.images.clear();
        s.bytes = 0;
        s.pending.clear();
    });
}

/// Placeholder rows for `img` in at most `max_cols` x `max_rows` cells, queueing the transmission the first time.
pub fn image_lines(key: &str, img: &Image, max_cols: usize, max_rows: usize) -> Vec<String> {
    let (cell_w, cell_h) = images::cell_px();
    let (w, h) = (img.rgba.width() as usize, img.rgba.height() as usize);
    if w == 0 || h == 0 {
        return Vec::new();
    }
    // The protocol can't address cells past the diacritics table.
    let limit = DIACRITICS.len();
    let max_rows = max_rows.clamp(1, limit);
    let mut cols = images::image_cols(img, max_cols).min(limit);
    let mut rows = (h * cols * cell_w / w).div_ceil(cell_h).max(1);
    if rows > max_rows {
        rows = max_rows;
        cols = (w * rows * cell_h / (h * cell_w)).clamp(1, limit);
    }

    let id = STATE.with_borrow_mut(|s| s.place(key, img, cols, rows));
    let color = format!(
        "\x1b[38;2;{};{};{}m",
        (id >> 16) & 0xff,
        (id >> 8) & 0xff,
        id & 0xff
    );
    (0..rows)
        .map(|r| {
            let mut line = color.clone();
            for &col in &DIACRITICS[..cols] {
                line.push('\u{10EEEE}');
                line.push(DIACRITICS[r]);
                line.push(col);
            }
            line.push_str("\x1b[0m");
            line
        })
        .collect()
}

impl State {
    fn place(&mut self, key: &str, img: &Image, cols: usize, rows: usize) -> u32 {
        let size_key = (key.to_string(), cols, rows);
        if let Some(&id) = self.ids.get(&size_key) {
            if let Some(p) = self.images.get_mut(&id) {
                p.used = self.tick;
            }
            return id;
        }
        let id = self.next_id;
        self.next_id += 1;
        SENT.store(true, Ordering::Relaxed);
        let (w, h) = img.rgba.dimensions();
        let mut bytes = w as usize * h as usize * 4 * (1 + img.frames.len());
        let fallback;
        let mut data = img.kitty_b64.as_str();
        if data.is_empty() {
            let (cell_w, cell_h) = images::cell_px();
            let tw = (cols * cell_w).min(w as usize) as u32;
            let th = (rows * cell_h).min(h as usize) as u32;
            fallback = encode(&images::resample(&img.rgba, tw, th));
            data = &fallback;
            bytes = tw as usize * th as usize * 4;
        }
        self.free(bytes);
        self.ids.insert(size_key.clone(), id);
        self.images.insert(
            id,
            Placed {
                key: size_key,
                bytes,
                used: self.tick,
            },
        );
        self.bytes += bytes;
        self.pending.push(transmit(id, data, cols, rows));
        if !img.frames.is_empty() && !img.kitty_b64.is_empty() {
            self.pending.push(animation(id, img));
        }
        id
    }

    /// Deletes least recently used images until `need` more bytes fit the budget.
    fn free(&mut self, need: usize) {
        while self.bytes + need > self.budget {
            let oldest = self
                .images
                .iter()
                .filter(|(_, p)| p.used < self.tick)
                .min_by_key(|(id, p)| (p.used, **id))
                .map(|(&id, _)| id);
            let Some((id, p)) = oldest.and_then(|id| self.images.remove_entry(&id)) else {
                return;
            };
            self.ids.remove(&p.key);
            self.bytes -= p.bytes;
            self.evictions += 1;
            self.pending.push(format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\"));
        }
    }
}

/// `img` as a base64 PNG, empty if it can't be encoded; kitty scales it into any placement box.
pub fn encode(img: &RgbaImage) -> String {
    let mut buf = Cursor::new(Vec::new());
    let enc = PngEncoder::new_with_quality(&mut buf, CompressionType::Fast, FilterType::Adaptive);
    let (w, h) = img.dimensions();
    match enc.write_image(img.as_raw(), w, h, ExtendedColorType::Rgba8) {
        Ok(()) => STANDARD.encode(buf.get_ref()),
        Err(_) => String::new(),
    }
}

// U=1 makes a virtual placement that the placeholder cells fill in.
fn transmit(id: u32, data: &str, cols: usize, rows: usize) -> String {
    chunks(
        &format!("a=T,U=1,f=100,t=d,i={id},c={cols},r={rows},q=2"),
        data,
    )
}

/// Adds a GIF's later frames to image `id` and loops them in the terminal.
fn animation(id: u32, img: &Image) -> String {
    let mut out = String::new();
    for (i, f) in img.frames.iter().enumerate() {
        // Frame i+2 draws its changed region over frame i+1 (c=).
        let keys = format!(
            "a=f,f=100,t=d,i={id},x={},y={},c={},z={},q=2",
            f.x,
            f.y,
            i + 1,
            f.delay
        );
        out.push_str(&chunks(&keys, &f.b64));
    }
    let _ = write!(out, "\x1b_Ga=a,i={id},r=1,z={},q=2\x1b\\", img.delay);
    let _ = write!(out, "\x1b_Ga=a,i={id},s=3,v=1,q=2\x1b\\");
    out
}

/// Sends base64 data under the given keys, split as the protocol requires.
fn chunks(keys: &str, data: &str) -> String {
    const CHUNK: usize = 4096;
    let mut out = String::with_capacity(data.len() + data.len() / CHUNK * 16 + keys.len() + 16);
    let mut rest = data;
    let mut first = true;
    while !rest.is_empty() {
        let (part, tail) = rest.split_at(rest.len().min(CHUNK));
        rest = tail;
        let more = u8::from(!rest.is_empty());
        let _ = if first {
            write!(out, "\x1b_G{keys},m={more};{part}\x1b\\")
        } else {
            write!(out, "\x1b_Gm={more};{part}\x1b\\")
        };
        first = false;
    }
    out
}

// From kitty's gen/rowcolumn-diacritics.txt; index is the row or column it encodes.
const DIACRITICS: [char; 297] = [
    '\u{0305}',
    '\u{030D}',
    '\u{030E}',
    '\u{0310}',
    '\u{0312}',
    '\u{033D}',
    '\u{033E}',
    '\u{033F}',
    '\u{0346}',
    '\u{034A}',
    '\u{034B}',
    '\u{034C}',
    '\u{0350}',
    '\u{0351}',
    '\u{0352}',
    '\u{0357}',
    '\u{035B}',
    '\u{0363}',
    '\u{0364}',
    '\u{0365}',
    '\u{0366}',
    '\u{0367}',
    '\u{0368}',
    '\u{0369}',
    '\u{036A}',
    '\u{036B}',
    '\u{036C}',
    '\u{036D}',
    '\u{036E}',
    '\u{036F}',
    '\u{0483}',
    '\u{0484}',
    '\u{0485}',
    '\u{0486}',
    '\u{0487}',
    '\u{0592}',
    '\u{0593}',
    '\u{0594}',
    '\u{0595}',
    '\u{0597}',
    '\u{0598}',
    '\u{0599}',
    '\u{059C}',
    '\u{059D}',
    '\u{059E}',
    '\u{059F}',
    '\u{05A0}',
    '\u{05A1}',
    '\u{05A8}',
    '\u{05A9}',
    '\u{05AB}',
    '\u{05AC}',
    '\u{05AF}',
    '\u{05C4}',
    '\u{0610}',
    '\u{0611}',
    '\u{0612}',
    '\u{0613}',
    '\u{0614}',
    '\u{0615}',
    '\u{0616}',
    '\u{0617}',
    '\u{0657}',
    '\u{0658}',
    '\u{0659}',
    '\u{065A}',
    '\u{065B}',
    '\u{065D}',
    '\u{065E}',
    '\u{06D6}',
    '\u{06D7}',
    '\u{06D8}',
    '\u{06D9}',
    '\u{06DA}',
    '\u{06DB}',
    '\u{06DC}',
    '\u{06DF}',
    '\u{06E0}',
    '\u{06E1}',
    '\u{06E2}',
    '\u{06E4}',
    '\u{06E7}',
    '\u{06E8}',
    '\u{06EB}',
    '\u{06EC}',
    '\u{0730}',
    '\u{0732}',
    '\u{0733}',
    '\u{0735}',
    '\u{0736}',
    '\u{073A}',
    '\u{073D}',
    '\u{073F}',
    '\u{0740}',
    '\u{0741}',
    '\u{0743}',
    '\u{0745}',
    '\u{0747}',
    '\u{0749}',
    '\u{074A}',
    '\u{07EB}',
    '\u{07EC}',
    '\u{07ED}',
    '\u{07EE}',
    '\u{07EF}',
    '\u{07F0}',
    '\u{07F1}',
    '\u{07F3}',
    '\u{0816}',
    '\u{0817}',
    '\u{0818}',
    '\u{0819}',
    '\u{081B}',
    '\u{081C}',
    '\u{081D}',
    '\u{081E}',
    '\u{081F}',
    '\u{0820}',
    '\u{0821}',
    '\u{0822}',
    '\u{0823}',
    '\u{0825}',
    '\u{0826}',
    '\u{0827}',
    '\u{0829}',
    '\u{082A}',
    '\u{082B}',
    '\u{082C}',
    '\u{082D}',
    '\u{0951}',
    '\u{0953}',
    '\u{0954}',
    '\u{0F82}',
    '\u{0F83}',
    '\u{0F86}',
    '\u{0F87}',
    '\u{135D}',
    '\u{135E}',
    '\u{135F}',
    '\u{17DD}',
    '\u{193A}',
    '\u{1A17}',
    '\u{1A75}',
    '\u{1A76}',
    '\u{1A77}',
    '\u{1A78}',
    '\u{1A79}',
    '\u{1A7A}',
    '\u{1A7B}',
    '\u{1A7C}',
    '\u{1B6B}',
    '\u{1B6D}',
    '\u{1B6E}',
    '\u{1B6F}',
    '\u{1B70}',
    '\u{1B71}',
    '\u{1B72}',
    '\u{1B73}',
    '\u{1CD0}',
    '\u{1CD1}',
    '\u{1CD2}',
    '\u{1CDA}',
    '\u{1CDB}',
    '\u{1CE0}',
    '\u{1DC0}',
    '\u{1DC1}',
    '\u{1DC3}',
    '\u{1DC4}',
    '\u{1DC5}',
    '\u{1DC6}',
    '\u{1DC7}',
    '\u{1DC8}',
    '\u{1DC9}',
    '\u{1DCB}',
    '\u{1DCC}',
    '\u{1DD1}',
    '\u{1DD2}',
    '\u{1DD3}',
    '\u{1DD4}',
    '\u{1DD5}',
    '\u{1DD6}',
    '\u{1DD7}',
    '\u{1DD8}',
    '\u{1DD9}',
    '\u{1DDA}',
    '\u{1DDB}',
    '\u{1DDC}',
    '\u{1DDD}',
    '\u{1DDE}',
    '\u{1DDF}',
    '\u{1DE0}',
    '\u{1DE1}',
    '\u{1DE2}',
    '\u{1DE3}',
    '\u{1DE4}',
    '\u{1DE5}',
    '\u{1DE6}',
    '\u{1DFE}',
    '\u{20D0}',
    '\u{20D1}',
    '\u{20D4}',
    '\u{20D5}',
    '\u{20D6}',
    '\u{20D7}',
    '\u{20DB}',
    '\u{20DC}',
    '\u{20E1}',
    '\u{20E7}',
    '\u{20E9}',
    '\u{20F0}',
    '\u{2CEF}',
    '\u{2CF0}',
    '\u{2CF1}',
    '\u{2DE0}',
    '\u{2DE1}',
    '\u{2DE2}',
    '\u{2DE3}',
    '\u{2DE4}',
    '\u{2DE5}',
    '\u{2DE6}',
    '\u{2DE7}',
    '\u{2DE8}',
    '\u{2DE9}',
    '\u{2DEA}',
    '\u{2DEB}',
    '\u{2DEC}',
    '\u{2DED}',
    '\u{2DEE}',
    '\u{2DEF}',
    '\u{2DF0}',
    '\u{2DF1}',
    '\u{2DF2}',
    '\u{2DF3}',
    '\u{2DF4}',
    '\u{2DF5}',
    '\u{2DF6}',
    '\u{2DF7}',
    '\u{2DF8}',
    '\u{2DF9}',
    '\u{2DFA}',
    '\u{2DFB}',
    '\u{2DFC}',
    '\u{2DFD}',
    '\u{2DFE}',
    '\u{2DFF}',
    '\u{A66F}',
    '\u{A67C}',
    '\u{A67D}',
    '\u{A6F0}',
    '\u{A6F1}',
    '\u{A8E0}',
    '\u{A8E1}',
    '\u{A8E2}',
    '\u{A8E3}',
    '\u{A8E4}',
    '\u{A8E5}',
    '\u{A8E6}',
    '\u{A8E7}',
    '\u{A8E8}',
    '\u{A8E9}',
    '\u{A8EA}',
    '\u{A8EB}',
    '\u{A8EC}',
    '\u{A8ED}',
    '\u{A8EE}',
    '\u{A8EF}',
    '\u{A8F0}',
    '\u{A8F1}',
    '\u{AAB0}',
    '\u{AAB2}',
    '\u{AAB3}',
    '\u{AAB7}',
    '\u{AAB8}',
    '\u{AABE}',
    '\u{AABF}',
    '\u{AAC1}',
    '\u{FE20}',
    '\u{FE21}',
    '\u{FE22}',
    '\u{FE23}',
    '\u{FE24}',
    '\u{FE25}',
    '\u{FE26}',
    '\u{10A0F}',
    '\u{10A38}',
    '\u{1D185}',
    '\u{1D186}',
    '\u{1D187}',
    '\u{1D188}',
    '\u{1D189}',
    '\u{1D1AA}',
    '\u{1D1AB}',
    '\u{1D1AC}',
    '\u{1D1AD}',
    '\u{1D242}',
    '\u{1D243}',
    '\u{1D244}',
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansi;

    fn picture(w: u32, h: u32, b64: &str) -> Image {
        Image {
            rgba: RgbaImage::new(w, h),
            kitty_b64: b64.to_string(),
            css_w: 0,
            frames: Vec::new(),
            delay: 0,
        }
    }

    fn placed(key: &str) -> bool {
        STATE.with_borrow(|s| s.ids.contains_key(&(key.to_string(), 10, 5)))
    }

    #[test]
    fn placeholders_name_the_image_and_transmit_once() {
        let img = picture(800, 400, "");
        let lines = image_lines("u", &img, 60, 40);
        // 800px at 10px cells caps at 60 cols (600px), so 300px tall is 15 rows.
        assert_eq!(lines.len(), 15);
        for l in &lines {
            assert_eq!(ansi::width(l), 60);
            assert!(
                l.starts_with("\x1b[38;2;0;0;1m"),
                "id 1 rides the foreground"
            );
        }
        let tx = take_pending();
        assert!(
            tx.starts_with("\x1b_Ga=T,U=1,f=100,t=d,i=1,c=60,r=15,q=2,"),
            "{:.60}",
            tx
        );
        assert!(tx.ends_with("\x1b\\"));
        image_lines("u", &img, 60, 40);
        assert_eq!(take_pending(), "", "same size is not retransmitted");
    }

    #[test]
    fn payload_is_chunked() {
        let out = chunks("a=T", &"A".repeat(10_000));
        assert_eq!(out.matches("\x1b_G").count(), 3);
        assert!(out.starts_with("\x1b_Ga=T,m=1;"));
        assert!(out.contains("\x1b_Gm=0;"));
        assert_eq!(chunks("a=T", ""), "");
    }

    #[test]
    fn frees_old_images_but_never_ones_in_the_current_frame() {
        let img = picture(100, 100, "x"); // 40 KB decoded
        STATE.with_borrow_mut(|s| s.budget = 100 << 10);
        for key in ["a", "b", "c"] {
            begin_frame();
            image_lines(key, &img, 60, 40);
        }
        assert!(!placed("a") && placed("b") && placed("c"));
        assert_eq!(evictions(), 1);
        assert!(take_pending().contains("\x1b_Ga=d,d=I,i=1,q=2\x1b\\"));
        begin_frame();
        for key in ["d", "e", "f"] {
            image_lines(key, &img, 60, 40);
        }
        assert!(
            placed("d") && placed("e") && placed("f"),
            "over budget, still kept"
        );
    }
}
