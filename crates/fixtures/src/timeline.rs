//! Turns a [`Script`] into a compact timeline (segments + browser pieces + system events) and
//! streams it out as [`kudu_capture::Signal`]s, one real second at a time, without ever
//! materialising the whole week.

use std::collections::VecDeque;

use kudu_capture::{
    AfkObs, AppObs, BrowserObs, BucketRef, Heartbeat, Observation, Signal, SystemSignal,
    SystemTransition, WindowObs,
};

use crate::content::{BrowserContent, WindowContent};
use crate::script::{Script, Step};

const PULSE_MS: i64 = 1000;
const LINGER_MS: i64 = 120_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SegKind {
    Use,
    Idle,
    Lock,
    Away,
    Sleep,
}

pub(crate) struct SegContent {
    pub(crate) window: WindowContent,
    pub(crate) browser: Option<BrowserContent>,
}

pub(crate) struct Seg {
    pub(crate) real_start: i64, // ms
    pub(crate) dur: i64,        // ms
    pub(crate) offset: i64,     // ms; wall = from_ms + real + offset
    pub(crate) kind: SegKind,
    pub(crate) content: Option<usize>, // index into `contents`, for Use/Idle/Lock
    pub(crate) needs_closing: bool,    // app/window/afk need one extra heartbeat at the end
}

pub(crate) struct Piece {
    pub(crate) real_start: i64,
    pub(crate) real_end: i64, // exclusive
    pub(crate) offset: i64,
    pub(crate) content: usize, // index into `contents`; `contents[content].browser` is Some
    pub(crate) needs_closing: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum SysKind {
    Lock,
    Unlock,
    Sleep,
    Wake,
    ClockJump { delta_ms: i64 },
}

pub(crate) struct SysEvent {
    pub(crate) real_ms: i64,
    pub(crate) offset: i64, // the offset in effect when this fires (post-jump for ClockJump)
    pub(crate) kind: SysKind,
}

pub(crate) struct Timeline {
    pub(crate) segs: Vec<Seg>,
    pub(crate) contents: Vec<SegContent>,
    pub(crate) pieces: Vec<Piece>,
    pub(crate) sys_events: Vec<SysEvent>,
    pub(crate) total_real_ms: i64,
}

pub(crate) fn build_timeline(script: &Script) -> Timeline {
    let mut segs: Vec<Seg> = Vec::new();
    let mut contents: Vec<SegContent> = Vec::new();
    let mut sys_events: Vec<SysEvent> = Vec::new();

    let mut real_elapsed: i64 = 0;
    let mut offset: i64 = 0;
    let mut last_content: Option<usize> = None;

    for step in &script.steps {
        match step {
            Step::Use {
                window,
                browser,
                secs,
            } => {
                let idx = contents.len();
                contents.push(SegContent {
                    window: window.clone(),
                    browser: browser.clone(),
                });
                let dur = *secs as i64 * 1000;
                segs.push(Seg {
                    real_start: real_elapsed,
                    dur,
                    offset,
                    kind: SegKind::Use,
                    content: Some(idx),
                    needs_closing: false, // filled in below
                });
                last_content = Some(idx);
                real_elapsed += dur;
            }
            Step::Idle { secs } => {
                let idx = last_content.expect("Idle with no preceding Use");
                let dur = *secs as i64 * 1000;
                segs.push(Seg {
                    real_start: real_elapsed,
                    dur,
                    offset,
                    kind: SegKind::Idle,
                    content: Some(idx),
                    needs_closing: false,
                });
                real_elapsed += dur;
            }
            Step::Lock { secs } => {
                let idx = last_content.expect("Lock with no preceding Use");
                let start = real_elapsed;
                let dur = *secs as i64 * 1000;
                sys_events.push(SysEvent {
                    real_ms: start,
                    offset,
                    kind: SysKind::Lock,
                });
                segs.push(Seg {
                    real_start: start,
                    dur,
                    offset,
                    kind: SegKind::Lock,
                    content: Some(idx),
                    needs_closing: false,
                });
                real_elapsed += dur;
                sys_events.push(SysEvent {
                    real_ms: real_elapsed,
                    offset,
                    kind: SysKind::Unlock,
                });
            }
            Step::Away { secs } => {
                let dur = *secs as i64 * 1000;
                segs.push(Seg {
                    real_start: real_elapsed,
                    dur,
                    offset,
                    kind: SegKind::Away,
                    content: None,
                    needs_closing: false,
                });
                real_elapsed += dur;
            }
            Step::Sleep { secs } => {
                let start = real_elapsed;
                let dur = *secs as i64 * 1000;
                sys_events.push(SysEvent {
                    real_ms: start,
                    offset,
                    kind: SysKind::Sleep,
                });
                segs.push(Seg {
                    real_start: start,
                    dur,
                    offset,
                    kind: SegKind::Sleep,
                    content: None,
                    needs_closing: false,
                });
                real_elapsed += dur;
                sys_events.push(SysEvent {
                    real_ms: real_elapsed,
                    offset,
                    kind: SysKind::Wake,
                });
            }
            Step::ClockJump {
                delta_secs,
                reported,
            } => {
                offset += *delta_secs * 1000;
                if *reported {
                    sys_events.push(SysEvent {
                        real_ms: real_elapsed,
                        offset,
                        kind: SysKind::ClockJump {
                            delta_ms: *delta_secs * 1000,
                        },
                    });
                }
            }
        }
    }

    // needs_closing: true unless the next seg continues seamlessly (same offset, itself
    // tracked) at the exact instant this one ends.
    let len = segs.len();
    for i in 0..len {
        let this_end = segs[i].real_start + segs[i].dur;
        let this_offset = segs[i].offset;
        let seamless = i + 1 < len
            && segs[i + 1].real_start == this_end
            && segs[i + 1].offset == this_offset
            && matches!(
                segs[i + 1].kind,
                SegKind::Use | SegKind::Idle | SegKind::Lock
            );
        segs[i].needs_closing =
            !seamless && matches!(segs[i].kind, SegKind::Use | SegKind::Idle | SegKind::Lock);
    }

    // Browser pieces: direct coverage while the frontmost content has a browser tab, plus up to
    // 120s of "linger" (same tab) after switching to a non-browser app, cancelled by Away/Sleep
    // or a clock jump.
    let mut pieces: Vec<Piece> = Vec::new();
    let mut carry: Option<(usize, i64, i64)> = None; // (content idx, orig end real ms, offset)
    for seg in &segs {
        match seg.kind {
            SegKind::Away | SegKind::Sleep => {
                carry = None;
            }
            SegKind::Use | SegKind::Idle | SegKind::Lock => {
                let content_idx = seg.content.unwrap();
                let seg_end = seg.real_start + seg.dur;
                if contents[content_idx].browser.is_some() {
                    push_piece(
                        &mut pieces,
                        seg.real_start,
                        seg_end,
                        seg.offset,
                        content_idx,
                    );
                    carry = Some((content_idx, seg_end, seg.offset));
                } else if let Some((cidx, orig_end, carry_offset)) = carry {
                    if carry_offset == seg.offset {
                        let linger_end = (orig_end + LINGER_MS).min(seg_end);
                        if linger_end > seg.real_start {
                            push_piece(&mut pieces, seg.real_start, linger_end, seg.offset, cidx);
                            if linger_end < seg_end {
                                carry = None; // expired mid-segment
                            } else {
                                carry = Some((cidx, orig_end, carry_offset));
                            }
                        } else {
                            carry = None;
                        }
                    } else {
                        carry = None; // a clock jump cancels lingering
                    }
                }
            }
        }
    }
    // needs_closing for pieces: true unless the next piece starts exactly where this one ends,
    // same offset.
    let plen = pieces.len();
    for i in 0..plen {
        let seamless = i + 1 < plen
            && pieces[i + 1].real_start == pieces[i].real_end
            && pieces[i + 1].offset == pieces[i].offset;
        pieces[i].needs_closing = !seamless;
    }

    Timeline {
        segs,
        contents,
        pieces,
        sys_events,
        total_real_ms: real_elapsed,
    }
}

fn push_piece(pieces: &mut Vec<Piece>, start: i64, end: i64, offset: i64, content: usize) {
    if let Some(last) = pieces.last_mut() {
        if last.real_end == start && last.offset == offset && last.content == content {
            last.real_end = end;
            return;
        }
    }
    pieces.push(Piece {
        real_start: start,
        real_end: end,
        offset,
        content,
        needs_closing: false,
    });
}

/// The bucket identities used by one week's signals.
pub(crate) struct Buckets {
    pub(crate) app: BucketRef,
    pub(crate) window: BucketRef,
    pub(crate) afk: BucketRef,
    pub(crate) system: BucketRef,
    pub(crate) browser: Option<BucketRef>,
}

fn app_obs(window: &WindowContent) -> Observation {
    Observation::App(AppObs {
        app_id: window.app.raw_id.to_string(),
        app_name: window.app.raw_name.to_string(),
    })
}

fn window_obs(window: &WindowContent) -> Observation {
    Observation::Window(WindowObs {
        app_id: window.app.raw_id.to_string(),
        title: window.raw_title.clone(),
        path: window.raw_path.clone(),
        url: window.raw_url.clone(),
        edited: window.edited,
        untitled: window.untitled,
        private: window.private,
    })
}

fn afk_obs(idle: bool) -> Observation {
    Observation::Afk {
        status: if idle { AfkObs::Idle } else { AfkObs::Active },
    }
}

fn browser_obs(bc: &BrowserContent) -> Observation {
    Observation::Browser(BrowserObs {
        url: bc.raw_url.clone(),
        title: bc.raw_title.clone(),
        private: bc.private,
        excluded: false,
    })
}

/// Streams `week.signals()`. Holds only a handful of pending [`Signal`]s at a time.
pub(crate) struct Signals<'a> {
    tl: &'a Timeline,
    buckets: &'a Buckets,
    from_ms: i64,
    seg_i: usize,
    tick: i64, // seconds advanced within the current seg
    piece_i: usize,
    buf: VecDeque<Signal>,
    started: bool,
}

impl<'a> Signals<'a> {
    pub(crate) fn new(tl: &'a Timeline, buckets: &'a Buckets, from_ms: i64) -> Self {
        Signals {
            tl,
            buckets,
            from_ms,
            seg_i: 0,
            tick: 0,
            piece_i: 0,
            buf: VecDeque::new(),
            started: false,
        }
    }

    fn sys_events_at(&self, real_ms: i64, pred: impl Fn(&SysKind) -> bool) -> Vec<Signal> {
        self.tl
            .sys_events
            .iter()
            .filter(|e| e.real_ms == real_ms && pred(&e.kind))
            .map(|e| {
                let ts = self.from_ms + e.real_ms + e.offset;
                let transition = match e.kind {
                    SysKind::Lock => SystemTransition::Lock,
                    SysKind::Unlock => SystemTransition::Unlock,
                    SysKind::Sleep => SystemTransition::Sleep,
                    SysKind::Wake => SystemTransition::Wake,
                    SysKind::ClockJump { delta_ms } => SystemTransition::ClockJump { delta_ms },
                };
                Signal::System(SystemSignal {
                    bucket: self.buckets.system.clone(),
                    ts,
                    transition,
                })
            })
            .collect()
    }

    /// Advance the piece cursor past anything ending at or before `r`, queuing a closing
    /// heartbeat for any piece that needs one.
    fn flush_pieces_up_to(&mut self, r: i64) {
        while self.piece_i < self.tl.pieces.len() && self.tl.pieces[self.piece_i].real_end <= r {
            let piece = &self.tl.pieces[self.piece_i];
            if piece.needs_closing {
                let bc = self.tl.contents[piece.content].browser.as_ref().unwrap();
                let ts = self.from_ms + piece.real_end + piece.offset;
                self.buf.push_back(Signal::Heartbeat(Heartbeat {
                    bucket: self.buckets.browser.clone().unwrap(),
                    ts,
                    obs: browser_obs(bc),
                }));
            }
            self.piece_i += 1;
        }
    }

    fn browser_heartbeat_at(&mut self, r: i64) -> Option<Signal> {
        self.flush_pieces_up_to(r);
        let piece = self.tl.pieces.get(self.piece_i)?;
        if piece.real_start <= r && r < piece.real_end {
            let bc = self.tl.contents[piece.content].browser.as_ref().unwrap();
            let ts = self.from_ms + r + piece.offset;
            Some(Signal::Heartbeat(Heartbeat {
                bucket: self.buckets.browser.clone().unwrap(),
                ts,
                obs: browser_obs(bc),
            }))
        } else {
            None
        }
    }

    /// Emit one regular tick's heartbeats (app/window/afk + browser) for a tracked seg.
    fn emit_tick(&mut self, seg_idx: usize, r: i64) {
        let seg = &self.tl.segs[seg_idx];
        let content = &self.tl.contents[seg.content.unwrap()];
        let ts = self.from_ms + r + seg.offset;
        self.buf.push_back(Signal::Heartbeat(Heartbeat {
            bucket: self.buckets.app.clone(),
            ts,
            obs: app_obs(&content.window),
        }));
        self.buf.push_back(Signal::Heartbeat(Heartbeat {
            bucket: self.buckets.window.clone(),
            ts,
            obs: window_obs(&content.window),
        }));
        let idle = matches!(seg.kind, SegKind::Idle | SegKind::Lock);
        self.buf.push_back(Signal::Heartbeat(Heartbeat {
            bucket: self.buckets.afk.clone(),
            ts,
            obs: afk_obs(idle),
        }));
        if self.buckets.browser.is_some() {
            if let Some(sig) = self.browser_heartbeat_at(r) {
                self.buf.push_back(sig);
            }
        }
    }

    /// Emit the closing heartbeats for a seg that needs one (app/window/afk only; browser
    /// closing is handled by the piece cursor).
    fn emit_seg_closing(&mut self, seg_idx: usize) {
        let seg = &self.tl.segs[seg_idx];
        if !seg.needs_closing {
            return;
        }
        let content = &self.tl.contents[seg.content.unwrap()];
        let r = seg.real_start + seg.dur;
        let ts = self.from_ms + r + seg.offset;
        self.buf.push_back(Signal::Heartbeat(Heartbeat {
            bucket: self.buckets.app.clone(),
            ts,
            obs: app_obs(&content.window),
        }));
        self.buf.push_back(Signal::Heartbeat(Heartbeat {
            bucket: self.buckets.window.clone(),
            ts,
            obs: window_obs(&content.window),
        }));
        let idle = matches!(seg.kind, SegKind::Idle | SegKind::Lock);
        self.buf.push_back(Signal::Heartbeat(Heartbeat {
            bucket: self.buckets.afk.clone(),
            ts,
            obs: afk_obs(idle),
        }));
    }

    /// Advance the state machine until at least one signal is buffered, or the week ends.
    fn refill(&mut self) {
        if !self.started {
            // System events at the very first instant (the week usually starts asleep) have no
            // preceding segment whose boundary would emit them.
            self.started = true;
            let first = self.sys_events_at(0, |_| true);
            self.buf.extend(first);
        }
        while self.buf.is_empty() && self.seg_i < self.tl.segs.len() {
            let seg_idx = self.seg_i;
            let dur_secs = self.tl.segs[seg_idx].dur / PULSE_MS;
            let tracked = matches!(
                self.tl.segs[seg_idx].kind,
                SegKind::Use | SegKind::Idle | SegKind::Lock
            );
            if self.tick < dur_secs && !tracked {
                // Away/Sleep: no heartbeats at all; skip straight to the boundary.
                self.tick = dur_secs;
            } else if self.tick < dur_secs {
                // A regular tick inside this seg.
                let r = self.tl.segs[seg_idx].real_start + self.tick * PULSE_MS;
                self.emit_tick(seg_idx, r);
                self.tick += 1;
            } else {
                // End of this seg: closing beats, then boundary sys events, in order.
                let r = self.tl.segs[seg_idx].real_start + self.tl.segs[seg_idx].dur;
                self.emit_seg_closing(seg_idx);
                self.flush_pieces_up_to(r);
                let pre = self.sys_events_at(r, |k| {
                    matches!(
                        k,
                        SysKind::Unlock | SysKind::Wake | SysKind::ClockJump { .. }
                    )
                });
                for s in pre {
                    self.buf.push_back(s);
                }
                let post = self.sys_events_at(r, |k| matches!(k, SysKind::Lock | SysKind::Sleep));
                for s in post {
                    self.buf.push_back(s);
                }
                self.seg_i += 1;
                self.tick = 0;
            }
        }
        if self.seg_i >= self.tl.segs.len() {
            // Flush any remaining piece closing beat at the very end of the week.
            self.flush_pieces_up_to(self.tl.total_real_ms);
        }
    }
}

impl<'a> Iterator for Signals<'a> {
    type Item = Signal;

    fn next(&mut self) -> Option<Signal> {
        if self.buf.is_empty() {
            self.refill();
        }
        self.buf.pop_front()
    }
}

#[cfg(test)]
mod perf_tests {
    use super::*;
    use crate::content::{App, Expect, WindowContent};
    use kudu_capture::BucketKind;

    fn buckets() -> Buckets {
        Buckets {
            app: BucketRef::new(BucketKind::App, "w", "h"),
            window: BucketRef::new(BucketKind::Window, "w", "h"),
            afk: BucketRef::new(BucketKind::Afk, "w", "h"),
            system: BucketRef::new(BucketKind::System, "w", "h"),
            browser: None,
        }
    }

    #[test]
    fn throughput_micro() {
        const APP: App = App::new("com.x.y", "Y", "com.x.y");
        let mut script = Script::new();
        let w = WindowContent::new(&APP, "t", Expect::none());
        script.r#use(w, 2000); // 2000 seconds => 2000 ticks
        let tl = build_timeline(&script);
        let buckets = buckets();
        let t0 = std::time::Instant::now();
        let n = Signals::new(&tl, &buckets, 0).count();
        eprintln!("n={} elapsed={:?}", n, t0.elapsed());
        // 2000 ticks * 3 buckets (app/window/afk), plus one closing beat per bucket at the very
        // end of the (single-seg) week.
        assert_eq!(n, 2000 * 3 + 3);
        assert!(
            t0.elapsed().as_secs() < 5,
            "throughput regression: {:?}",
            t0.elapsed()
        );
    }

    /// Regression test: Away/Sleep segments must not hang the iterator (there are no
    /// heartbeats to emit while untracked, but the state machine must still advance).
    #[test]
    fn away_and_sleep_do_not_hang() {
        const APP: App = App::new("com.x.y", "Y", "com.x.y");
        let mut script = Script::new();
        let w = WindowContent::new(&APP, "t", Expect::none());
        script.r#use(w.clone(), 10);
        script.away(120);
        script.r#use(w.clone(), 10);
        script.sleep(3600);
        script.r#use(w, 10);
        let tl = build_timeline(&script);
        let buckets = buckets();
        let t0 = std::time::Instant::now();
        let n = Signals::new(&tl, &buckets, 0).count();
        eprintln!("n={} elapsed={:?}", n, t0.elapsed());
        assert!(
            t0.elapsed().as_secs() < 5,
            "hung on Away/Sleep: {:?}",
            t0.elapsed()
        );
    }
}
