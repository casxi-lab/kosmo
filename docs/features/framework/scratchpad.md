# Scratchpad

The library `kosmo-scratchpad` in the `framework/` workspace is the
Scratchpad of the first release: a line of formula input that you edit, as
characters or in two dimensions, the submission of that line as a versioned
group of one or two jobs, a bounded history of what you submitted with the
results, whose entries you can delete and bring back, and the reuse of inputs
and results of the history in the line. Its state is only in memory: it reads and
writes no file and refers to no document.

It builds on the editing structure of `kosmo-math-model`, on [one
line](../math/one-line-editing.md) and in [two
dimensions](../math/two-dimensional-editing.md), on [formula
conversion](../math/formula-conversion.md) and the reading of output lines in
`kosmo-math-kalyx`, and on the [job layer](job-layer.md) `kosmo-jobs`. It holds no job layer itself:
whoever holds the job layer submits each group, takes the terminal states of its
jobs and hands them to the Scratchpad. The
[line-mode terminal](../desktop/line-mode-terminal.md) of the `kosmo`
program uses it, and so does the one-line calculator `kosmo-calc`, which
connects it to a result slot. The design rules that it follows are in
[versions](../../architecture.md#versions),
[submission groups](../../architecture.md#submission-groups),
[results that are not current](../../architecture.md#results-that-are-not-current)
and [effects and the result slot](../../architecture.md#effects-and-the-result-slot)
in the architecture.

## Using it

A `Scratchpad` holds the current line. You edit it through the Scratchpad,
prepare a submission from it, submit that on your job layer, hand the
answer back, and deliver the job's terminal state when you take it. This is
the example of the crate documentation, which `cargo test` runs: one job on
the controllable backend, which answers with the line that kalyx 0.2.0
writes for differentiating `x^2` with respect to `x`, and the result reused
in the hole of `1/`.

```rust
use kosmo_jobs::controllable::{ControllableBackend, Plan};
use kosmo_jobs::{
    EchoedVersions, ErrorClass, JobClock, JobLayer, Limits, Operation, OutcomeKind,
    RequestReport,
};
use kosmo_math_kalyx::convert;
use kosmo_math_model::version::Judgement;
use kosmo_scratchpad::{Destination, Part, Scratchpad};

struct Still;
impl JobClock for Still {
    fn now(&mut self) -> u64 { 0 }
    fn fork(&self) -> Box<dyn JobClock> { Box::new(Still) }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let line = b"value\t1\t0\t0\t2*x\n".to_vec();
    let echo = EchoedVersions::new(1, 0, 0);
    let report = RequestReport::new(OutcomeKind::Value, ErrorClass::NoError, Some(line), echo);
    let mut backend = ControllableBackend::new();
    backend.plan(0, Plan::new().request(report));
    let mut layer = JobLayer::new(backend, Box::new(Still));
    let session = layer.open_session()?;

    let mut pad = Scratchpad::new();
    pad.insert_text("x^2")?;
    let prepared = pad.prepare(session, Operation::Diff, "x", Limits::new(), None)?;
    let submitted = prepared.group.submit(&mut layer)?;
    let id = pad.accept(prepared.pending, Ok(submitted.group))?;
    let terminal = layer.wait(submitted.jobs[0]).ok_or("no terminal state")?;
    let delivery = pad.deliver(&terminal);
    assert_eq!(delivery.judgement, Judgement::Current);
    assert_eq!(delivery.destination, Destination::Entry);

    // Clearing the line is an edit of its own; then the result `2*x` fills
    // the hole of `1/` in brackets.
    pad.clear()?;
    pad.insert_text("1/")?;
    pad.reuse(id, Part::Result, 0..3)?;
    assert_eq!(convert(&pad.line().snapshot())?, "1/(2*x)");
    assert_eq!(pad.history().len(), 1);
    Ok(())
}
```

Run the library's tests from the repository root with:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-scratchpad
```

## The current line

- The current line is an `EditBuffer` paired with a per-instance local
  `kosmo_ui::UndoStack<EditState>`. `line()` shows the buffer, and the
  Scratchpad's content-mutating operations (`insert_char`, `insert_text`,
  `delete_backward`, `delete_forward` and `clear`, with their `*_at(..., time)`
  variants taking an injected `MonoTime`, and `type_char_at`, which types [in
  two dimensions](../math/two-dimensional-editing.md#typing)) and
  cursor/selection moves (`move_left`, `move_right`, `move_to_start`,
  `move_to_end`, `move_to` a position, `move_to_first_hole`, `move_to_next_hole`
  and `move_to_previous_hole` with the start symbol that the line is read from,
  `extend_left`, `extend_right` and `select_all`) pass each edit on to it
  unchanged, with the results that [one-line
  editing](../math/one-line-editing.md#editing-operations) and two-dimensional
  editing describe. A fragment of another line, such as a pasted one, comes in
  through `insert_fragment_at`, a template, a call of a function or a name from a
  [panel](controls.md#the-panels-of-templates-and-functions) through `insert_at`,
  as one step, and an entry or a part of it through reuse (`reuse`, `reuse_at`,
  `reuse_whole_at`, `reuse_last_result_at` and `recall_at`). Cursor and selection
  moves, `close_undo_group()`, selection replacements and atomic edits close the
  active undo grouping window; `move_to` and the moves to a hole do so only when
  something moves. An edit that adds a template, takes one apart or leaves its
  slot closes it too, and so does a character, a Backspace or a Delete that only
  moves the cursor out of a slot or into one. The name of a function and its
  `(`, typed with `type_char_at`, are two steps: the characters, and then [the
  template](../math/two-dimensional-editing.md#typing).
- `undo()` and `redo()` step the local undo stack, and [the deletions in the
  history](#one-undo-for-the-line-and-the-history) once it is empty, and return
  `Result<UndoOutcome, Rejected>` (`Applied` or `Empty`). `can_undo`,
  `can_redo`, `next_undo` and `next_redo` cover both. `with_undo_capacity`,
  `undo_len`, `redo_len`, `undo_capacity` and `is_undo_group_open` are about the
  edits of the line only.
- The Scratchpad never hands out the buffer to be changed or replaced, so
  the source version of the line starts at 0 and only increases — including
  on content-changing `undo()` and `redo()`.
- `versions()` gives the region's current versions: the source version of
  the line, and the context and settings versions. Both are 0 for
  `Scratchpad::new()`, and no operation changes them; kalyx 0.2.0 has no
  settings. `Scratchpad::with_versions` builds a Scratchpad with other
  context and settings versions, for tests.

## Submitting

A submission takes two steps, because whoever holds the job layer gets its
answer apart from building it: a terminal gets the answer at once, and in
the planned framework the event loop hands submissions to the job layer
after the update pass and brings each answer back in the next round.

1. `prepare(session, operation, variable, limits, time_limit)` takes a snapshot
   of the current line and converts it. It gives a `Prepared` value with two
   parts. Its `group` is a `GroupRequest` of one job, the exact one, which has
   one request with the operation, the variable and the linear text of the line,
   the session that you opened on your job layer, the limits and the optional
   time limit, and the versions of the snapshot: its source version and the
   Scratchpad's context and settings versions. Its `pending` is a `Pending`
   value that keeps the snapshot, the versions, the operation and the variable.
   Preparing changes nothing, neither the line nor its source version. The line
   is checked first, read from the start symbol that
   `kosmo_math_kalyx::input_start` gives for the operation, a condition for an
   inequality and an expression for the others: an empty, incomplete or invalid
   line is not converted, whatever the variable, and gives its holes or its
   first invalid part instead, as `NotPrepared::NotConverted`, so nothing is
   computed from it. Then a variable longer than `MAX_VARIABLE_BYTES`, 4,096
   bytes, is not submitted and gives `NotPrepared::VariableTooLong`.
2. `accept(pending, answer)` takes the pending value with the job layer's
   answer, `Result<GroupId, kosmo_jobs::Rejected>`: `GroupRequest::submit` hands
   the group to the job layer and gives its identity and its jobs, or the
   refusal. An accepted submission becomes the latest one, appends an entry to
   the history with the snapshots and the versions of the pending value, commits
   and clears the current line's local undo/redo stack, and returns the identity
   of its group. A refused submission changes nothing, neither what can be
   undone nor what can be redone: it appends no entry and does not become the
   latest, and the refusal comes back as `NotAccepted::Refused`. An identity
   that does not come after the last job that was accepted, of a submission or
   of a [back-computation](#back-computations), which a second answer or another
   job layer would give, comes back as `NotAccepted::NotAfterLatest` and changes
   nothing either. The job layer did accept those jobs, and they run on: unless
   they are the jobs of an entry already, as for a second answer, cancel them or
   take their terminal states without delivering them to the Scratchpad.

`prepare_with_operands` does the same for a request that has
[operands](../math/formula-conversion.md#operands-of-a-request) beside the
current line, such as the bindings of a substitution. You give each operand as
its role and the snapshot of its line, which is not the current line. The
lines are checked after the current one, in their order, and the first that is
not complete gives `NotPrepared::Operand` with its number. The versions stay
those of the current line.

You keep the pending value until the answer comes; the Scratchpad keeps no
pending submissions. An edit of the line between the two steps does not
change the entry, which keeps the line as it was prepared, and the results of
the group are then stale.

Submitting does not clear the line, so the result of a submission can be
current. Clearing the line, as the terminal does before it reads the next
line, is an edit that increases the source version: a result that
arrives after it is stale and goes only into its entry.

## Submission groups

The jobs of one submission are a group. Every group has an exact job; a pair
has an approximate job too. The rules, with the parts that are still to come,
are in [submission groups](../../architecture.md#submission-groups) in the
architecture. This is what the Scratchpad does:

- **Identity.** A `GroupId` is the identity of the first job of its group;
  there is no second counter. It is written like that `JobId`, by `Debug` and by
  `Display`, so a group of one job looks like the job alone. `first()` gives the
  first job. The jobs of a pair have consecutive identities, so the group after
  a pair is two further on.
- **Roles.** `Prepared::with_approximate(request)` adds an approximate job of
  the request that you give. It has the session, the versions and the time limit
  of the exact job and the limits `Limits::APPROXIMATE`, and it goes first.
  Whether the line can be approximated directly, and what the request then is,
  is up to you, but its text and its operands have to be those of the exact job:
  the result is read against the operation and the lines of the entry, so a
  position in an error is one in the submitted line. The frontends of kosmo
  submit the exact job alone for now, because kalyx 0.2.0 has no approximation.
- **All or none.** The calculator and the line-mode terminal hand every group to
  the job layer through `GroupRequest::submit`, which calls
  [`submit_group`](job-layer.md#jobs-and-bounds). A pair needs two free places:
  with one left, neither job is created, and the history and the latest
  submission stay as they were.
- **What arrives first is shown first.** The entry of a group has a column for
  each result. The first terminal state fills its column while the other is
  still pending, and both are judged as results of their group: while the line
  is unchanged and no newer submission was accepted, both are current. The order
  in which they arrive does not change what the entry shows in the end, and an
  error, a cancellation or a limit in one column leaves the other alone.

## Back-computations

A back-computation approximates an entry that has its first result already: with
more digits, or because the entry has no approximation, or in polar form. It is
a group of one job with an identity of its own, but it gets no entry and never
becomes the latest submission. The Scratchpad decides which one comes next and
what becomes of its result; you submit it and cancel it in your job layer. No
frontend of kosmo asks for one yet, because kalyx 0.2.0 has no approximation.

- **Asking.** `ask(id, column, digits)` is a request by the user, for the column
  `BackColumn::Approximate` or `BackColumn::Polar`. It gives `NotAsked` and
  changes nothing when no entry has the identity, or while the approximate job
  of the group runs; for a group without one the exact job counts.
  `want(id, column, digits)` is for a display mode that shows the column: it
  queues one when every job of the group has ended, the column has no value,
  none for it runs or waits, and none was tried in vain, and tells whether it
  did. Whether there is an expression to compute is up to you. Call it at two
  moments only: for every entry when the display mode is entered, and in that
  mode for an entry when the last job of its group has ended. The end of a
  back-computation, for which `Delivery` has the column in `back`, is no such
  moment: one that a new submission cancelled would come back at once.
- **The queue.** At most one back-computation runs. What the user asked for goes
  first, the last request before the others, and then what was queued
  automatically, from the newest entry to the oldest, whenever it was queued.
  Each column of an entry waits at most once: asking again replaces the number
  of digits.
- **Submitting.** `next_back_computation(session, unanswered, input)` gives the
  next group to submit, or `None`, and `accept_back(answer)` takes the answer of
  the job layer. `unanswered` is the number of your submissions that have no
  answer yet; while there is one, nothing is given, because its acceptance
  empties the queue. `input` is asked for the text at this moment, not when the
  request was queued. It answers with a `BackInput`: `Submit`, the request with
  the lines against which its output line is read; `Wait`, so that the whole
  queue waits; or `Leave`, which takes it out of the queue, with the reason when
  there is no expression to compute, and without one when nothing has to be
  computed. Every one runs with `Limits::APPROXIMATE`, also after an earlier one
  reached a limit. Ask for the next one after every `ask`, `want`, `deliver`,
  `accept`, `delete_entry` and `redo`, since each of them can let it go, and
  when an `input` that answered `Wait` would answer something else.
- **Results.** You deliver its terminal state like any other. A value takes the
  place of the whole column. Anything else leaves the column as it was, and
  `back_state(id, column)` says how the latest one stands: `Queued` or
  `Running`, each with its digits, or `NoValue` with the reason, which is a
  cancellation, a state, an error with the limit that it reached, a failure
  without a result that could be read, or that there was no expression. Once
  another is queued, the earlier one has no say any more, also when it ends
  later. A value that arrives after a request to cancel it still counts, and
  takes a request for no more digits out of the queue.
- **Cancelling.** An accepted submission cancels the one that runs and empties
  the queue, and so do `drop_back_computations()`, for leaving a display mode,
  and the [cancellation by the user](#cancelling-and-free-places). A request for
  the same column of the same entry cancels only the one that runs, and waits
  for it to end; one for the other column just waits. When an entry leaves the
  history, only its own back-computation goes with it. An edit of the line
  cancels nothing. What a cancellation takes out of the queue leaves no trace in
  its entry.
- **Tried in vain.** `want` queues nothing for a column for which an
  approximation has ended without a value, or that the user has asked to cancel.
  One that ended because it was cancelled for another reason does not count, but
  one that had ended before its cancellation does. The user can still `ask`.
- **A full job layer.** One that was refused with `Full` goes back to its place
  in the queue, and nothing is given before the next terminal state, unless the
  queue is emptied before that. When no job runs that could give one, or the job
  layer has no identities left, the queue is emptied.

## Cancelling and free places

- `cancel_target()` says what a cancellation by the user acts on:
  `CancelTarget::Group`, the latest submission while a job of it runs;
  otherwise `CancelTarget::BackComputations`, the one that runs with the whole
  queue; otherwise the newest of the older submissions that still run. What is
  being cancelled already does not count, so each further cancellation goes one
  step on. `cancel()` acts on the same target, so a frontend that shows the
  command by the one and runs it by the other never shows it in vain.
  `is_cancelling()` says that something runs and all of it is being cancelled.
- After every call that can cancel, `take_cancels()` gives the groups to cancel
  in your job layer, each once. A back-computation without an answer from the
  job layer has no identity yet and is given after the answer.
- `has_running_job()` says whether a job of a submission runs, also one whose
  entry was evicted. A back-computation does not count.
- `has_room(jobs, unanswered_jobs)` says whether the job layer has room for that
  many more jobs. Of its 8 places, one is taken by each job of a submission and
  by a back-computation that has not ended, by each job of your submissions that
  have no answer yet, and by each job that has ended here but not in the
  backend, as a job does that was cancelled before it started. The Scratchpad
  cannot see the last two, so you give it the number of the first of them here
  and of the second with `set_unreported`. A back-computation without an answer
  is not among your `unanswered_jobs`: the Scratchpad has counted it since it was
  handed out.

## History

`history()` lists the entries, oldest first, and `entry(id)` finds the entry
of a group. An entry holds the identity of its group, the snapshot of the
submitted line and those of its operands, the three versions of the submission,
the operation, the variable and two columns, `exact()` and `approximate()`. A
column is `Absent` when the group has no such job, `Pending` until the terminal
state of its job has been delivered, and then `Ended` with the outcome. A third
column, `polar()`, is `Absent` until a [back-computation](#back-computations)
gives it a value. `outcome()` is the outcome of the exact column, and
`is_pending()` says whether a job of the entry has not ended. An entry is a
snapshot of its own: editing the current line, reusing the entry and later
results change none of its input, operands, versions, operation and variable.
The outcome of each job of the group is written once; after that only the value
of a back-computation replaces the approximate or the polar column.

- The history holds at most `MAX_HISTORY_ENTRIES`, 32, entries, and they count
  at most `MAX_HISTORY_BYTES`, 4 MiB or 4,194,304 bytes, together. Entries that
  were [deleted](#deleting-and-bringing-back) and can come back are included in
  both; `with_history_capacity` and `with_history_byte_limit` set other bounds,
  for tests. Whenever a submission is accepted and whenever a terminal state is
  delivered, the oldest entries are evicted, wherever they are, until the rest
  is within both bounds. Exactly at a bound nothing is evicted, and the newest
  entry always stays. So after you delete an entry and submit another line, a
  full history shows 31 entries, since the deleted one still takes a place,
  unless it was the oldest, which is then the one that is evicted.
- `Entry::bytes` says what an entry counts. Its input and each of its operands
  count as in an undo step: 64 bytes, 16 for each item and 64 more for each
  template. The variable, the output line of each result and the reason why a
  back-computation gave no value count their bytes. An input holds at most 4,096
  items, and an output line at most the larger of 65,536 bytes and the
  `max_output_bytes` of its job's limits, which is 65,536 by default. So only
  very long lines and results come to the 4 MiB before the 32 entries.
- `history_reading()` gives the entries and the bytes that are kept, with the two
  bounds, and `undo_reading()` the steps of the line, as the [readings of the
  runtime](runtime.md#what-is-kept-between-rounds) need them.
- The jobs of an evicted entry are not cancelled. They run to their ends and
  count toward the job layer's live jobs until their terminal states are
  taken; delivering such a terminal state counts toward the discard count.
  A result slot that shows the entry when it is evicted stays as it is then: a
  column that was pending is still shown as pending, until the next current
  result arrives. A back-computation of the entry is cancelled.
- Job identities count up within one job layer, so the entries of one
  Scratchpad belong to the jobs of one job layer. A frontend that builds a
  new job layer, for example after the host stub's worker thread has ended,
  builds a new Scratchpad with it.
- `entry_before(id)` and `entry_after(id)` give the group of the next older and
  of the next newer entry, or `None` at the end. The group `id` need not have an
  entry itself, so whoever goes through the history can go on from an entry that
  is gone.

## Deleting and bringing back

`delete_entry(id)` deletes one entry and says whether there was one, and
`clear_history()` deletes all of them and gives their number.
[`undo()`](#one-undo-for-the-line-and-the-history) takes the latest deletion
back: the entry, or the whole history, comes back to its place with its
identity, its versions and its results. A cleared history that was empty is no
deletion.

- Neither changes the current line, its cursor and selection, the versions or
  the latest submission.
- The jobs of a deleted entry run on, and their results go into it, so they are
  there when it comes back. Its [back-computation](#back-computations) is
  cancelled, those of it that wait leave the queue, and the others go on. One
  that the deletion cancels leaves no reason in the entry. One that had ended
  before, or whose cancellation you had asked for already, counts as it does
  without the deletion.
- A result slot that shows the entry stays as it is and goes on following it. A
  job that ends after its entry was deleted is shown when it is still current,
  that is, while the line is unchanged and no newer submission was accepted. So
  after you clear the history, the answer to the current line is still in view.
  `entry(id)` and `history()` give only what is in the history;
  `kept_entry(id)` also finds a deleted entry.
- Deleted entries count toward the bounds of the history. One that is evicted
  does not come back; a cleared history brings back what is left of it.

## One undo for the line and the history

`undo()` first takes back the edits of the current line since the last accepted
submission, the latest one first. When the line has none left, it takes back the
latest deletion of an entry or of the whole history. `redo()` makes them again
in the opposite order.

- `next_undo()` and `next_redo()` say what the next call changes, as a `Change`:
  an `Edit`, the `Deletion` of the entry of a group, or a `Clearing` with the
  number of entries. The number is that of the entries that are still there to
  come back, or to be cleared again. Both give `None` when the call would change
  nothing.
- `next_undo_step()` and `next_redo_step()` give the [number of the
  step](runtime.md#local-undo) when the next call changes the line. An application
  that keeps something beside the line, such as the current operation of the
  calculator, takes it back with the step that it belongs to.
- Every new change leaves nothing to redo, on the line and in the history: an
  edit, an accepted submission, a deletion and a clearing. A cursor move, a
  refused submission, a result that arrives and a back-computation are none.
- An accepted submission commits the edits of the line. The deletions before it
  can still be undone.
- Undoing a deletion changes neither the line nor a version. Redoing one does
  what the deletion did, so it cancels the back-computations of the entries too.
- An entry that is evicted leaves the deletions as well. A deletion that has no
  entry left is gone: `next_undo()` and `next_redo()` never name something that
  the call then cannot do. Undo never goes beyond the bounds, because deleted
  entries count toward them all the time.

## Delivering results

`deliver(&terminal)` takes the terminal state of a job, as `wait` or `take`
of the job layer gives it, and returns a `Delivery`. Only terminal states of
the Scratchpad's own job layer, the one that accepted its submissions, may
be delivered: a terminal state of another job layer can carry the identity
of a different job that has an entry here.

- `judgement`: the result judged against the Scratchpad's current versions
  and latest submission, from the versions of the job and the identity of its
  group, as
  [current, superseded and stale results](../../architecture.md#current-superseded-and-stale-results)
  describes.
- `destination`: `Entry` when the terminal state went into its column of the
  entry of its group, whatever the judgement, so that a late result of an older
  version goes only into its own entry; `Discarded` when no entry is of the
  job's group, because the entry was evicted or the job was never accepted
  here, which increases `discarded()` by 1; `AlreadyFinished` when the column
  has an outcome already, which stays.
- `entry`: the identity of the group whose entry has the job, or `None` when the
  terminal state was discarded. The entry may be a deleted one, which
  `kept_entry` finds. When its own result takes the history beyond its bytes, an
  old entry can be evicted at once, and `kept_entry` then gives `None`.
- `back`: the column that a back-computation was to fill, and `None` for a job of
  a submission.

For a [back-computation](#back-computations), `entry` is the entry that it was
for, and `destination` is `Entry` also when it gave no value. It is never judged
current, since it is never the latest submission.

An outcome keeps the job's terminal state, its stop, whether it
failed with an internal error, and the display item of its output line,
which is read against the lines of the entry, so an error lies on the items of
the submitted line that it is about, the input or an operand, never on a later
state of the current line. A job of the Scratchpad has one request, so it
delivers at most one line. A job that ended without a line, such as a cancelled
job, one that failed with an internal error or one whose deadline passed before
its request ran, keeps only its state and stop.

The Scratchpad keeps no current result and does not know the result slot of the
application. Whoever shows one writes what the entry shows, both columns, into
the slot after each delivery, once the entry has something to show: with the
slot's `deliver` when the delivery was judged current, and otherwise with its
[`replace`](runtime.md#the-result-slot), which changes a slot only when it holds
the result of the same entry already. So the second result of a pair and the
value of a back-computation reach the slot also after an edit, and the slot
stays marked as stale; a slot with the result of another entry stays as it is.

## Reuse

`reuse(id, part, items)` inserts a copy of the half-open item range `items` of a
line of the entry of the group `id` at the cursor of the current line, replacing
the selection if there is one. `Part::Input` takes the range from the entry's
input; `Part::Result` takes it from the entry's exact value, whose display text
is read back into a line of its own when it is reused, with a template for each
division, each power and each call of `sqrt`, `rootn`, `abs` and `piecewise`, as
[reading back](../math/formula-conversion.md#reading-back) describes. Each
template is one item of the range. The kind of the value comes first: the text of an
expression or an algebraic number is read back, the roots of a polynomial or its
factors never are. The text must then read as a complete line. The condition and
the assumptions of a value are no part of its text and do not come along.
Neither do the operands of an entry: reusing the input of a substitution takes
its expression without the bindings, whose lines `Entry::lines` gives. Any range
of either line can be reused, not only one that forms an operand. The copy gets
brackets where [fragment
insertion](../math/one-line-editing.md#editing-operations) gives them.

| Entry | Reused | Line before | Line after | Linear text |
| --- | --- | --- | --- | --- |
| `eval` of `1/3+1/6` | Input, items 0..7, `1/3+1/6` | Empty | `1/3+1/6` | `1/3+1/6` |
| `expand` of `(x+1)^2` in `x`, value `1 + 2*x + x^2` | Result, items 10..12, $x^2$ | Empty | $x^2$, with a superscript | `x^2` |
| `diff` of `x^2` in `x`, value `2*x` | Result, items 0..3, `2*x` | `1/` | `1/(2*x)` | `1/(2*x)` |
| `expand` of `(x+1)^2` in `x` | Input, items 1..4, `x+1` | `2*` | `2*(x+1)` | `2*(x+1)` |
| `expand` of `(x+1)^2` in `x`, value `1 + 2*x + x^2` | Result, items 0..3, `1 +` | `1/` | `1/(1 +)` | None: the line misses an operand |

`reuse_whole_at(id, part, time)` copies the whole line instead of a range: the
result of an entry, or its input with all its templates.
`reuse_last_result_at(time)` copies the whole result of the newest entry of the
history. Both insert at the cursor or in the place of the selection, as `reuse`
does, and keep the rest of the line. `recall_at(id, time)` puts a copy of the
input in the place of the whole line instead, in one step for undo, which brings
back the line with its cursor and its selection. It returns the number of that step
and makes one also when the line has the same formula already, for an application
that changes something of its own with it, such as the operation.

`can_reuse(id, part)` says beforehand whether the whole input or the whole result
of an entry can be reused now. It changes nothing, and its reason is the one that
`reuse_whole_at` would give, so a menu can show why a command is disabled.

A copy that changes the line increases its source version by exactly 1, as every
edit does, and is one step for undo. An empty range changes nothing when nothing
is selected; with a selection it deletes the selection, as any insertion
replaces it. The entry stays as it was. The result of an entry of an older
version can be reused too. When nothing can be reused, `NotReused` says why, and
the line, its cursor, its selection and its source version stay as they were:

| Reason | When |
| --- | --- |
| `NotFound` | No submission has the identity; also for that of a back-computation or of the second job of a pair, until a newer entry is evicted; without an identity for the last result of an empty history |
| `Evicted` | The entry was evicted; also for an identity as old that never had an entry, such as that of a back-computation |
| `Deleted` | The entry was [deleted](#deleting-and-bringing-back) and can come back |
| `NoResultYet` | The exact job of the entry has not been delivered |
| `NoLine` | The exact job ended without an output line, with its terminal state, such as a cancelled job |
| `Error` | The result is an error |
| `State` | The result is a state |
| `Unreadable` | The result's output line could not be read, or holds a kind of content that this version cannot reuse |
| `NotInput` | The value is of a kind whose text does not go into a line, such as `roots`, by [its kind](../math/formula-conversion.md#value-kinds) |
| `NotReadBack` | The value's display text does not read back into a line, such as one longer than the 4,096 bytes of one insertion |
| `Rejected` | The current line rejected the copy, such as past its 4,096 items, or the range runs backwards or past the reused line |

## Local undo and isolation

Each `Scratchpad` owns its own local `UndoStack<EditState>` for the current
input line:

- Content-changing `undo()` and `redo()` increase `SourceVersion` by exactly 1
  (and leave it unchanged on an empty stack). Consequently, a job submitted
  before an undo is judged `Judgement::Stale` even when undoing restores the
  exact text that was submitted earlier — whether that job arrives before or
  after a newer job submitted on the restored line — and goes only into its
  own history entry without changing the current line or undo stack.
- Only edits that type or delete characters where the cursor stands can share a
  step. Every edit that does more is a step of its own, whichever key it came
  from ([undo in two dimensions](../math/two-dimensional-editing.md#undo)).
- The stack keeps at most 100 steps, or the capacity that you set, and at most
  4 MiB of states, whichever comes first. `EditState::bytes` says what a state
  counts: 64 bytes, 16 for each item and 64 more for each template. A step
  counts the states before and after it. So a full line of 4,096 characters
  keeps its last 31 steps.
- An accepted `accept()` commits and clears both the undo and redo queues of
  the current line while leaving submitted history entries immutable. Rejected
  `prepare()` or `accept()` calls keep the local undo/redo stack intact.
- A deletion in the history drops the redo queue of the line and keeps its undo
  queue, as [the one undo command](#one-undo-for-the-line-and-the-history)
  needs it.
- Separate `Scratchpad` instances hold independent lines, histories and undo
  stacks; editing, submitting, undoing or redoing on one instance never
  affects another.

## Memory only

The Scratchpad and its entries hold no path, file or document: a history
entry holds snapshots of submitted lines with their result, and nothing of the
Scratchpad reaches a document. `kosmo-scratchpad` is a core library, so its
`src/`, unit tests included, uses none of the interfaces that the
[platform boundary](../../architecture.md#platform-boundary) forbids, among
them files, paths, the environment, threads, clocks and input and output.
Until the layout step checks that, review does. An integration test lists
the files of the working directory before and after running the cases of the
history and of reuse, and finds them unchanged.

## Limits

- The Scratchpad undoes edits of the line and deletions in the history. It keeps
  no variables or functions, so there is no undo for them; formula templates, a
  function catalog, switching between calculation and graph, context menus and
  settings remain planned, and its work cannot be saved as a document. These
  belong to the Scratchpad and discovery capability of
  [Scope](../../scope.md).
- The terminal of the `kosmo` program lists the history but has no command
  that reuses or deletes an entry, and the one-line calculator `kosmo-calc`
  shows the history but has no key that does either.
- The variable of a submission holds at most 4,096 bytes.
- Only a value can be reused as a result, and only when its display text
  fits one insertion of 4,096 bytes and its brackets, unary minus signs and
  templates nest at most 64 deep. The value of an expression that
  kalyx 0.2.0 computed then reads back as the same term. A later kalyx version is
  checked again when kosmo moves to it, as [formula
  conversion](../math/formula-conversion.md#limits) describes.
- The [history](#history) keeps at most the last 32 submissions, and at most
  4 MiB of them, deleted ones included, and evicts older ones without asking. It
  is lost when the Scratchpad is dropped.

## Requirements

The tests are in `framework/scratchpad`: the unit tests in the `tests`
modules under `src/` (named here with their module, such as
`scratchpad::tests::…`) and the integration tests in `tests/` (named with
their file). The integration tests run jobs on the controllable backend of
the job layer, which answers with the output lines that kalyx 0.2.0 writes
for the same requests; `tests/with_kalyx.rs` runs those requests through the
Scratchpad on the host stub with the kalyx runner and compares the lines,
and `tests/resubmitted_input.rs` runs the example of a
[resubmitted input](resubmitted-input.md) on the host stub with the kalyx
runner and test gates around them. No test sleeps or reads the wall clock.

1. Every editing operation reaches the current line as the editing buffer
   does it, and nothing else changes the line, so its source version starts
   at 0 and only increases; the context and settings versions are those the
   Scratchpad was built with. Tests:
   `scratchpad::tests::a_new_scratchpad_is_empty_at_version_zero`,
   `scratchpad::tests::editing_operations_reach_the_current_line_as_they_are`.
2. Preparing converts a complete line into a group of one job with one request,
   with its operation, variable, session, limits, time limit and versions, and
   changes nothing; an empty, incomplete or invalid line gives its holes or
   its first invalid part whatever the variable, and a complete line with a
   variable longer than 4,096 bytes gives the variable's own reason. Operands
   are prepared from the snapshots of their own lines, in their order, with the
   versions of the current line; the first that is not complete is named by its
   number, after the current line. Tests:
   `scratchpad::tests::preparing_changes_neither_the_line_nor_its_version`,
   `scratchpad::tests::a_prepared_job_carries_the_line_its_versions_limits_and_time_limit`,
   `scratchpad::tests::lines_that_are_not_complete_give_their_holes_or_invalid_part`,
   `scratchpad::tests::a_variable_longer_than_its_bound_is_not_prepared`,
   `scratchpad::tests::operands_are_prepared_from_lines_of_their_own`.
3. An accepted submission becomes the latest and appends one entry with
   the snapshots and versions it was prepared from, also when the line
   changed before the answer; a refused submission, or an identity that
   does not come after the last job that was accepted, changes nothing. Tests:
   `tests/history.rs`: `an_entry_keeps_the_line_as_it_was_prepared`,
   `a_refused_submission_appends_no_entry_and_is_not_the_latest`,
   `the_second_job_of_a_pair_is_not_the_next_submission`;
   `scratchpad::tests::an_accepted_submission_becomes_the_latest_and_appends_its_entry`,
   `scratchpad::tests::a_refused_submission_changes_nothing`,
   `scratchpad::tests::an_identity_that_does_not_come_after_the_latest_is_not_accepted`,
   `scratchpad::tests::reasons_name_what_was_not_accepted`.
4. A delivered terminal state is judged against the current versions and
   the latest submission and goes into its column of the entry of its own group,
   read against the operation and the lines of the entry, whatever the
   judgement: a late result of an older version goes only into its own entry
   and changes neither the newer entry, nor the latest submission, nor the
   discard count. A job without a line keeps its state and stop, and a column
   keeps its first outcome. Tests: `tests/history.rs`:
   `a_late_result_goes_only_into_the_entry_of_its_own_version`;
   `tests/with_kalyx.rs`: `an_error_in_a_condition_lies_on_its_items`;
   `scratchpad::tests::a_result_goes_into_its_own_entry_whatever_its_judgement`,
   `scratchpad::tests::an_error_lies_in_the_submitted_snapshot_after_the_line_changed`,
   `scratchpad::tests::jobs_that_end_without_a_line_keep_their_state_and_stop`,
   `scratchpad::tests::a_second_delivery_of_a_terminal_state_leaves_the_entry_as_it_was`.
5. The history holds at most 32 entries: the 33rd acceptance evicts the
   oldest entry and leaves the inputs, versions and results of the others
   as they were. Test: `tests/history.rs`:
   `the_oldest_entry_is_evicted_past_the_bound`.
6. The job of an evicted entry is not cancelled, and its terminal state,
   like any other without an entry, counts toward the discard count and
   changes no entry. Tests: `tests/history.rs`:
   `the_job_of_an_evicted_entry_runs_on_and_its_result_is_discarded`;
   `scratchpad::tests::a_terminal_state_without_an_entry_counts_toward_the_discard_count`.
7. Reuse inserts a copy of any range of an entry's input or of its value
   read back, with brackets where [fragment
   insertion](../math/one-line-editing.md#editing-operations) gives them,
   and the line converts to the linear text of the table in
   [Reuse](#reuse). A copy replaces the selection; an empty range changes
   nothing without a selection and deletes the selection with one. Tests:
   `tests/reuse.rs`: `a_whole_input_is_reused_in_an_empty_line`,
   `part_of_a_result_is_reused`, `a_result_fills_the_hole_of_one_over`,
   `part_of_an_input_fills_the_hole_of_two_times`,
   `a_fragment_need_not_be_an_operand`;
   `reuse::tests::a_copy_replaces_the_selection_and_an_empty_one_without_a_selection_changes_nothing`,
   `reuse::tests::a_part_of_a_result_with_a_root_is_reused`,
   `reuse::tests::a_result_comes_with_its_templates`,
   `reuse::tests::an_empty_copy_deletes_the_selection`,
   `reuse::tests::the_result_of_a_stale_entry_can_be_reused`.
8. A reused copy is a copy: editing the line afterwards leaves the entry's
   input, versions and result as they were, and reuse increases the source
   version by exactly 1. Tests: `tests/reuse.rs`:
   `editing_after_reuse_changes_no_entry`,
   `reuse_increases_the_source_version_by_one`.
   The condition of a value stays with the entry. Test:
   `reuse::tests::a_condition_does_not_come_along_with_the_text_of_a_value`.
9. Each result that cannot be reused gives its own reason and changes
   neither the line nor its cursor, selection and source version. Tests:
   `tests/reuse.rs`: `results_that_cannot_be_reused_say_why_and_change_nothing`;
   `tests/with_kalyx.rs`: `a_value_longer_than_one_insertion_is_not_reused`;
   `reuse::tests::a_result_without_a_value_is_not_reused_and_says_why`,
   `reuse::tests::the_kind_of_a_value_decides_whether_it_is_reused`,
   `reuse::tests::a_cancelled_job_has_no_line_to_reuse`,
   `reuse::tests::a_range_that_runs_backwards_or_past_the_line_is_rejected`,
   `reuse::tests::a_copy_that_the_line_cannot_hold_is_rejected`,
   `reuse::tests::a_refusal_keeps_the_selection`,
   `reuse::tests::reasons_name_what_could_not_be_reused`. An entry that was
   never there, one that was evicted, one that was deleted and one without a
   value give four different reasons. Tests: `tests/reuse.rs`:
   `an_entry_that_is_not_there_says_what_became_of_it`,
   `a_cancelled_entry_has_no_value_to_reuse`.
10. Submitting, delivering, evicting and reusing write no file: the files of
    the working directory are the same before and after. Test:
    `tests/memory_only.rs`: `the_scratchpad_writes_no_file`.
11. The output lines that the tests give the controllable backend are those
    that kalyx 0.2.0 writes for the same requests through the Scratchpad on
    the host stub, where the terminal's way of submitting, answering,
    waiting and delivering works. Test: `tests/with_kalyx.rs`:
    `the_output_lines_of_the_tests_are_those_of_kalyx`.
12. Local `undo()` and `redo()` strictly increase `SourceVersion` by 1 on
    content change and keep it unchanged on empty stacks; jobs submitted
    before an undo are judged `Judgement::Stale` whether they arrive early or
    late after undoing back to identical text, going only to their own
    history entries without replacing the current result slot or mutating the
    line or undo stack; accepted submissions commit and clear both undo and
    redo queues while rejected `prepare`/`accept` keep them and submitted
    history entries stay immutable; cursor/selection moves and
    `close_undo_group()` break merging without pushing entries; and separate
    `Scratchpad` instances keep isolated undo/redo stacks and histories.
    Tests: `tests/undo.rs`:
    `undo_and_redo_strictly_increase_source_version_on_content_change`,
    `job_submitted_before_undo_arriving_early_stays_stale`,
    `job_submitted_before_undo_arriving_late_does_not_replace_current_result`,
    `accepted_submission_commits_local_undo_while_rejected_submissions_keep_it`,
    `an_insertion_is_one_step_that_keeps_the_selection`,
    `a_rejected_insertion_records_no_step`,
    `separate_scratchpad_instances_keep_isolated_undo_stacks_and_history`,
    `scratchpad_moves_and_close_undo_group_break_merging_without_pushing`;
    `scratchpad::tests::going_to_a_hole_or_a_position_ends_the_undo_group_only_when_the_cursor_moves`.
13. Typing a template, putting a bracket or a comma behind a fraction or an
    exponent and taking a template apart are undo steps of their own, the last
    one among the deletions around it. A Backspace that only moves into a
    template ends the step before it, and so does a bracket or a comma that only
    moves out of the slot of a function; an edit that changes nothing does not. A full line keeps the 31
    steps that fit in 4 MiB, also with another limit of the number of steps.
    Tests:
    `scratchpad::tests::typing_a_template_and_leaving_its_slot_are_steps_of_their_own`,
    `scratchpad::tests::a_function_is_typed_in_two_steps`,
    `scratchpad::tests::taking_a_template_apart_is_a_step_of_its_own`,
    `scratchpad::tests::an_edit_that_changes_nothing_does_not_end_the_undo_group`,
    `scratchpad::tests::a_full_line_keeps_the_steps_that_the_byte_limit_leaves`.
14. The identity of a group is that of its first job and is written like it, and
    a request of one job is written like the job. The approximate job of a pair
    goes first, with the session, versions and time limit of the exact one and
    limits of its own; a refused group has no identity. Tests:
    `group::tests::a_group_of_one_job_is_written_like_the_job`,
    `group::tests::a_pair_has_its_approximate_job_first_with_limits_of_its_own`,
    `group::tests::a_refused_group_has_no_identity`.
15. The results of a pair go into their columns in either order with the same
    end: the first is shown at once with the other pending, and one that fails,
    is cancelled or reaches a limit leaves the other as it is. A result slot
    that follows the entry shows the same columns, also when the second result
    comes after an edit, and never those of an older submission. A pair that
    does not fit leaves nothing behind. Tests: `tests/history.rs`:
    `a_pair_whose_approximation_comes_first_shows_it_at_once`,
    `a_pair_whose_exact_result_comes_first_ends_the_same`,
    `a_pair_of_which_one_half_fails_keeps_the_other`,
    `a_pair_of_which_one_half_is_cancelled_keeps_the_other`,
    `a_pair_of_which_one_half_reaches_a_limit_names_it`,
    `the_second_result_of_a_pair_follows_after_an_edit_and_stays_stale`,
    `the_results_of_a_pair_stay_out_of_the_slot_of_a_newer_submission`,
    `a_pair_that_does_not_fit_leaves_no_half_behind`.
16. Both results of a pair are current until the source, context or settings
    version changes, and stale when they arrive after it. Tests:
    `scratchpad::tests::a_pair_that_arrives_before_a_version_changes_is_current_until_then`,
    `scratchpad::tests::a_pair_that_arrives_after_a_version_changed_goes_into_its_entry_only`.
17. In no order in which up to three submissions are made, end, are cancelled
    and are evicted, with back-computations and edits between them, does an
    older submission take the place of a newer one in the result slot. After
    every event the entries, their back-computations, the slot, its mark as
    stale, what a cancellation acts on, the free places and the discard count
    are those of a reference model. The test runs every order within the bounds
    of its nine parts, 193,524 in all: three pairs with one edit, one
    cancellation or one request for more digits; two pairs with up to two
    requests or cancellations; and three exact jobs with up to three requests.
    Test: `tests/group_orders.rs`:
    `no_order_lets_an_older_result_cover_a_newer_one`.
18. Only a value of a back-computation replaces a column, the whole of it, and
    the result slot follows its entry; a limit, an error, a state or a
    cancellation leaves the column and says why, by its kind and without a
    place, unless another was queued for the column since. A value that arrives
    in spite of a cancellation counts. Every approximation has the same limits.
    Tests:
    `back::tests::a_value_takes_the_place_of_the_whole_column`,
    `back::tests::a_back_computation_without_a_value_keeps_the_column_and_says_why`,
    `back::tests::a_cancelled_back_computation_keeps_the_column`,
    `back::tests::a_value_that_came_before_its_cancellation_is_kept`,
    `back::tests::a_value_that_came_before_its_entry_was_deleted_is_kept`,
    `back::tests::a_late_value_with_more_digits_takes_out_what_asks_for_fewer`,
    `back::tests::a_late_value_with_fewer_digits_leaves_what_asks_for_more`,
    `back::tests::a_value_with_a_condition_is_a_value_too`,
    `back::tests::a_result_of_another_entry_stays_in_the_slot`,
    `back::tests::every_approximation_has_the_same_limits`.
19. An accepted submission, leaving a display mode and the user cancel the
    back-computation that runs and empty the queue; a request for the same
    column and an entry that leaves the history cancel only their own; an edit,
    a refused submission and a request for the other column cancel nothing. What
    leaves the queue takes the reason of an earlier one along, also when that
    one ends later. Tests:
    `back::tests::an_accepted_submission_drops_the_back_computations`,
    `back::tests::leaving_a_display_mode_drops_the_back_computations`,
    `back::tests::the_user_cancels_the_one_that_runs_with_the_whole_queue`,
    `back::tests::a_session_that_is_cancelled_from_outside_empties_the_queue`,
    `back::tests::more_digits_for_the_same_column_replace_the_one_that_runs`,
    `back::tests::the_other_column_waits_for_the_one_that_runs`,
    `back::tests::an_entry_that_leaves_the_history_takes_only_its_own_back_computation_along`,
    `back::tests::the_first_reason_for_a_cancellation_stays`,
    `back::tests::an_evicted_entry_loses_its_back_computation`,
    `back::tests::an_edit_cancels_nothing`,
    `back::tests::a_refused_submission_leaves_the_back_computations_alone`,
    `back::tests::what_leaves_the_queue_takes_an_earlier_reason_along`,
    `back::tests::a_replaced_one_that_ends_before_the_new_one_leaves_the_queue_says_nothing`,
    `back::tests::a_replaced_one_that_ends_after_the_new_one_left_the_queue_says_nothing`,
    `back::tests::one_that_is_wanted_again_before_it_ends_says_nothing`,
    `back::tests::a_replaced_one_says_nothing_when_the_new_one_has_nothing_to_compute`,
    `back::tests::a_replaced_one_says_nothing_when_the_entry_leaves_the_new_one`,
    `back::tests::a_replaced_one_that_ends_after_its_entry_left_says_nothing`,
    `back::tests::a_replaced_one_that_reached_its_limit_says_nothing_but_was_tried`,
    `back::tests::a_replaced_one_that_the_job_layer_refuses_says_nothing`.
20. One back-computation runs at a time. The requests of the user go first, the
    last one before the others, and then the entries from newest to oldest,
    whenever they were queued. Nothing is asked for before the first result has
    ended, and nothing is queued automatically before every job of the group has.
    What was tried in vain is not queued automatically again, also when it ended
    before its cancellation, and the two columns do not count for each other. The
    end of a back-computation is told from that of a submission. Tests:
    `back::tests::what_the_user_asks_for_goes_first_and_then_the_newest_entry`,
    `back::tests::one_that_is_queued_later_goes_by_its_entry_too`,
    `back::tests::one_without_a_value_lets_the_next_one_go`,
    `back::tests::nothing_is_asked_for_before_the_first_result_has_ended`,
    `back::tests::leaving_a_display_mode_is_no_attempt`,
    `back::tests::one_that_the_user_cancelled_is_not_queued_automatically_again`,
    `back::tests::a_first_approximation_without_a_value_is_not_repeated_automatically`,
    `back::tests::each_column_has_its_own_reason_and_its_own_attempts`,
    `back::tests::an_exact_job_without_a_value_is_no_attempt`,
    `back::tests::one_that_ended_before_its_cancellation_was_tried`,
    `back::tests::the_end_of_a_back_computation_is_told_from_that_of_a_submission`.
21. The text of a back-computation is asked for when it is submitted; one
    without an expression, or for which nothing has to be computed, makes way
    for the next, and one that cannot be submitted yet holds the queue. Tests:
    `back::tests::one_without_an_expression_says_why_and_the_next_one_goes`,
    `back::tests::one_that_cannot_be_submitted_yet_holds_the_queue`.
22. A refused back-computation goes back to its place and waits for the next
    terminal state, or the queue is emptied when none is to come or no identity
    is left. A queue that was emptied is not held. An unanswered submission
    holds the queue. A cancellation or a further request that comes before the
    answer of the job layer takes effect with the answer, and one that was
    replaced or whose entry has gone by then is not queued again. Tests:
    `back::tests::a_full_job_layer_holds_the_queue_until_the_next_terminal_state`,
    `back::tests::a_refused_one_goes_back_to_its_place_in_the_queue`,
    `back::tests::a_replaced_one_that_the_job_layer_refuses_is_not_queued_again`,
    `back::tests::a_full_job_layer_without_a_job_to_end_empties_the_queue`,
    `back::tests::a_job_layer_without_identities_empties_the_queue`,
    `back::tests::an_emptied_queue_is_not_held`,
    `back::tests::a_queue_that_a_deletion_empties_is_not_held`,
    `back::tests::an_unanswered_submission_holds_the_queue`,
    `back::tests::a_cancellation_waits_for_the_answer_of_the_job_layer`,
    `back::tests::a_refused_one_whose_entry_has_gone_holds_nobody_up`,
    `back::tests::more_digits_before_the_answer_cancel_the_one_that_was_handed_out`,
    `back::tests::an_identity_that_a_back_computation_used_is_not_new`.
23. The user's cancellation goes to the latest submission, then to the
    back-computations, then to the older submissions from the newest, each only
    while it runs and is not being cancelled, also when its entry is gone. A
    submission without an answer takes no part. Tests:
    `back::tests::a_cancellation_goes_to_the_group_that_still_runs`,
    `back::tests::cancellations_go_from_the_latest_group_over_the_back_computations_to_older_groups`,
    `back::tests::a_submission_without_an_answer_is_not_cancelled`,
    `back::tests::a_group_whose_entry_is_gone_still_runs_and_can_be_cancelled`.
24. A back-computation is no running job and blocks no edit, but it holds a
    place. Every job that holds a place is counted, also one that is being
    cancelled, has no answer yet or was not reported by the backend; a pair
    needs two places. Tests:
    `back::tests::a_back_computation_is_no_running_job_and_blocks_no_edit`,
    `back::tests::every_job_that_holds_a_place_is_counted`.
25. The whole result of the last entry or of any other, or the whole input with
    its templates, comes into the line at the cursor or in the place of the
    selection, in brackets where the line needs them, and one undo takes it out
    again. An input also takes the place of the whole line, in one step that keeps
    its number, also when the line stays the same by it. Whether an entry can be
    reused is known before, with the reason that the reuse then gives. Tests:
    `tests/reuse.rs`:
    `the_last_result_and_that_of_an_older_entry_are_reused_whole`,
    `a_whole_input_comes_back_with_its_templates`,
    `a_recalled_input_replaces_the_line_and_undo_brings_back_its_cursor`,
    `an_input_that_the_line_has_already_comes_back_as_a_step_too`,
    `the_longest_input_comes_back_in_place_of_a_line_as_long`.
26. Deleting an entry and clearing the history change neither the line nor the
    versions nor the latest submission, and what was deleted comes back to its
    place, equal to what it was, the latest deletion first. Results that arrive
    meanwhile go into the deleted entry, and are discarded once it was evicted.
    Tests: `tests/history.rs`:
    `a_result_goes_into_an_entry_that_was_deleted_and_comes_back_with_it`,
    `a_result_is_discarded_when_its_deleted_entry_was_evicted`,
    `a_deletion_of_which_nothing_is_left_is_no_step`,
    `deleting_and_clearing_change_neither_the_line_nor_the_versions`.
27. The history and the deleted entries together hold at most the 32 entries of
    the bound; the 33rd evicts the oldest, wherever it is. They count at most
    the bytes of the bound: exactly at it nothing is evicted, one byte more
    evicts the oldest, on acceptance and on delivery, and the newest entry stays
    whatever it counts. The oldest entry goes at once also when it is its own
    result that is too much. An eviction cancels only the back-computations of
    the evicted entry, so the queue, which holds each column of each entry at
    most once, is bounded too. Tests: `tests/history.rs`:
    `deleted_entries_count_toward_the_bound_and_the_oldest_goes_first`;
    `tests/undo.rs`:
    `the_bytes_of_the_history_are_bounded_and_the_newest_entry_stays`;
    `scratchpad::tests::a_new_scratchpad_is_empty_at_version_zero`,
    `back::tests::an_entry_counts_its_lines_its_results_and_its_reasons`,
    `back::tests::an_entry_that_makes_room_for_a_result_loses_only_its_own_back_computation`,
    `back::tests::the_queue_holds_each_column_of_each_entry_once`,
    `back::tests::a_scratchpad_that_is_dropped_leaves_no_job_behind`.
28. A result slot stays the same as its entry also after the entry was deleted.
    Test: `tests/history.rs`:
    `a_result_slot_follows_its_entry_when_it_is_deleted`.
29. A deleted entry takes only its own back-computations along, and the queue
    goes on without them. One that the deletion cancels gives no reason and
    counts as no attempt. None is queued for a deleted entry. Tests:
    `back::tests::an_entry_that_leaves_the_history_takes_only_its_own_back_computation_along`,
    `back::tests::a_deleted_entry_that_held_the_queue_lets_the_next_one_go`,
    `back::tests::clearing_the_history_withdraws_every_back_computation`.
30. The next older and the next newer entry are found also from an entry that is
    gone. Test: `tests/history.rs`:
    `neighbours_are_found_also_of_an_entry_that_is_gone`.
31. One undo takes back the edits of the line and then the deletions, a redo
    makes them again in the opposite order, and what they are going to change is
    known before. A new change leaves nothing to redo on either level. The test
    of the sequences runs all 46,656 sequences of six operations out of an edit,
    a submission, the deletion of the newest entry, a clearing, an undo and a
    redo, from a history of two entries that holds at most three. After every
    operation the entries with their versions and results, the line, its version
    and the next undo and redo are those of a reference model. Tests:
    `tests/undo.rs`: `the_edits_of_the_line_are_undone_before_the_deletions`,
    `a_new_change_leaves_nothing_to_redo_on_either_level`;
    `tests/history_undo.rs`:
    `every_sequence_of_edits_deletions_undos_and_redos_is_that_of_the_model`;
    `back::tests::a_back_computation_leaves_what_can_be_redone`,
    `back::tests::an_undone_deletion_that_is_made_again_cancels_the_back_computation`.
32. An evicted entry leaves the deletions that can be undone and those that can
    be redone. The rest of a cleared history still comes back or is cleared
    again, and a deletion without an entry is gone. Tests: `tests/undo.rs`:
    `an_undo_brings_back_what_the_bound_has_left`,
    `an_evicted_entry_leaves_the_deletions_that_can_be_redone`.
33. The readings count each entry of the history, one that was deleted and can
    come back as well, and each step of the line, one that was undone as well,
    with their bytes and bounds. Test: `tests/undo.rs`:
    `the_readings_count_each_entry_each_deleted_one_and_each_step`.
