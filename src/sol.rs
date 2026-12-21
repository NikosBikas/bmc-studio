//! Serial over LAN: the Text Console page's live session.
//!
//! A [`Sol`] runs on its own thread with its own RMCP+ session (the same
//! login the window has, like the original's `SOL20`, which opens a second
//! session for the console). The thread activates the SOL payload, then
//! loops: send what was typed, take the board's packets, ACK them, resend
//! what the board did not ACK. Stopping deactivates the payload and closes
//! the session.
//!
//! The packet rules are IPMI 2.0 §15.9-15.11: a data packet carries a
//! sequence number 1..15; the other side answers with an ACK packet
//! (sequence 0) naming that number and how many characters it accepted.
//! A packet that is not ACKed is resent with the same number; one that is
//! partly accepted has its remainder sent as a new packet; a board that
//! resends a packet we already took gets it ACKed again without the text
//! being shown twice.
//!
//! [`Terminal`] is the screen the page draws: an 80x25 VT100 subset (cursor
//! addressing, erase, scroll region, line drawing) with a scrollback, so
//! BIOS setup screens and a Linux console both read properly.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::ipmi::{Client, SolActivation, SolPacket, SOL_DEACTIVATED, SOL_NACK, SOL_UNAVAILABLE};

/// SOL instance 1, the only one Supermicro boards have.
pub const SOL_INSTANCE: u8 = 1;
/// How long an un-ACKed packet waits before it is sent again.
const RESEND_AFTER: Duration = Duration::from_millis(500);
/// Sends of one packet before the characters are given up.
const MAX_SENDS: u32 = 8;
/// With no traffic for this long, a Get Device ID keeps the session alive
/// (ipmitool's SOL keepalive interval).
const KEEPALIVE_AFTER: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SolState {
    /// Opening the session or activating the payload; the text says which.
    Connecting(String),
    /// The payload is active; the text describes it.
    Active(String),
    /// Stopped, by the user or the board.
    Closed(String),
    /// Could not start, or the link was lost.
    Failed(String),
}

struct Shared {
    state: Mutex<SolState>,
    input: Mutex<Vec<u8>>,
    output: Mutex<Vec<u8>>,
    stop: AtomicBool,
}

/// A running SOL session. Dropping it stops the session.
pub struct Sol {
    shared: Arc<Shared>,
}

impl Sol {
    /// Starts the session on a worker thread. `encrypt` asks for the payload
    /// to run encrypted (the page's "RMCP+ Encryption" box); the board may
    /// insist either way, which is handled.
    pub fn open(host: &str, user: &str, password: &str, encrypt: bool) -> Sol {
        let shared = Arc::new(Shared {
            state: Mutex::new(SolState::Connecting(format!(
                "Sending RMCP+ Open Session Request to {host}…"
            ))),
            input: Mutex::new(Vec::new()),
            output: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
        });
        let worker = shared.clone();
        let (host, user, password) = (host.to_string(), user.to_string(), password.to_string());
        let spawned = std::thread::Builder::new()
            .name("sol".into())
            .spawn(move || run(worker, host, user, password, encrypt));
        if let Err(e) = spawned {
            *shared.state.lock().unwrap() = SolState::Failed(format!("cannot start the SOL thread: {e}"));
        }
        Sol { shared }
    }

    /// Queues characters for the board.
    pub fn send(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if let Ok(mut q) = self.shared.input.lock() {
            q.extend_from_slice(bytes);
        }
    }

    /// Everything the board sent since the last call.
    pub fn take_output(&self) -> Vec<u8> {
        self.shared
            .output
            .lock()
            .map(|mut o| std::mem::take(&mut *o))
            .unwrap_or_default()
    }

    pub fn state(&self) -> SolState {
        self.shared.state.lock().map(|s| s.clone()).unwrap_or(SolState::Failed("lock poisoned".into()))
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state(), SolState::Connecting(_) | SolState::Active(_))
    }

    /// Asks the worker to deactivate the payload and close the session. It
    /// does so in the background; the window does not wait.
    pub fn close(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for Sol {
    fn drop(&mut self) {
        self.close();
    }
}

fn set_state(shared: &Shared, s: SolState) {
    if let Ok(mut st) = shared.state.lock() {
        *st = s;
    }
}

fn run(shared: Arc<Shared>, host: String, user: String, password: String, encrypt: bool) {
    let timeout = Duration::from_secs(crate::mechanics::SHIPPED_TIMEOUT_S as u64);
    let mut client = match Client::open(
        &host,
        &user,
        &password,
        crate::mechanics::DEFAULT_CIPHER_SUITE,
        timeout,
        crate::mechanics::DEFAULT_RETRY,
    ) {
        Ok(c) => c,
        Err(e) => {
            set_state(&shared, SolState::Failed(e));
            return;
        }
    };
    if shared.stop.load(Ordering::SeqCst) {
        client.close();
        set_state(&shared, SolState::Closed("stop console redirection succeeded".into()));
        return;
    }
    set_state(&shared, SolState::Connecting("Activate Payload…".into()));
    let act = match client.activate_sol(SOL_INSTANCE, encrypt) {
        Ok(a) => a,
        Err(e) => {
            client.close();
            set_state(&shared, SolState::Failed(format!("Activate Payload failed: {e}")));
            return;
        }
    };
    set_state(&shared, SolState::Active(describe(&act)));

    let mut link = Link::new(&act);
    let mut keepalive_failures = 0;
    let end = loop {
        if shared.stop.load(Ordering::SeqCst) {
            break None;
        }
        if let Ok(mut q) = shared.input.lock() {
            if !q.is_empty() {
                link.queue.extend(q.drain(..));
            }
        }
        let mut out = Vec::new();
        match link.step(&mut client, &mut out, Duration::from_millis(25)) {
            Ok(Step::Running) => {}
            Ok(Step::Deactivated) => {
                if !out.is_empty() {
                    shared.output.lock().unwrap().extend_from_slice(&out);
                }
                break Some(SolState::Closed("the board ended the SOL session".into()));
            }
            Err(e) => break Some(SolState::Failed(format!("SOL link lost: {e}"))),
        }
        if !out.is_empty() {
            if let Ok(mut o) = shared.output.lock() {
                o.extend_from_slice(&out);
                // A console nobody reads must not grow without end.
                if o.len() > 4 << 20 {
                    let cut = o.len() - (1 << 20);
                    o.drain(..cut);
                }
            }
        }
        if link.last_traffic.elapsed() > KEEPALIVE_AFTER {
            link.last_traffic = Instant::now();
            match client.command(0x06, 0x01, &[]) {
                Ok(_) => keepalive_failures = 0,
                Err(_) => {
                    keepalive_failures += 1;
                    if keepalive_failures >= 3 {
                        break Some(SolState::Failed("the board stopped answering".into()));
                    }
                }
            }
        }
    };
    match end {
        None => {
            let _ = client.deactivate_sol(SOL_INSTANCE);
            client.close();
            set_state(&shared, SolState::Closed("stop console redirection succeeded".into()));
        }
        Some(s) => {
            let _ = client.deactivate_sol(SOL_INSTANCE);
            client.close();
            set_state(&shared, s);
        }
    }
}

fn describe(a: &SolActivation) -> String {
    let mut s = String::from("SOL Successful");
    if a.encrypted {
        s.push_str(" (encrypted)");
    }
    if a.took_over {
        s.push_str("; an earlier SOL session was deactivated first");
    }
    s
}

/// The board's packet waiting for an ACK.
struct Pending {
    packet: SolPacket,
    sent: Instant,
    sends: u32,
}

enum Step {
    Running,
    Deactivated,
}

/// The SOL packet rules, kept apart from the thread so they read in order.
struct Link {
    queue: VecDeque<u8>,
    pending: Option<Pending>,
    next_seq: u8,
    chunk: usize,
    last_in_seq: u8,
    last_in_len: usize,
    last_traffic: Instant,
}

impl Link {
    fn new(act: &SolActivation) -> Link {
        // The board's inbound size counts the four header bytes.
        let max = (act.inbound_max as usize).saturating_sub(4);
        let chunk = if max >= 8 { max.min(200) } else { 200 };
        Link {
            queue: VecDeque::new(),
            pending: None,
            next_seq: 0,
            chunk,
            last_in_seq: 0,
            last_in_len: 0,
            last_traffic: Instant::now(),
        }
    }

    fn take_seq(&mut self) -> u8 {
        self.next_seq = self.next_seq % 15 + 1;
        self.next_seq
    }

    /// One turn: send new characters if nothing is in flight, take one
    /// packet from the board, resend what timed out.
    fn step(&mut self, client: &mut Client, out: &mut Vec<u8>, wait: Duration) -> Result<Step, String> {
        if self.pending.is_none() && !self.queue.is_empty() {
            let n = self.queue.len().min(self.chunk);
            let data: Vec<u8> = self.queue.drain(..n).collect();
            let packet = SolPacket {
                seq: self.take_seq(),
                data,
                ..Default::default()
            };
            client.send_sol(&packet)?;
            self.pending = Some(Pending {
                packet,
                sent: Instant::now(),
                sends: 1,
            });
        }

        if let Some(p) = client.recv_sol(wait)? {
            self.last_traffic = Instant::now();
            if self.take(client, p, out)? {
                return Ok(Step::Deactivated);
            }
        }

        let mut give_up = false;
        if let Some(pd) = self.pending.as_mut() {
            if pd.sent.elapsed() >= RESEND_AFTER {
                if pd.sends >= MAX_SENDS {
                    give_up = true;
                } else {
                    client.send_sol(&pd.packet)?;
                    pd.sent = Instant::now();
                    pd.sends += 1;
                }
            }
        }
        if give_up {
            self.pending = None;
        }
        Ok(Step::Running)
    }

    /// Handles one packet from the board; true when it says SOL ended.
    fn take(&mut self, client: &mut Client, p: SolPacket, out: &mut Vec<u8>) -> Result<bool, String> {
        // The ACK (or NACK) for what we sent.
        if p.ack_seq != 0 {
            if let Some(pd) = self.pending.as_mut() {
                if pd.packet.seq == p.ack_seq {
                    if p.op & (SOL_NACK | SOL_UNAVAILABLE) != 0 {
                        // The board cannot take characters now: try the same
                        // packet again shortly.
                        pd.sent = Instant::now() - RESEND_AFTER + Duration::from_millis(150);
                    } else {
                        let accepted = (p.accepted as usize).min(pd.packet.data.len());
                        let rest = pd.packet.data[accepted..].to_vec();
                        self.pending = None;
                        // A partial ACK: the remainder goes first, as a new
                        // packet.
                        for b in rest.into_iter().rev() {
                            self.queue.push_front(b);
                        }
                    }
                }
            }
        }

        // The board's characters.
        if p.seq != 0 {
            if p.seq == self.last_in_seq {
                // A resend of the packet we already took: only what is new.
                out.extend_from_slice(p.data.get(self.last_in_len..).unwrap_or(&[]));
                self.last_in_len = self.last_in_len.max(p.data.len());
            } else {
                out.extend_from_slice(&p.data);
                self.last_in_seq = p.seq;
                self.last_in_len = p.data.len();
            }
            client.send_sol(&SolPacket {
                seq: 0,
                ack_seq: p.seq,
                accepted: p.data.len().min(255) as u8,
                op: 0,
                data: Vec::new(),
            })?;
        }
        Ok(p.op & SOL_DEACTIVATED != 0)
    }
}

// --- the page's terminal view ----------------------------------------------

/// Draws the terminal (scrollback above, the 80x25 screen below, a block
/// cursor) and, while it has keyboard focus, sends typed keys to `conn`.
/// Clicking the view gives it focus; `focus_now` does so at once (the page
/// sets it when the session comes up).
#[allow(clippy::too_many_arguments)]
pub fn screen_ui(
    ui: &mut egui::Ui,
    term: &mut Terminal,
    conn: Option<&Sol>,
    linux_keys: bool,
    charset: Charset,
    id: egui::Id,
    height: f32,
    focus_now: bool,
) {
    let font = egui::FontId::monospace(13.0);
    let (cw, rh) = ui.fonts(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
    let text_color = crate::theme::TEXT();
    let active = conn.map(|c| c.is_running()).unwrap_or(false);
    let sb = term.scrollback.len();
    let lines = sb + term.rows;

    egui::ScrollArea::vertical()
        .id_salt(id.with("scroll"))
        .stick_to_bottom(true)
        .auto_shrink([false, false])
        .max_height(height)
        .show(ui, |ui| {
            let width = (cw * term.cols as f32).max(ui.available_width());
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(width, rh * lines as f32),
                egui::Sense::hover(),
            );
            let resp = ui.interact(rect, id, egui::Sense::click());
            if resp.clicked() || (focus_now && conn.is_some()) {
                resp.request_focus();
            }
            let painter = ui.painter_at(rect);
            let clip = ui.clip_rect();
            let first = (((clip.top() - rect.top()) / rh).floor().max(0.0)) as usize;
            let last = ((((clip.bottom() - rect.top()) / rh).ceil()) as usize).min(lines);
            for i in first..last {
                let y = rect.top() + i as f32 * rh;
                let line = if i < sb {
                    term.scrollback[i].clone()
                } else {
                    term.row(i - sb)
                };
                if line.is_ascii() {
                    painter.text(
                        egui::pos2(rect.left(), y),
                        egui::Align2::LEFT_TOP,
                        line.trim_end(),
                        font.clone(),
                        text_color,
                    );
                } else {
                    // Box drawing may come from a fallback font with other
                    // widths: one cell per character keeps the grid.
                    for (c, ch) in line.chars().enumerate() {
                        if ch != ' ' {
                            painter.text(
                                egui::pos2(rect.left() + c as f32 * cw, y),
                                egui::Align2::LEFT_TOP,
                                ch.to_string(),
                                font.clone(),
                                text_color,
                            );
                        }
                    }
                }
            }
            if active {
                let cur = egui::Rect::from_min_size(
                    egui::pos2(
                        rect.left() + term.cursor_col as f32 * cw,
                        rect.top() + (sb + term.cursor_row) as f32 * rh,
                    ),
                    egui::vec2(cw, rh),
                );
                let c = crate::theme::terminal_cursor(resp.has_focus());
                painter.rect_filled(cur, 0.0, c);
            }
            if conn.is_none() && term.generation == 0 {
                painter.text(
                    rect.left_top() + egui::vec2(2.0, 2.0),
                    egui::Align2::LEFT_TOP,
                    "Console redirection is stopped. Press Start to open the text console.",
                    egui::FontId::proportional(12.0),
                    crate::theme::DIM(),
                );
            }

            if !resp.has_focus() {
                return;
            }
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                )
            });
            let events = ui.input(|i| i.events.clone());
            let mut bytes = Vec::new();
            for ev in events {
                match ev {
                    egui::Event::Text(t) => bytes.extend(encode_text(&t, charset)),
                    egui::Event::Paste(t) => {
                        let t = t.replace("\r\n", "\r").replace('\n', "\r");
                        bytes.extend(encode_text(&t, charset));
                    }
                    egui::Event::Copy => ui.ctx().copy_text(term.text()),
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => {
                        if modifiers.command && !modifiers.ctrl {
                            continue; // the window's own shortcuts (macOS)
                        }
                        if let Some(b) = key_bytes(key, modifiers.ctrl, linux_keys, term.app_cursor) {
                            bytes.extend(b);
                        }
                    }
                    _ => {}
                }
            }
            if let Some(c) = conn {
                if active {
                    c.send(&bytes);
                }
            }
        });
}

fn encode_text(t: &str, charset: Charset) -> Vec<u8> {
    match charset {
        Charset::Utf8 => t.as_bytes().to_vec(),
        Charset::Latin1 | Charset::Ascii => t
            .chars()
            .map(|c| if (c as u32) < 0x100 { c as u8 } else { b'?' })
            .collect(),
    }
}

// --- keys ----------------------------------------------------------------

/// The bytes a key sends. `linux` picks the Linux console's function and
/// editing keys (ESC [ n ~); otherwise the VT100+ set that AMI/Supermicro
/// BIOS console redirection expects (F1-F4 ESC O P..S, F5-F10 ESC 5..0,
/// F11 ESC !, F12 ESC @, Home ESC h, End ESC k, Insert ESC +, Delete ESC -,
/// Page Up ESC ?, Page Down ESC /), which is also the original's default.
/// `app_cursor` follows the terminal's DECCKM mode for the arrows.
pub fn key_bytes(key: egui::Key, ctrl: bool, linux: bool, app_cursor: bool) -> Option<Vec<u8>> {
    use egui::Key::*;
    let esc = |s: &str| {
        let mut v = vec![0x1b];
        v.extend_from_slice(s.as_bytes());
        v
    };
    let arrow = |c: char| {
        if app_cursor {
            esc(&format!("O{c}"))
        } else {
            esc(&format!("[{c}"))
        }
    };
    if ctrl {
        // Ctrl+letter is the control character; a few others by convention.
        let name = key.name();
        if name.len() == 1 {
            let c = name.as_bytes()[0].to_ascii_uppercase();
            if c.is_ascii_uppercase() {
                return Some(vec![c - b'A' + 1]);
            }
        }
        match key {
            OpenBracket => return Some(vec![0x1b]),
            Backslash => return Some(vec![0x1c]),
            CloseBracket => return Some(vec![0x1d]),
            Space => return Some(vec![0x00]),
            _ => {}
        }
    }
    Some(match key {
        Enter => vec![b'\r'],
        Backspace => vec![0x08],
        Tab => vec![0x09],
        Escape => vec![0x1b],
        ArrowUp => arrow('A'),
        ArrowDown => arrow('B'),
        ArrowRight => arrow('C'),
        ArrowLeft => arrow('D'),
        F1 => if linux { esc("[11~") } else { esc("OP") },
        F2 => if linux { esc("[12~") } else { esc("OQ") },
        F3 => if linux { esc("[13~") } else { esc("OR") },
        F4 => if linux { esc("[14~") } else { esc("OS") },
        F5 => if linux { esc("[15~") } else { esc("5") },
        F6 => if linux { esc("[17~") } else { esc("6") },
        F7 => if linux { esc("[18~") } else { esc("7") },
        F8 => if linux { esc("[19~") } else { esc("8") },
        F9 => if linux { esc("[20~") } else { esc("9") },
        F10 => if linux { esc("[21~") } else { esc("0") },
        F11 => if linux { esc("[23~") } else { esc("!") },
        F12 => if linux { esc("[24~") } else { esc("@") },
        Home => if linux { esc("[1~") } else { esc("h") },
        End => if linux { esc("[4~") } else { esc("k") },
        Insert => if linux { esc("[2~") } else { esc("+") },
        Delete => if linux { esc("[3~") } else { esc("-") },
        PageUp => if linux { esc("[5~") } else { esc("?") },
        PageDown => if linux { esc("[6~") } else { esc("/") },
        _ => return None,
    })
}

// --- terminal -------------------------------------------------------------

/// How the board's bytes become characters.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Charset {
    Utf8,
    Latin1,
    Ascii,
}

impl Charset {
    pub fn from_name(name: &str) -> Charset {
        match name {
            "ISO-8859-1" => Charset::Latin1,
            "ASCII" => Charset::Ascii,
            _ => Charset::Utf8,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Parse {
    Ground,
    Esc,
    /// ESC [ … : the parameter text and the private marker ('?', '>', '=').
    Csi(String),
    /// ESC ( x / ESC ) x: which set the next byte designates.
    Designate(u8),
    /// ESC ] … BEL or ESC \ (window titles): swallowed.
    Osc(bool),
    /// ESC # x and other two-byte sequences whose second byte is ignored.
    SkipOne,
}

/// An 80x25 screen with a scrollback, fed with the board's bytes.
pub struct Terminal {
    pub cols: usize,
    pub rows: usize,
    grid: Vec<Vec<char>>,
    /// Lines that scrolled off the top, oldest first.
    pub scrollback: VecDeque<String>,
    pub cursor_row: usize,
    pub cursor_col: usize,
    saved: (usize, usize),
    wrap_pending: bool,
    top: usize,
    bottom: usize,
    parse: Parse,
    utf8: Vec<u8>,
    /// G0 is the DEC special graphics (line drawing) set.
    line_drawing: bool,
    /// DECCKM: arrows send ESC O x instead of ESC [ x.
    pub app_cursor: bool,
    /// Answers the board asked for (cursor position reports); the page
    /// sends them back.
    pub replies: Vec<u8>,
    /// Bumped on every change, so a page can tell when to scroll.
    pub generation: u64,
}

const SCROLLBACK: usize = 2000;

impl Default for Terminal {
    fn default() -> Self {
        Terminal::new(80, 25)
    }
}

impl Terminal {
    pub fn new(cols: usize, rows: usize) -> Terminal {
        Terminal {
            cols,
            rows,
            grid: vec![vec![' '; cols]; rows],
            scrollback: VecDeque::new(),
            cursor_row: 0,
            cursor_col: 0,
            saved: (0, 0),
            wrap_pending: false,
            top: 0,
            bottom: rows - 1,
            parse: Parse::Ground,
            utf8: Vec::new(),
            line_drawing: false,
            app_cursor: false,
            replies: Vec::new(),
            generation: 0,
        }
    }

    pub fn clear(&mut self) {
        *self = Terminal::new(self.cols, self.rows);
    }

    /// One screen row, trailing blanks kept (the page draws a fixed grid).
    pub fn row(&self, r: usize) -> String {
        self.grid[r].iter().collect()
    }

    /// Scrollback and screen as plain text, trailing blanks trimmed.
    pub fn text(&self) -> String {
        let mut lines: Vec<String> = self.scrollback.iter().cloned().collect();
        for r in 0..self.rows {
            lines.push(self.row(r).trim_end().to_string());
        }
        while lines.last().map(|l| l.is_empty()).unwrap_or(false) {
            lines.pop();
        }
        lines.join("\n")
    }

    pub fn feed(&mut self, bytes: &[u8], charset: Charset) {
        if bytes.is_empty() {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        for &b in bytes {
            // Control bytes and escape sequences are 7-bit in every charset.
            if self.parse != Parse::Ground || b < 0x20 || b == 0x7f {
                self.utf8.clear();
                self.byte(b);
                continue;
            }
            match charset {
                Charset::Latin1 => self.print(b as char),
                Charset::Ascii => self.print(if b < 0x80 { b as char } else { cp437(b) }),
                Charset::Utf8 => self.utf8_byte(b),
            }
        }
    }

    fn utf8_byte(&mut self, b: u8) {
        if b < 0x80 {
            self.flush_bad_utf8();
            self.print(b as char);
            return;
        }
        if b & 0xC0 == 0x80 && self.utf8.is_empty() {
            // A stray continuation byte: a BIOS sending code page 437.
            self.print(cp437(b));
            return;
        }
        if b & 0xC0 != 0x80 {
            self.flush_bad_utf8();
        }
        self.utf8.push(b);
        let need = match self.utf8[0] {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => {
                // Not a UTF-8 lead byte at all.
                let c = cp437(self.utf8[0]);
                self.utf8.clear();
                self.print(c);
                return;
            }
        };
        if self.utf8.len() == need {
            match std::str::from_utf8(&self.utf8) {
                Ok(s) => {
                    let c = s.chars().next().unwrap_or('?');
                    self.utf8.clear();
                    self.print(c);
                }
                Err(_) => self.flush_bad_utf8(),
            }
        }
    }

    /// An unfinished UTF-8 sequence was interrupted: show its bytes as
    /// code page 437, which is what a BIOS that sends high bytes means.
    fn flush_bad_utf8(&mut self) {
        let bad = std::mem::take(&mut self.utf8);
        for b in bad {
            self.print(cp437(b));
        }
    }

    fn byte(&mut self, b: u8) {
        match std::mem::replace(&mut self.parse, Parse::Ground) {
            Parse::Ground => match b {
                0x1b => self.parse = Parse::Esc,
                b'\r' => {
                    self.cursor_col = 0;
                    self.wrap_pending = false;
                }
                b'\n' | 0x0b | 0x0c => self.line_feed(),
                0x08 => {
                    self.wrap_pending = false;
                    self.cursor_col = self.cursor_col.saturating_sub(1);
                }
                b'\t' => {
                    self.wrap_pending = false;
                    self.cursor_col = ((self.cursor_col / 8) + 1) * 8;
                    if self.cursor_col >= self.cols {
                        self.cursor_col = self.cols - 1;
                    }
                }
                0x0e => self.line_drawing = true,  // SO: G1, treated as line drawing
                0x0f => self.line_drawing = false, // SI: back to G0
                _ => {}                            // BEL, NUL and the rest
            },
            Parse::Esc => match b {
                b'[' => self.parse = Parse::Csi(String::new()),
                b']' => self.parse = Parse::Osc(false),
                b'(' | b')' => self.parse = Parse::Designate(b),
                b'#' | b'%' | b' ' => self.parse = Parse::SkipOne,
                b'7' => self.saved = (self.cursor_row, self.cursor_col),
                b'8' => {
                    self.cursor_row = self.saved.0.min(self.rows - 1);
                    self.cursor_col = self.saved.1.min(self.cols - 1);
                    self.wrap_pending = false;
                }
                b'D' => self.line_feed(),
                b'E' => {
                    self.cursor_col = 0;
                    self.line_feed();
                }
                b'M' => self.reverse_index(),
                b'c' => {
                    let keep = std::mem::take(&mut self.scrollback);
                    self.clear();
                    self.scrollback = keep;
                }
                _ => {}
            },
            Parse::Csi(mut p) => {
                if (0x20..=0x3f).contains(&b) {
                    p.push(b as char);
                    if p.len() < 64 {
                        self.parse = Parse::Csi(p);
                    }
                } else if (0x40..=0x7e).contains(&b) {
                    self.csi(&p, b);
                } else if b == 0x1b {
                    self.parse = Parse::Esc;
                } else if b == 0x18 || b == 0x1a {
                    // CAN/SUB abort the sequence.
                } else {
                    // A control byte inside a sequence acts and the
                    // sequence goes on.
                    self.parse = Parse::Ground;
                    self.byte(b);
                    self.parse = Parse::Csi(p);
                }
            }
            Parse::Designate(which) => {
                if which == b'(' {
                    self.line_drawing = b == b'0';
                }
            }
            Parse::Osc(esc_seen) => {
                if b == 0x07 || (esc_seen && b == b'\\') {
                } else {
                    self.parse = Parse::Osc(b == 0x1b);
                }
            }
            Parse::SkipOne => {}
        }
    }

    fn csi(&mut self, params: &str, fin: u8) {
        let private = params.starts_with(['?', '>', '=', '<']);
        let body = params.trim_start_matches(['?', '>', '=', '<']);
        let nums: Vec<usize> = body
            .split(';')
            .map(|s| s.trim().parse::<usize>().unwrap_or(0))
            .collect();
        let n = |i: usize, default: usize| -> usize {
            match nums.get(i) {
                Some(&0) | None => default,
                Some(&v) => v,
            }
        };
        let last_row = self.rows - 1;
        let last_col = self.cols - 1;
        if fin != b'm' {
            self.wrap_pending = false;
        }
        match fin {
            b'A' => self.cursor_row = self.cursor_row.saturating_sub(n(0, 1)),
            b'B' | b'e' => self.cursor_row = (self.cursor_row + n(0, 1)).min(last_row),
            b'C' | b'a' => self.cursor_col = (self.cursor_col + n(0, 1)).min(last_col),
            b'D' => self.cursor_col = self.cursor_col.saturating_sub(n(0, 1)),
            b'E' => {
                self.cursor_row = (self.cursor_row + n(0, 1)).min(last_row);
                self.cursor_col = 0;
            }
            b'F' => {
                self.cursor_row = self.cursor_row.saturating_sub(n(0, 1));
                self.cursor_col = 0;
            }
            b'G' | b'`' => self.cursor_col = (n(0, 1) - 1).min(last_col),
            b'd' => self.cursor_row = (n(0, 1) - 1).min(last_row),
            b'H' | b'f' => {
                self.cursor_row = (n(0, 1) - 1).min(last_row);
                self.cursor_col = (n(1, 1) - 1).min(last_col);
            }
            b'J' => {
                let (r, c) = (self.cursor_row, self.cursor_col);
                match nums.first().copied().unwrap_or(0) {
                    0 => {
                        self.erase(r, c, self.cols);
                        for row in r + 1..self.rows {
                            self.erase(row, 0, self.cols);
                        }
                    }
                    1 => {
                        for row in 0..r {
                            self.erase(row, 0, self.cols);
                        }
                        self.erase(r, 0, c + 1);
                    }
                    _ => {
                        for row in 0..self.rows {
                            self.erase(row, 0, self.cols);
                        }
                    }
                }
            }
            b'K' => {
                let (r, c) = (self.cursor_row, self.cursor_col);
                match nums.first().copied().unwrap_or(0) {
                    0 => self.erase(r, c, self.cols),
                    1 => self.erase(r, 0, c + 1),
                    _ => self.erase(r, 0, self.cols),
                }
            }
            b'X' => {
                let (r, c) = (self.cursor_row, self.cursor_col);
                self.erase(r, c, (c + n(0, 1)).min(self.cols));
            }
            b'P' => {
                let (r, c) = (self.cursor_row, self.cursor_col);
                let k = n(0, 1).min(self.cols - c);
                self.grid[r].drain(c..c + k);
                self.grid[r].extend(std::iter::repeat(' ').take(k));
            }
            b'@' => {
                let (r, c) = (self.cursor_row, self.cursor_col);
                let k = n(0, 1).min(self.cols - c);
                for _ in 0..k {
                    self.grid[r].insert(c, ' ');
                }
                self.grid[r].truncate(self.cols);
            }
            b'L' => {
                if (self.top..=self.bottom).contains(&self.cursor_row) {
                    for _ in 0..n(0, 1).min(self.bottom - self.cursor_row + 1) {
                        self.grid.remove(self.bottom);
                        self.grid.insert(self.cursor_row, vec![' '; self.cols]);
                    }
                }
            }
            b'M' => {
                if (self.top..=self.bottom).contains(&self.cursor_row) {
                    for _ in 0..n(0, 1).min(self.bottom - self.cursor_row + 1) {
                        self.grid.remove(self.cursor_row);
                        self.grid.insert(self.bottom, vec![' '; self.cols]);
                    }
                }
            }
            b'S' => {
                for _ in 0..n(0, 1) {
                    self.scroll_up();
                }
            }
            b'T' => {
                for _ in 0..n(0, 1) {
                    self.scroll_down();
                }
            }
            b'r' if !private => {
                let t = n(0, 1) - 1;
                let b = n(1, self.rows) - 1;
                if t < b && b < self.rows {
                    self.top = t;
                    self.bottom = b;
                } else {
                    self.top = 0;
                    self.bottom = last_row;
                }
                self.cursor_row = 0;
                self.cursor_col = 0;
            }
            b's' => self.saved = (self.cursor_row, self.cursor_col),
            b'u' => {
                self.cursor_row = self.saved.0.min(last_row);
                self.cursor_col = self.saved.1.min(last_col);
            }
            b'h' | b'l' if private => {
                if nums.contains(&1) {
                    self.app_cursor = fin == b'h';
                }
            }
            b'n' if !private => {
                if nums.first() == Some(&6) {
                    let r = format!("\x1b[{};{}R", self.cursor_row + 1, self.cursor_col + 1);
                    self.replies.extend_from_slice(r.as_bytes());
                } else if nums.first() == Some(&5) {
                    self.replies.extend_from_slice(b"\x1b[0n");
                }
            }
            b'c' if !private => self.replies.extend_from_slice(b"\x1b[?1;0c"),
            // Colours, attributes and modes are not drawn.
            _ => {}
        }
    }

    fn erase(&mut self, r: usize, from: usize, to: usize) {
        let to = to.min(self.cols);
        for c in from.min(to)..to {
            self.grid[r][c] = ' ';
        }
    }

    fn print(&mut self, ch: char) {
        let ch = if self.line_drawing { dec_graphics(ch) } else { ch };
        if self.wrap_pending {
            self.wrap_pending = false;
            self.cursor_col = 0;
            self.line_feed();
        }
        self.grid[self.cursor_row][self.cursor_col] = ch;
        if self.cursor_col + 1 >= self.cols {
            self.wrap_pending = true;
        } else {
            self.cursor_col += 1;
        }
    }

    fn line_feed(&mut self) {
        self.wrap_pending = false;
        if self.cursor_row == self.bottom {
            self.scroll_up();
        } else if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        }
    }

    fn reverse_index(&mut self) {
        if self.cursor_row == self.top {
            self.scroll_down();
        } else {
            self.cursor_row = self.cursor_row.saturating_sub(1);
        }
    }

    fn scroll_up(&mut self) {
        let gone = self.grid.remove(self.top);
        // Only a full-screen scroll feeds the scrollback; a BIOS menu that
        // scrolls a region would otherwise fill it with menu fragments.
        if self.top == 0 && self.bottom == self.rows - 1 {
            self.scrollback.push_back(gone.iter().collect::<String>().trim_end().to_string());
            while self.scrollback.len() > SCROLLBACK {
                self.scrollback.pop_front();
            }
        }
        self.grid.insert(self.bottom, vec![' '; self.cols]);
    }

    fn scroll_down(&mut self) {
        self.grid.remove(self.bottom);
        self.grid.insert(self.top, vec![' '; self.cols]);
    }
}

/// DEC special graphics: the line-drawing characters VT100 boxes use.
fn dec_graphics(c: char) -> char {
    match c {
        'j' => '┘',
        'k' => '┐',
        'l' => '┌',
        'm' => '└',
        'n' => '┼',
        'q' => '─',
        't' => '├',
        'u' => '┤',
        'v' => '┴',
        'w' => '┬',
        'x' => '│',
        'a' => '▒',
        '`' => '◆',
        'f' => '°',
        'g' => '±',
        '~' => '·',
        '0' => '█',
        _ => c,
    }
}

/// The upper half of code page 437 that BIOS screens use: shades, box
/// drawing and blocks. Other high bytes show as their Latin-1 character.
fn cp437(b: u8) -> char {
    const BOX: [char; 48] = [
        '░', '▒', '▓', '│', '┤', '╡', '╢', '╖', '╕', '╣', '║', '╗', '╝', '╜', '╛', '┐', //
        '└', '┴', '┬', '├', '─', '┼', '╞', '╟', '╚', '╔', '╩', '╦', '╠', '═', '╬', '╧', //
        '╨', '╤', '╥', '╙', '╘', '╒', '╓', '╫', '╪', '┘', '┌', '█', '▄', '▌', '▐', '▀', //
    ];
    match b {
        0xB0..=0xDF => BOX[(b - 0xB0) as usize],
        0xFE => '■',
        0xFA => '·',
        0xF9 => '∙',
        0xFB => '√',
        0x10 => '►',
        0x11 => '◄',
        0x18 => '↑',
        0x19 => '↓',
        _ => b as char,
    }
}

#[cfg(test)]
mod tests {
    /// Against a running lab board: `cargo test --release lab_serial -- --ignored`.
    /// Opens Serial-over-LAN and looks for the server's sign-in prompt.
    #[test]
    #[ignore]
    fn lab_serial() {
        let board = std::env::var("LAB_BOARD").unwrap_or_else(|_| "127.0.0.1:6231".into());
        let sol = Sol::open(&board, "ADMIN", "ADMIN", true);
        let mut text = Vec::new();
        let start = std::time::Instant::now();
        let mut poked = false;
        while start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(300));
            text.extend(sol.take_output());
            if !poked && matches!(sol.state(), SolState::Active(_)) && start.elapsed() > Duration::from_secs(2) {
                sol.send(b"\r");
                poked = true;
            }
            if String::from_utf8_lossy(&text).contains("login:") {
                break;
            }
        }
        let shown = String::from_utf8_lossy(&text).to_string();
        println!("{:?}\n---\n{}", sol.state(), shown);
        sol.close();
        assert!(shown.contains("login:"), "no sign-in prompt");
    }

    use super::*;
    use std::net::UdpSocket;

    #[test]
    fn a_terminal_handles_cr_lf_and_backspace() {
        let mut t = Terminal::new(20, 4);
        t.feed(b"abc\x08X\r\nnext", Charset::Utf8);
        assert_eq!(t.row(0).trim_end(), "abX");
        assert_eq!(t.row(1).trim_end(), "next");
        assert_eq!((t.cursor_row, t.cursor_col), (1, 4));
    }

    #[test]
    fn a_terminal_places_text_where_the_bios_says() {
        let mut t = Terminal::new(80, 25);
        t.feed(b"junk\x1b[2J\x1b[5;10HMain\x1b[1;1HTop\x1b[0;37;44m", Charset::Utf8);
        assert_eq!(t.row(0).trim_end(), "Top");
        assert_eq!(&t.row(4)[9..13], "Main");
        assert!(!t.text().contains("junk"));
        t.feed(b"\x1b[5;1H\x1b[K", Charset::Utf8);
        assert_eq!(t.row(4).trim_end(), "");
    }

    #[test]
    fn a_terminal_scrolls_into_the_scrollback() {
        let mut t = Terminal::new(10, 3);
        t.feed(b"1\r\n2\r\n3\r\n4", Charset::Utf8);
        assert_eq!(t.scrollback.len(), 1);
        assert_eq!(t.scrollback[0], "1");
        assert_eq!(t.text(), "1\n2\n3\n4");
    }

    #[test]
    fn a_terminal_draws_cp437_and_dec_boxes() {
        let mut t = Terminal::new(10, 2);
        t.feed(&[0xDA, 0xC4, 0xBF], Charset::Ascii);
        assert_eq!(t.row(0).trim_end(), "┌─┐");
        t.feed(b"\r\n\x1b(0lqk\x1b(B", Charset::Utf8);
        assert_eq!(t.row(1).trim_end(), "┌─┐");
        // UTF-8 still decodes.
        t.feed("\x1b[1;1Hé".as_bytes(), Charset::Utf8);
        assert!(t.row(0).starts_with('é'));
    }

    #[test]
    fn a_terminal_answers_a_cursor_position_query() {
        let mut t = Terminal::new(80, 25);
        t.feed(b"\x1b[3;7H\x1b[6n", Charset::Utf8);
        assert_eq!(t.replies, b"\x1b[3;7R");
    }

    #[test]
    fn keys_map_to_vt100_plus_and_linux_sequences() {
        assert_eq!(key_bytes(egui::Key::Enter, false, false, false), Some(vec![13]));
        assert_eq!(key_bytes(egui::Key::ArrowUp, false, false, false), Some(b"\x1b[A".to_vec()));
        assert_eq!(key_bytes(egui::Key::ArrowUp, false, false, true), Some(b"\x1bOA".to_vec()));
        assert_eq!(key_bytes(egui::Key::F2, false, false, false), Some(b"\x1bOQ".to_vec()));
        assert_eq!(key_bytes(egui::Key::F10, false, false, false), Some(b"\x1b0".to_vec()));
        assert_eq!(key_bytes(egui::Key::F12, false, true, false), Some(b"\x1b[24~".to_vec()));
        assert_eq!(key_bytes(egui::Key::C, true, false, false), Some(vec![3]));
        assert_eq!(key_bytes(egui::Key::A, false, false, false), None);
    }

    /// The whole path against the loopback board: log in, Activate Payload
    /// (refused with 80h until the stale payload is deactivated), take the
    /// board's output (one packet arrives twice and must show once), type a
    /// line (the board drops the first copy, so it must be resent), then
    /// stop, which must deactivate the payload.
    #[test]
    fn sol_runs_against_a_loopback_board() {
        use crate::ipmi::tests::{fake_bmc_sol, FakeSol, FAKE_SOL_OUTPUT};
        use std::sync::atomic::Ordering;

        let socket = UdpSocket::bind("127.0.0.1:0").expect("a loopback socket");
        let addr = socket.local_addr().unwrap();
        let log = FakeSol::default();
        let board = log.clone();
        std::thread::spawn(move || fake_bmc_sol(socket, "ADMIN", board));

        let sol = Sol::open(&addr.to_string(), "ADMIN", "ADMIN", true);
        let want: Vec<u8> = FAKE_SOL_OUTPUT.concat();
        let mut got = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while got.len() < want.len() && Instant::now() < deadline {
            got.extend(sol.take_output());
            if let SolState::Failed(e) = sol.state() {
                panic!("SOL failed: {e}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(100));
        got.extend(sol.take_output());
        assert_eq!(String::from_utf8_lossy(&got), String::from_utf8_lossy(&want));
        assert!(matches!(sol.state(), SolState::Active(_)), "{:?}", sol.state());
        assert_eq!(log.activations.load(Ordering::SeqCst), 2, "80h then a retry");

        sol.send(b"root\r");
        let deadline = Instant::now() + Duration::from_secs(10);
        while log.typed.lock().unwrap().len() < 5 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(&*log.typed.lock().unwrap(), b"root\r");
        assert_eq!(log.dropped.load(Ordering::SeqCst), 1, "the first copy was dropped");

        // What the page would show.
        let mut term = Terminal::default();
        term.feed(&got, Charset::Utf8);
        assert_eq!(term.row(0).trim_end(), "BIOS");
        assert_eq!(term.row(1).trim_end(), "Setup");

        drop(sol);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !log.deactivated.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(log.deactivated.load(Ordering::SeqCst), "stopping deactivates the payload");
    }
}
