//! The loop of the line-mode terminal.

use std::io::{self, BufRead, Write};

use kosmo_sdk::kosmo_jobs::stub::{HostStub, WorkerNotStarted};
use kosmo_sdk::kosmo_jobs::{JobBackend, JobClock, JobLayer, Limits, Operation, SessionId};
use kosmo_sdk::kosmo_math_kalyx::{KalyxPreparer, KalyxRunner, OperandRole};
use kosmo_sdk::kosmo_math_model::Snapshot;
use kosmo_sdk::kosmo_math_model::display::Freshness;
use kosmo_sdk::kosmo_math_model::presentation::Charset;
use kosmo_sdk::kosmo_math_model::version::Judgement;
use kosmo_sdk::kosmo_scratchpad::{Prepared, Scratchpad};

use kosmo_sdk::kosmo_ui::EVALUATE_SELECTION;

use crate::command::{Command, parse};
use crate::enter::{enter_with_keymap, operand_line};
use crate::line::{MAX_LINE_BYTES, Read, read_line};
use crate::output::{self, Written, write_line};

/// The job layer of the terminal: the host stub with the kalyx runner.
pub type Layer = JobLayer<HostStub<KalyxPreparer>>;

/// The job layer of the terminal on `clock`: the host stub, whose worker
/// thread runs from now on, with the kalyx runner, which reads a fork of the
/// clock. The job layer reads the clock when it accepts a submission with a
/// time limit.
///
/// # Errors
///
/// [`WorkerNotStarted`] when the worker thread cannot be created.
pub fn job_layer(clock: Box<dyn JobClock>) -> Result<Layer, WorkerNotStarted> {
    let stub = HostStub::new(KalyxPreparer::new(), KalyxRunner::new(clock.fork()))?;
    Ok(JobLayer::new(stub, clock))
}

/// How the terminal ended.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ended {
    /// The input ended, or `:quit` was read.
    Done,
    /// Reading the input, or writing or flushing the output, failed.
    Failed,
}

impl Ended {
    /// The exit code of the program: 0 for [`Ended::Done`] and 1 for
    /// [`Ended::Failed`].
    pub const fn exit_code(self) -> u8 {
        match self {
            Ended::Done => 0,
            Ended::Failed => 1,
        }
    }
}

/// Runs the line-mode terminal: reads the lines of `input` and writes the
/// lines for each to `output`, with the current line and the history of
/// `pad` and the jobs of `layer` in `session`.
///
/// It reads one whole line at a time, of at most [`MAX_LINE_BYTES`] bytes,
/// and answers it before it reads the next. The line syntax gives what a
/// line asks for: an expression is entered into the current line one
/// character at a time through the insert operation, as [`enter`](crate::enter) does,
/// prepared with kosmo's default limits and `time_limit`, in nanoseconds when
/// it is given, submitted on `layer`, and waited for until its job reaches
/// its terminal state, which is delivered to `pad` and written. So at most
/// one job is live at a time. After the line for an expression is written,
/// the current line is cleared when it is not empty, which is an edit of its
/// own.
///
/// A formula with more than one row, or whose text has more than 80 characters,
/// stands above the line that writes it, in the characters of `charset`. What is
/// long in a value is left out there, and what is wider than 80 columns is
/// broken into lines. It is not drawn when it does not fit into 80 columns and
/// 40 rows also then. Every line written ends with a line feed and is flushed before the
/// next line is read. With [`Charset::Ascii`] the output holds only the bytes
/// 0x20 to 0x7E and line feeds, and with [`Charset::Unicode`] the rows of the
/// formulas also have the signs of that set.
///
/// It ends at the end of the input or at `:quit`, and when reading or
/// writing fails; then it shuts `layer` down, so the host stub's worker
/// thread has ended when it returns. An error of a line is written and
/// changes neither how the terminal goes on nor how it ends.
///
/// It expects the current line of `pad` to be empty and every entry of its
/// history to come from `layer`. After it returns, `pad` and `layer` are for
/// reading; when writing the line for an expression failed, what was entered
/// of that expression is left in `pad`.
pub fn run<B: JobBackend>(
    input: &mut dyn BufRead,
    output: &mut dyn Write,
    pad: &mut Scratchpad,
    layer: &mut JobLayer<B>,
    session: SessionId,
    time_limit: Option<u64>,
    charset: Charset,
) -> Ended {
    let mut terminal = Terminal {
        output,
        pad,
        layer,
        session,
        time_limit,
        charset,
    };
    let ended = match terminal.lines(input) {
        Ok(()) => Ended::Done,
        Err(_) => Ended::Failed,
    };
    terminal.layer.shutdown();
    ended
}

/// Whether the terminal reads another line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    Read,
    Quit,
}

/// What the terminal works with while it runs.
struct Terminal<'a, B: JobBackend> {
    output: &'a mut dyn Write,
    pad: &'a mut Scratchpad,
    layer: &'a mut JobLayer<B>,
    session: SessionId,
    time_limit: Option<u64>,
    charset: Charset,
}

impl<B: JobBackend> Terminal<'_, B> {
    /// Answers each line of `input` until the input ends or `:quit`.
    fn lines(&mut self, input: &mut dyn BufRead) -> io::Result<()> {
        let mut line = Vec::with_capacity(MAX_LINE_BYTES);
        loop {
            let next = match read_line(input, &mut line)? {
                Read::End => Next::Quit,
                Read::TooLong => {
                    write_line(self.output, "input error: LineTooLong")?;
                    Next::Read
                }
                Read::Line => self.answer(&line)?,
            };
            self.output.flush()?;
            if next == Next::Quit {
                return Ok(());
            }
        }
    }

    /// Answers one line.
    fn answer(&mut self, line: &[u8]) -> io::Result<Next> {
        match parse(line) {
            Command::Submit {
                operation,
                variable,
                expression,
                operands,
            } => self.submit(operation, variable, expression, &operands)?,
            Command::History => {
                for entry in self.pad.history() {
                    for line in output::history_entry(entry) {
                        write_line(self.output, &line)?;
                    }
                }
            }
            Command::Quit => return Ok(Next::Quit),
            Command::Unknown => write_line(self.output, "input error: UnknownCommand")?,
            Command::Malformed => write_line(self.output, "input error: MalformedCommand")?,
        }
        Ok(Next::Read)
    }

    /// Enters `expression` through [`line_to_key_events`] and `HOST_KEY_MAP`
    /// resolution, submits it with `operands` on [`EVALUATE_SELECTION`] and
    /// writes its lines, then clears the current line.
    fn submit(
        &mut self,
        operation: Operation,
        variable: &str,
        expression: &[u8],
        operands: &[(OperandRole, &[u8])],
    ) -> io::Result<()> {
        let written = match enter_with_keymap(self.pad, expression) {
            Ok(commands)
                if commands
                    .last()
                    .is_some_and(|cmd| cmd.id == EVALUATE_SELECTION) =>
            {
                operand_lines(operands)
                    .and_then(|operands| self.compute(operation, variable, operands))
            }
            Ok(_) => Err("internal error: terminal line produced no execute command".to_string()),
            Err(not) => Err(output::not_entered(not)),
        };
        for written in written.unwrap_or_else(|line| vec![Written::Line(line)]) {
            written.write(self.output)?;
        }
        if self.pad.line().items().is_empty() {
            return Ok(());
        }
        match self.pad.clear() {
            Ok(()) => Ok(()),
            Err(rejected) => write_line(
                self.output,
                &format!("internal error: the current line cannot be cleared: {rejected}"),
            ),
        }
    }

    /// Prepares the current line with the lines `operands` beside it, runs
    /// every job of the submission to its terminal state and gives what to
    /// write for it, or the line that says why there is no result.
    fn compute(
        &mut self,
        operation: Operation,
        variable: &str,
        operands: Vec<(OperandRole, Snapshot)>,
    ) -> Result<Vec<Written>, String> {
        let prepared = self.pad.prepare_with_operands(
            self.session,
            operation,
            variable,
            operands,
            Limits::new(),
            self.time_limit,
        );
        let Prepared { group, pending } = prepared.map_err(|not| output::not_prepared(&not))?;
        let (answer, jobs) = match group.submit(self.layer) {
            Ok(submitted) => (Ok(submitted.group), submitted.jobs),
            Err(rejected) => (Err(rejected), Vec::new()),
        };
        let id = self
            .pad
            .accept(pending, answer)
            .map_err(|not| format!("internal error: {not}"))?;
        let mut freshness = Freshness::Current;
        for job in jobs {
            let terminal = self.layer.wait(job);
            let terminal = terminal.ok_or_else(|| output::undelivered(id))?;
            if self.pad.deliver(&terminal).judgement != Judgement::Current {
                freshness = Freshness::Stale;
            }
        }
        match self.pad.entry(id) {
            Some(entry) => Ok(output::result(entry, freshness, self.charset)),
            None => Err(format!("internal error: {id} has no entry in the history")),
        }
    }
}

/// The lines of `operands`, or the line to write for the first that is not
/// entered whole.
fn operand_lines(
    operands: &[(OperandRole, &[u8])],
) -> Result<Vec<(OperandRole, Snapshot)>, String> {
    let line = |(index, &(role, text)): (usize, &(OperandRole, &[u8]))| {
        operand_line(text)
            .map(|line| (role, line))
            .map_err(|not| output::of_operand(output::not_entered(not), index + 1))
    };
    operands.iter().enumerate().map(line).collect()
}
