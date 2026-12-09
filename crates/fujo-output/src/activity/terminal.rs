use crate::Output;
use crate::State;
use crate::TerminalSize;
use crate::lock;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::thread::{self};
use std::time::Duration;

const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
pub(super) const TICK: Duration = Duration::from_millis(80);

pub(crate) struct Activities {
    pub(super) active: Vec<Line>,
    next_id: u64,
    /// Terminal rows the current frame occupies.
    drawn: usize,
    pub(crate) line_start: bool,
    /// Rows available to a block of concurrent lines.
    rows: usize,
}
impl Default for Activities {
    fn default() -> Self {
        Self {
            active: vec![],
            next_id: 0,
            drawn: 0,
            line_start: true,
            rows: 0,
        }
    }
}
pub(super) struct Line {
    pub(super) id: u64,
    pub(super) label: String,
    pub(super) kind: Kind,
    concurrent: bool,
}
pub(super) enum Kind {
    Spinner(usize),
    Progress { current: u64, total: u64 },
}
impl Line {
    fn render(&self) -> String {
        match self.kind {
            Kind::Spinner(frame) => format!("{} {}", FRAMES[frame], self.label),
            Kind::Progress { current, total } => {
                let percent = if total == 0 {
                    100
                } else {
                    (u128::from(current) * 100 / u128::from(total)) as usize
                };
                let filled = percent / 5;
                format!(
                    "{} [{}{}] {percent:>3}% {current}/{total}",
                    self.label,
                    "=".repeat(filled),
                    " ".repeat(20 - filled)
                )
            }
        }
    }
}
impl Activities {
    /// The lines to draw: the newest activity alone, or every concurrent
    /// one when the newest is concurrent. A block taller than the terminal
    /// ends in a count of the lines left out.
    fn frame(&self) -> Vec<String> {
        let Some(last) = self.active.last() else {
            return vec![];
        };
        if !last.concurrent {
            return vec![last.render()];
        }
        let mut lines: Vec<_> = self
            .active
            .iter()
            .filter(|line| line.concurrent)
            .map(Line::render)
            .collect();
        let capacity = self.rows.saturating_sub(1).max(1);
        if lines.len() > capacity {
            let hidden = lines.len() - capacity + 1;
            lines.truncate(capacity - 1);
            lines.push(format!("{hidden} more activities"));
        }
        lines
    }
    fn shows(&self, id: u64) -> bool {
        let Some(last) = self.active.last() else {
            return false;
        };
        last.id == id
            || (last.concurrent
                && self
                    .active
                    .iter()
                    .any(|line| line.id == id && line.concurrent))
    }
}
impl State {
    pub(crate) fn clear_activity(&mut self) {
        match std::mem::take(&mut self.activities.drawn) {
            0 => {}
            1 => {
                self.emit("\r\x1b[2K", true, false);
            }
            rows => {
                self.emit(&format!("\r\x1b[{}A\x1b[J", rows - 1), true, false);
            }
        }
    }
    pub(crate) fn render_activity(&mut self) {
        if !self.activities.line_start || self.error.is_some() {
            return;
        }
        let frame = self.activities.frame();
        if frame.is_empty() {
            return;
        }
        self.clear_activity();
        if self
            .activities
            .active
            .last()
            .is_some_and(|line| line.concurrent)
        {
            // Wrapping is off so that each activity occupies one terminal row,
            // also when one activity is left in the block.
            self.emit(
                &format!("\x1b[?7l{}\x1b[?7h", frame.join("\n")),
                true,
                false,
            );
        } else {
            self.emit(&frame[0], true, false);
        }
        self.activities.drawn = frame.len();
    }
    pub(super) fn begin_activity(
        &mut self,
        label: String,
        kind: Kind,
        concurrent: bool,
        size: Option<TerminalSize>,
    ) -> u64 {
        let id = self.activities.next_id;
        self.activities.next_id += 1;
        if let Some(size) = size {
            self.activities.rows = size.rows.into();
        }
        self.activities.active.push(Line {
            id,
            label,
            kind,
            concurrent,
        });
        self.render_activity();
        id
    }
    fn tick(&mut self, id: u64) {
        if let Some(line) = self.activities.active.iter_mut().find(|line| line.id == id)
            && let Kind::Spinner(frame) = &mut line.kind
        {
            *frame = (*frame + 1) % FRAMES.len();
            if self.activities.shows(id) {
                self.render_activity();
            }
        }
    }
}

pub(super) struct Ticker {
    stop: mpsc::Sender<()>,
    thread: JoinHandle<()>,
}
impl Ticker {
    pub(super) fn start(output: &Output, id: u64) -> Option<Self> {
        {
            output.state().stderr.as_ref()?;
            let state = Arc::downgrade(&output.state);
            let (stop, stopped) = mpsc::channel();
            match thread::Builder::new()
                .name("terminal-spinner".into())
                .spawn(move || {
                    while matches!(
                        stopped.recv_timeout(TICK),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        let Some(state) = state.upgrade() else { break };
                        let mut state = lock(&state);
                        if state.error.is_some() {
                            break;
                        }
                        state.tick(id);
                    }
                }) {
                Ok(thread) => Some(Ticker { stop, thread }),
                Err(error) => {
                    output.state().error.get_or_insert_with(|| error.into());
                    None
                }
            }
        }
    }
    pub(super) fn stop(self) {
        let _ = self.stop.send(());
        let _ = self.thread.join();
    }
}
