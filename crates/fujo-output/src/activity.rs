use super::ActivityEvent;
use super::Output;

#[cfg(feature = "terminal-activity")]
mod terminal;
#[cfg(feature = "terminal-activity")]
pub(super) use terminal::Activities;
#[cfg(feature = "terminal-activity")]
use terminal::Kind;
#[cfg(feature = "terminal-activity")]
use terminal::Ticker;

/// How an activity shares the terminal with the others.
///
/// By default the newest activity owns the single activity line, and an
/// outer one returns when it ends. Concurrent activities each keep a line
/// of their own in one block, and finish independently.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActivityOptions {
    pub concurrent: bool,
}
impl ActivityOptions {
    /// Options for an activity that renders beside other concurrent ones.
    ///
    /// The block needs the terminal's dimensions. Without them each
    /// activity writes its label once and its outcome when it ends.
    pub fn concurrent() -> Self {
        Self { concurrent: true }
    }
}
/// Where an activity appears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "terminal-activity"), allow(dead_code))]
enum Shown {
    /// Nowhere: piped, quiet, or JSON output.
    Hidden,
    /// On an animated terminal line.
    Line(u64),
    /// As a start line and an outcome line, without animation.
    Static,
}

impl Output {
    pub fn spinner(&self, label: impl Into<String>) -> Spinner {
        self.spinner_with(label, ActivityOptions::default())
    }
    /// Start a spinner with explicit [`ActivityOptions`].
    pub fn spinner_with(&self, label: impl Into<String>, options: ActivityOptions) -> Spinner {
        let label = label.into();
        let shown = self.begin_activity(&label, None, options);
        #[cfg(feature = "terminal-activity")]
        let ticker = match shown {
            Shown::Line(id) => Ticker::start(self, id),
            _ => None,
        };
        Spinner {
            output: self.clone(),
            label,
            shown,
            #[cfg(feature = "terminal-activity")]
            ticker,
            finished: false,
        }
    }
    pub fn progress(&self, label: impl Into<String>, total: u64) -> Progress {
        self.progress_with(label, total, ActivityOptions::default())
    }
    /// Start a progress bar with explicit [`ActivityOptions`].
    pub fn progress_with(
        &self,
        label: impl Into<String>,
        total: u64,
        options: ActivityOptions,
    ) -> Progress {
        let label = label.into();
        let shown = self.begin_activity(&label, Some(total), options);
        Progress {
            output: self.clone(),
            label,
            total,
            current: 0,
            shown,
            finished: false,
        }
    }
    fn begin_activity(&self, label: &str, total: Option<u64>, options: ActivityOptions) -> Shown {
        self.event(ActivityEvent::Start {
            label: label.into(),
        });
        #[cfg(feature = "terminal-activity")]
        {
            if !self.activity_visible() {
                return Shown::Hidden;
            }
            let size = self
                .options
                .terminal_size
                .filter(|size| size.rows > 1 && size.columns > 0);
            let mut state = self.state();
            if options.concurrent && size.is_none() {
                state.write(&format!("{label}\n"), true);
                return Shown::Static;
            }
            Shown::Line(state.begin_activity(
                label.into(),
                total.map_or(Kind::Spinner(0), |total| Kind::Progress {
                    current: 0,
                    total,
                }),
                options.concurrent,
                size,
            ))
        }
        #[cfg(not(feature = "terminal-activity"))]
        {
            let _ = (total, options);
            Shown::Hidden
        }
    }
    fn end_activity(&self, shown: Shown, label: String, success: bool) {
        let mut state = self.state();
        state.events.push(ActivityEvent::Finish {
            label: label.clone(),
            success,
        });
        #[cfg(feature = "terminal-activity")]
        {
            if let Shown::Line(id) = shown {
                state.clear_activity();
                state.activities.active.retain(|line| line.id != id);
            }
            if shown != Shown::Hidden {
                let symbol = if success { "✓" } else { "✗" };
                state.write(&format!("{symbol} {label}\n"), true);
            }
        }
        #[cfg(not(feature = "terminal-activity"))]
        let _ = shown;
    }
}

pub struct Spinner {
    output: Output,
    label: String,
    shown: Shown,
    #[cfg(feature = "terminal-activity")]
    ticker: Option<Ticker>,
    finished: bool,
}
impl std::fmt::Debug for Spinner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Spinner")
            .field("output", &self.output)
            .field("label", &self.label)
            .field("shown", &self.shown)
            .field("finished", &self.finished)
            .finish_non_exhaustive()
    }
}
impl Spinner {
    pub fn update(&mut self, label: impl Into<String>) {
        self.label = label.into();
        #[cfg(feature = "terminal-activity")]
        {
            let mut state = self.output.state();
            if let Some(line) = state
                .activities
                .active
                .iter_mut()
                .find(|line| Shown::Line(line.id) == self.shown)
            {
                line.label.clone_from(&self.label);
                state.render_activity();
            }
        }
    }
    pub fn succeed(mut self, message: impl Into<String>) {
        self.finish(message.into(), true);
    }
    pub fn fail(mut self, message: impl Into<String>) {
        self.finish(message.into(), false);
    }
    /// End the spinner with a message built from an outcome.
    ///
    /// `succeed` reads the value and `fail` the error, so the final line can
    /// report what happened. The outcome is returned unchanged.
    ///
    /// ```
    /// use fujo_output::Output;
    ///
    /// let out = Output::capture(Default::default());
    /// let parsed: Result<u32, _> = out.spinner("Counting").settle(
    ///     "42".parse::<u32>(),
    ///     |count| format!("Counted {count} files"),
    ///     |error| format!("Counting failed: {error}"),
    /// );
    /// assert_eq!(parsed, Ok(42));
    /// ```
    pub fn settle<T, E>(
        self,
        outcome: std::result::Result<T, E>,
        succeed: impl FnOnce(&T) -> String,
        fail: impl FnOnce(&E) -> String,
    ) -> std::result::Result<T, E> {
        match &outcome {
            Ok(value) => self.succeed(succeed(value)),
            Err(error) => self.fail(fail(error)),
        }
        outcome
    }
    /// Run `work` while the spinner turns, then [`settle`](Self::settle) it.
    ///
    /// `work` receives the spinner so it can update the label.
    pub fn wrap<T, E>(
        mut self,
        work: impl FnOnce(&mut Self) -> std::result::Result<T, E>,
        succeed: impl FnOnce(&T) -> String,
        fail: impl FnOnce(&E) -> String,
    ) -> std::result::Result<T, E> {
        let outcome = work(&mut self);
        self.settle(outcome, succeed, fail)
    }
    /// Await `work` while the spinner turns, then [`settle`](Self::settle) it.
    pub async fn wrap_future<T, E>(
        self,
        work: impl Future<Output = std::result::Result<T, E>>,
        succeed: impl FnOnce(&T) -> String,
        fail: impl FnOnce(&E) -> String,
    ) -> std::result::Result<T, E> {
        let outcome = work.await;
        self.settle(outcome, succeed, fail)
    }
    fn finish(&mut self, label: String, success: bool) {
        #[cfg(feature = "terminal-activity")]
        if let Some(ticker) = self.ticker.take() {
            ticker.stop();
        }
        self.finished = true;
        self.output.end_activity(self.shown, label, success);
    }
}
impl Drop for Spinner {
    fn drop(&mut self) {
        if !self.finished {
            self.finish(self.label.clone(), false);
        }
    }
}

#[derive(Debug)]
pub struct Progress {
    output: Output,
    label: String,
    total: u64,
    current: u64,
    shown: Shown,
    finished: bool,
}
impl Progress {
    pub fn update(&mut self, current: u64) {
        self.current = current.min(self.total);
        let mut state = self.output.state();
        state.events.push(ActivityEvent::Update {
            label: self.label.clone(),
            current: self.current,
            total: self.total,
        });
        #[cfg(feature = "terminal-activity")]
        if let Some(line) = state
            .activities
            .active
            .iter_mut()
            .find(|line| Shown::Line(line.id) == self.shown)
        {
            line.kind = Kind::Progress {
                current: self.current,
                total: self.total,
            };
            state.render_activity();
        }
    }
    pub fn increment(&mut self, delta: u64) {
        self.update(self.current.saturating_add(delta));
    }
    pub fn done(mut self, message: impl Into<String>) {
        self.finish(message.into(), true);
    }
    pub fn fail(mut self, message: impl Into<String>) {
        self.finish(message.into(), false);
    }
    fn finish(&mut self, label: String, success: bool) {
        self.finished = true;
        self.output.end_activity(self.shown, label, success);
    }
}
impl Drop for Progress {
    fn drop(&mut self) {
        if !self.finished {
            self.finish(self.label.clone(), false);
        }
    }
}

#[cfg(all(test, feature = "terminal-activity"))]
mod tests {
    use super::terminal::TICK;
    use super::*;
    use crate::Capture;
    use crate::OutputOptions;
    use crate::Verbosity;
    use std::io::Write;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::mpsc;
    use std::time::Duration;
    use std::time::Instant;

    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);
    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Buffer {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }
    fn tty() -> OutputOptions {
        OutputOptions {
            tty: true,
            ..Default::default()
        }
    }

    #[test]
    fn spinner_ticks_while_handler_waits_and_stops_before_finish_or_drop_returns() {
        struct Notify(mpsc::Sender<String>);
        impl Write for Notify {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0
                    .send(String::from_utf8_lossy(bytes).into_owned())
                    .unwrap();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        for completion in ["success", "failure", "drop"] {
            let (tx, rx) = mpsc::channel();
            let out = Output::with_writers(std::io::sink(), Notify(tx), tty());
            let spinner = out.spinner("waiting");
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let text = rx
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .expect("spinner did not tick");
                if text.contains("⠙ waiting") {
                    break;
                }
            }
            match completion {
                "success" => spinner.succeed("finished"),
                "failure" => spinner.fail("failed"),
                _ => drop(spinner),
            }
            let remaining: String = rx.try_iter().collect();
            assert!(remaining.ends_with('\n'));
            assert_eq!(
                rx.recv_timeout(TICK * 2),
                Err(mpsc::RecvTimeoutError::Timeout)
            );
            assert_eq!(out.events().len(), 2);
            assert!(!out.captured().stderr.contains('\x1b'));
            assert!(!out.captured().stderr.contains('⠙'));
            out.finish().unwrap();
        }
    }

    #[test]
    fn status_tables_and_partial_writes_preserve_the_shared_line() {
        let buffer = Buffer::default();
        let out = Output::with_writers(buffer.clone(), buffer.clone(), tty());
        let mut progress = out.progress("files", 2);
        out.status("message");
        out.table(
            &[serde_json::json!({"name":"one"})],
            &[crate::Column::new("name", "Name")],
            crate::TableFormat::Pretty,
        )
        .unwrap();
        out.raw_stdout("partial");
        progress.update(1);
        assert!(buffer.text().ends_with("partial"));
        out.raw_stdout(" line\n");
        assert!(
            buffer
                .text()
                .ends_with("files [==========          ]  50% 1/2")
        );
        progress.done("done");
        let text = buffer.text();
        assert!(text.contains("\r\x1b[2Kmessage\nfiles ["));
        assert!(text.contains("\r\x1b[2KName\none\nfiles ["));
        assert!(text.ends_with("\r\x1b[2K✓ done\n"));
        assert_eq!(
            out.captured(),
            Capture {
                stdout: "Name\none\npartial line\n".into(),
                stderr: "message\n✓ done\n".into()
            }
        );
    }

    #[test]
    fn errors_from_timer_writes_reach_finish_and_stop_further_ticks() {
        struct FailsAfterStart {
            first: bool,
            failed: mpsc::Sender<()>,
        }
        impl Write for FailsAfterStart {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if std::mem::take(&mut self.first) {
                    return Ok(bytes.len());
                }
                self.failed.send(()).unwrap();
                Err(std::io::Error::other("terminal disconnected"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (tx, rx) = mpsc::channel();
        let out = Output::with_writers(
            std::io::sink(),
            FailsAfterStart {
                first: true,
                failed: tx,
            },
            tty(),
        );
        let spinner = out.spinner("work");
        rx.recv_timeout(Duration::from_secs(3))
            .expect("timer did not write");
        assert_eq!(out.finish().unwrap_err().code, "IO_ERROR");
        let _ = rx.try_iter().count();
        assert_eq!(
            rx.recv_timeout(TICK * 2),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        drop(spinner);
        assert_eq!(out.events().len(), 2);
    }

    #[test]
    fn a_panicking_timer_write_poisons_the_lock_without_breaking_completion() {
        struct PanicsAfterStart {
            writes: usize,
            panicked: mpsc::Sender<()>,
        }
        impl Write for PanicsAfterStart {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.writes += 1;
                if self.writes != 2 {
                    return Ok(bytes.len());
                }
                self.panicked.send(()).unwrap();
                panic!("terminal writer panicked on a background tick");
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (tx, rx) = mpsc::channel();
        let out = Output::with_writers(
            std::io::sink(),
            PanicsAfterStart {
                writes: 0,
                panicked: tx,
            },
            tty(),
        );
        let spinner = out.spinner("work");
        rx.recv_timeout(Duration::from_secs(3))
            .expect("timer did not write");
        let deadline = Instant::now() + Duration::from_secs(3);
        while !out.state.is_poisoned() {
            assert!(Instant::now() < deadline, "lock was not poisoned");
            std::thread::sleep(Duration::from_millis(5));
        }
        spinner.succeed("done");
        assert_eq!(out.events().len(), 2);
        assert!(out.captured().stderr.ends_with("✓ done\n"));
        drop(out.spinner("again"));
        assert_eq!(out.events().len(), 4);
    }

    #[test]
    fn nested_handles_restore_outer_activity_and_clamp_progress_without_overflow() {
        let buffer = Buffer::default();
        let out = Output::with_writers(std::io::sink(), buffer.clone(), tty());
        let mut outer = out.progress("outer", u64::MAX);
        let inner = out.progress("inner", 0);
        outer.increment(u64::MAX);
        assert!(
            buffer
                .text()
                .ends_with("inner [====================] 100% 0/0")
        );
        inner.done("inner done");
        assert!(buffer.text().ends_with(&format!(
            "outer [====================] 100% {0}/{0}",
            u64::MAX
        )));
        outer.increment(1);
        drop(outer);
        assert!(buffer.text().ends_with("✗ outer\n"));
        assert_eq!(out.events().len(), 6);
    }

    #[test]
    fn json_quiet_and_piped_outputs_never_render_activity_frames() {
        for options in [
            OutputOptions::default(),
            OutputOptions {
                json: true,
                ..tty()
            },
            OutputOptions {
                verbosity: Verbosity::Quiet,
                ..tty()
            },
        ] {
            let buffer = Buffer::default();
            let out = Output::with_writers(buffer.clone(), buffer.clone(), options);
            let mut spinner = out.spinner("hidden");
            assert!(spinner.ticker.is_none());
            spinner.update("still hidden");
            let mut progress = out.progress("hidden", 1);
            progress.increment(1);
            progress.done("done");
            spinner.succeed("done");
            assert!(buffer.text().is_empty());
            assert_eq!(out.events().len(), 5);
        }
        let out = Output::capture(tty());
        assert!(out.spinner("capture has no timer").ticker.is_none());
    }

    #[test]
    fn raw_stderr_clears_the_activity_line_and_redraws_after_a_newline() {
        let buffer = Buffer::default();
        let out = Output::with_writers(std::io::sink(), buffer.clone(), tty());
        let progress = out.progress("files", 2);
        assert!(
            buffer
                .text()
                .ends_with("files [                    ]   0% 0/2")
        );
        out.raw_stderr("Name?\n> ");
        assert!(buffer.text().ends_with("\r\x1b[2KName?\n> "));
        out.raw_stderr("Ada\n");
        assert!(
            buffer
                .text()
                .ends_with("> Ada\nfiles [                    ]   0% 0/2")
        );
        progress.done("done");
        assert_eq!(out.captured().stderr, "Name?\n> Ada\n✓ done\n");
    }

    fn sized(rows: u16) -> OutputOptions {
        OutputOptions {
            terminal_size: Some(crate::TerminalSize { columns: 80, rows }),
            ..tty()
        }
    }

    #[test]
    fn concurrent_activities_share_a_block_and_finish_independently() {
        let buffer = Buffer::default();
        let out = Output::with_writers(std::io::sink(), buffer.clone(), sized(24));
        let options = ActivityOptions::concurrent();
        let mut first = out.progress_with("first", 2, options);
        let mut second = out.progress_with("second", 4, options);
        assert!(buffer.text().ends_with(
            "\x1b[?7lfirst [                    ]   0% 0/2\nsecond [                    ]   0% 0/4\x1b[?7h"
        ));
        second.update(2);
        assert!(buffer.text().ends_with(
            "\r\x1b[1A\x1b[J\x1b[?7lfirst [                    ]   0% 0/2\nsecond [==========          ]  50% 2/4\x1b[?7h"
        ));
        // A message is written above the block, which is then drawn again.
        out.status("note");
        assert!(
            buffer
                .text()
                .contains("\r\x1b[1A\x1b[Jnote\n\x1b[?7lfirst [")
        );
        // The first to finish leaves the other in place, still on one row.
        first.update(2);
        first.done("first done");
        assert!(buffer.text().ends_with(
            "\r\x1b[1A\x1b[J✓ first done\n\x1b[?7lsecond [==========          ]  50% 2/4\x1b[?7h"
        ));
        second.fail("second failed");
        assert!(buffer.text().ends_with("\r\x1b[2K✗ second failed\n"));
        assert_eq!(
            out.captured().stderr,
            "note\n✓ first done\n✗ second failed\n"
        );
        assert_eq!(out.events().len(), 6);
    }

    #[test]
    fn a_concurrent_block_never_outgrows_the_terminal() {
        let buffer = Buffer::default();
        let out = Output::with_writers(std::io::sink(), buffer.clone(), sized(4));
        let handles: Vec<_> = (0..5)
            .map(|index| {
                out.progress_with(format!("job {index}"), 1, ActivityOptions::concurrent())
            })
            .collect();
        let text = buffer.text();
        let frame = text.rsplit("\x1b[?7l").next().unwrap();
        assert_eq!(frame.lines().count(), 3);
        assert!(frame.starts_with("job 0 ["), "{frame}");
        assert!(frame.ends_with("3 more activities\x1b[?7h"), "{frame}");
        drop(handles);
        assert!(buffer.text().ends_with("✗ job 4\n"));
    }

    #[test]
    fn a_concurrent_spinner_keeps_turning_beside_another_activity() {
        let buffer = Buffer::default();
        let out = Output::with_writers(std::io::sink(), buffer.clone(), sized(24));
        let spinner = out.spinner_with("fetch", ActivityOptions::concurrent());
        let progress = out.progress_with("unpack", 1, ActivityOptions::concurrent());
        let deadline = Instant::now() + Duration::from_secs(3);
        while !buffer.text().contains("⠙ fetch\nunpack [") {
            assert!(
                Instant::now() < deadline,
                "spinner did not tick in the block"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        // A plain activity takes the line alone until it ends.
        let exclusive = out.progress("exclusive", 1);
        assert!(
            buffer
                .text()
                .ends_with("exclusive [                    ]   0% 0/1")
        );
        exclusive.done("exclusive done");
        progress.done("unpacked");
        spinner.succeed("fetched");
        assert_eq!(
            out.captured().stderr,
            "✓ exclusive done\n✓ unpacked\n✓ fetched\n"
        );
    }

    #[test]
    fn concurrent_activities_are_static_without_terminal_dimensions() {
        for size in [
            None,
            Some(crate::TerminalSize {
                columns: 80,
                rows: 1,
            }),
        ] {
            let buffer = Buffer::default();
            let options = OutputOptions {
                terminal_size: size,
                ..tty()
            };
            let out = Output::with_writers(std::io::sink(), buffer.clone(), options);
            let mut spinner = out.spinner_with("fetch", ActivityOptions::concurrent());
            assert!(spinner.ticker.is_none());
            let mut progress = out.progress_with("unpack", 2, ActivityOptions::concurrent());
            spinner.update("still fetching");
            progress.increment(1);
            progress.done("unpacked");
            spinner.succeed("fetched");
            assert_eq!(buffer.text(), "fetch\nunpack\n✓ unpacked\n✓ fetched\n");
            assert_eq!(out.events().len(), 5);
        }
        // Hidden output stays hidden.
        let out = Output::capture(OutputOptions::default());
        out.spinner_with("quiet", ActivityOptions::concurrent())
            .succeed("done");
        assert_eq!(out.captured().stderr, "");
    }

    #[test]
    fn a_spinner_reports_an_outcome_through_callbacks() {
        let out = Output::capture(tty());
        let count: Result<u32, String> = out.spinner("Counting").wrap(
            |spinner| {
                spinner.update("Still counting");
                Ok(3)
            },
            |count| format!("Counted {count}"),
            |error| format!("Failed: {error}"),
        );
        assert_eq!(count, Ok(3));
        let failed: Result<u32, String> = out.spinner("Counting").settle(
            Err("disk full".into()),
            |count| format!("Counted {count}"),
            |error| format!("Failed: {error}"),
        );
        assert_eq!(failed, Err("disk full".into()));
        assert_eq!(out.captured().stderr, "✓ Counted 3\n✗ Failed: disk full\n");
        let events = serde_json::to_value(out.events()).unwrap();
        assert_eq!(events[1]["success"], true);
        assert_eq!(
            events[3],
            serde_json::json!({"kind": "finish", "label": "Failed: disk full", "success": false})
        );
    }

    #[test]
    fn handles_expose_their_state_through_debug() {
        let out = Output::capture(Default::default());
        let spinner = out.spinner("work");
        assert!(format!("{spinner:?}").starts_with("Spinner { output: Output {"));
        assert!(format!("{:?}", out.progress("items", 2)).contains("total: 2"));
    }

    /// The rows a terminal of this width shows after the text is written.
    fn screen(text: &str, columns: usize) -> Vec<String> {
        let mut rows = vec![vec![]];
        let (mut row, mut column, mut wrap) = (0, 0, true);
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            match c {
                '\r' => column = 0,
                '\n' => (row, column) = (row + 1, 0),
                '\x1b' => {
                    assert_eq!(chars.next(), Some('['));
                    let mut sequence = String::new();
                    while !sequence.ends_with(|c: char| c.is_ascii_alphabetic()) {
                        sequence.push(chars.next().unwrap());
                    }
                    match sequence.as_str() {
                        "2K" => rows[row].clear(),
                        "J" => {
                            rows[row].truncate(column);
                            rows.truncate(row + 1);
                        }
                        "?7l" => wrap = false,
                        "?7h" => wrap = true,
                        up => row -= up.strip_suffix('A').unwrap().parse::<usize>().unwrap(),
                    }
                }
                c => {
                    if column == columns && wrap {
                        (row, column) = (row + 1, 0);
                    } else if column == columns {
                        column -= 1;
                    }
                    if rows.len() <= row {
                        rows.resize(row + 1, vec![]);
                    }
                    if rows[row].len() <= column {
                        rows[row].resize(column + 1, ' ');
                    }
                    rows[row][column] = c;
                    column += 1;
                }
            }
            if rows.len() <= row {
                rows.resize(row + 1, vec![]);
            }
        }
        rows.iter().map(|row| row.iter().collect()).collect()
    }

    #[test]
    fn a_lone_concurrent_activity_wider_than_the_terminal_keeps_to_one_row() {
        let buffer = Buffer::default();
        let out = Output::with_writers(std::io::sink(), buffer.clone(), sized(24));
        let options = ActivityOptions::concurrent();
        let first = out.progress_with("first", 1, options);
        let mut second = out.progress_with("x".repeat(100), 4, options);
        first.done("first done");
        // One activity is left in the block, and it is wider than 80 columns.
        let wide = format!("{} [                    ]   0% 0/4", "x".repeat(100));
        assert!(
            buffer.text().ends_with(&format!("\x1b[?7l{wide}\x1b[?7h")),
            "{:?}",
            buffer.text()
        );
        second.update(2);
        second.done("second done");
        assert_eq!(
            screen(&buffer.text(), 80),
            ["✓ first done", "✓ second done", ""]
        );
    }
}
