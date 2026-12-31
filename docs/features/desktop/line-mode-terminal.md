# Line-mode terminal

The `kosmo` program in the `desktop/` workspace, run without arguments, is
the line-mode terminal of kosmo on a host computer. It reads whole lines
from standard input, computes each line through the
[Scratchpad](../framework/scratchpad.md) and the
[job layer](../framework/job-layer.md) with kalyx 0.2.0, and writes the
answer to standard output, one line at a time. It uses only the Rust
standard library and neither reads nor changes terminal attributes: it
reads what the host's terminal hands it when you press Enter, and it writes
no prompt and no echo of its own.

The program reaches the framework only through the SDK facade `kosmo-sdk`,
which [the SDK facade](#the-sdk-facade) describes. The design rules that the
terminal follows are in
[frontends of the first release](../../architecture.md#frontends-of-the-first-release)
and the [platform boundary](../../architecture.md#platform-boundary) in the
architecture.

## Running it

Start the terminal from the repository root with:

```sh
cargo run --quiet --locked --manifest-path desktop/Cargo.toml -p kosmo
```

Type a line and press Enter, and the answer follows on the next lines. End
the input, with Ctrl-D on most hosts, or type `:quit` to leave. Lines that
come through a pipe run the same way:

```sh
printf ':diff x x^2\n:diff x x^3\n:history\n' | cargo run --quiet --locked --manifest-path desktop/Cargo.toml -p kosmo
```

writes

```text
value (source 3, settings 0): 2*x
   2
3*x
value (source 7, settings 0): 3*x^2
job 1: :diff x x^2 => value (source 3, settings 0): 2*x
job 2: :diff x x^3 => value (source 7, settings 0): 3*x^2
```

A formula with more than one row stands [in two
dimensions](#formulas-in-two-dimensions) above its line. `kosmo --unicode`
draws it with the signs of mathematical notation: put `-- --unicode` after the
command.

`kosmo --version` prints `kosmo` and its version. `kosmo calc` runs the
[one-line calculator](calculator.md) `kosmo-calc` on the headless backend
of the framework until it is idle and writes its view model record, the
lines that say what it shows; it reads no input, so it shows an empty line:

```sh
cargo run --quiet --locked --manifest-path desktop/Cargo.toml -p kosmo -- calc
```

writes

```text
operation eval
input □ cursor 0
result -
history 0
```

`kosmo calc --display <path>` connects the one-line calculator to the
display server listening at `<path>` and runs until the server disconnects
or a fatal error occurs, writing a single diagnostic line to standard error
(`kosmo: display server disconnected` on disconnect) and exiting with code
1; see [one-line calculator](calculator.md#running-it).

Any other arguments print
`Usage: kosmo [--unicode | --version | calc [--display <path>]]` to standard
error. Run the program's tests from the repository root with:

```sh
cargo test --locked --manifest-path desktop/Cargo.toml -p kosmo
```

## Line syntax

A line that starts with `:` is a command; any other line, an empty one
included, is an expression. `:` is outside the character set of the line
and in no expression of kalyx, so a command and an expression never mix;
inside an expression, words such as `diff` and `roots` are ordinary names.

| Line | What it does | What it writes |
| --- | --- | --- |
| An expression | Evaluates it to an exact value, such as `1/2`, `pi` or `sqrt(2)` | The result, or an input error |
| `:expand <variable> <expression>` | Expands the expression as a polynomial in the variable | The result, or an input error |
| `:diff <variable> <expression>` | Differentiates that polynomial with respect to the variable | The result, or an input error |
| `:roots <variable> <expression>` | Finds the real roots of that polynomial, with their multiplicities | The result, or an input error |
| `:factor <variable> <expression>` | Factors that polynomial into irreducible factors | The result, or an input error |
| `:fexpr <expression>` | Reads the expression as a function, such as `log(x)`, and finds the condition under which the result equals it | The result, with its condition if there is one, or an input error |
| `:simplify <expression>` | Writes the expression in kalyx's simplified form | The result, or an input error |
| `:subs <expression>; <name> = <value>` | Replaces the name in the expression by the value. More bindings follow, each after its own `;`; all take effect at once | The result, or an input error |
| `:at <variable> <expression>; <value>` | Gives the value of the expression, a quotient of polynomials, where the variable has that value, a rational number | The result, or an input error |
| `:ask <expression>; <property>` | Asks whether the expression has the property: `complex`, `real`, `integer`, `positive`, `negative`, `nonnegative`, `nonpositive`, `zero` or `nonzero` | `true`, `false` or `unknown` with its evidence, or an input error |
| `:refine <variable> <expression>; <width>` | Finds the real roots of the expression, a polynomial in the variable, with their multiplicities. A root that kalyx does not find exactly is given by [an interval](#answers-to-ask-refine-and-ineq) no wider than the width, a rational number greater than 0 | The result, or an input error |
| `:ineq <variable> <condition>` | Solves the condition, such as `x^2 > 2`, for the variable | The solutions that it finds and [whether they are all](#answers-to-ask-refine-and-ineq), or an input error |
| `:history` | Lists the history, oldest first | The lines of each entry, and nothing when the history is empty |
| `:quit` | Ends the terminal | Nothing |

- The [panel of functions](../math/templates-and-catalog.md#the-operations) of the
  calculator shows these lines too, each at its operation.
- A result is one line, with a line for its condition and one for its
  assumptions if it has them, and above each of them its [formula in two
  dimensions](#formulas-in-two-dimensions) if that has more than one row.
- The command word runs to the first space. `:expand`, `:diff`, `:roots`,
  `:factor`, `:at`, `:refine` and `:ineq` take exactly one space, the variable,
  exactly one space and the expression. `:fexpr`, `:simplify`, `:subs` and
  `:ask` take no variable: exactly one space and the expression.
  The variable is a run of bytes from `!` to `~`, 0x21 to 0x7E, which the
  terminal passes to kalyx as it is, and kalyx judges it: `:diff 2 x^2`
  gives the error `Syntax` and `:expand pi x` the error `Unsupported`, both
  on the whole line, because the variable is not part of the expression. The
  expression, for `:ineq` the condition, is the rest of the line, spaces
  included, and may be empty. In a command with operands it ends before the first
  `;`.
- `:subs` takes one operand or more after the expression, and `:at`, `:ask` and
  `:refine` exactly one. An operand is all the bytes between its `;` and the
  next one or the end of the line, spaces included. `;` is outside the character
  set of a line, so it is in no expression; in a line without operands it is a
  character that the expression cannot hold.
- `:at` reads its expression as a quotient of polynomials in the variable with
  rational coefficients, and its value as a rational number. `sqrt(4)*x` is
  `2*x`, but a function that stays in the expression, as in `:at x sin(x); 1`,
  and a number that is not rational in either of them, such as `pi` or as in
  `:at x x^2; sqrt(2)`, give the error `NotPolynomial`. Another variable in the
  expression, as in `:at x x+y; 1`, and any variable in the value give
  `UnknownSymbol`. `:subs` takes all of these: `:subs sin(x); x = y` gives
  `sin(y)`.
- `:ask` reads its property as an expression that is one name; kalyx judges it,
  so `:ask x; big` gives the error `Syntax` at `big`. The width of `:refine` can
  be computed, as in `1/2^10`. One that is not greater than 0 gives the error
  `InvalidInterval`, which kalyx places on the whole expression and not on the
  width.
- `:ineq` is the only command that reads a condition: a comparison, several
  joined with `and`, `or` and `not`, or [another
  condition](../math/one-line-editing.md#what-can-stand-where), such as
  `defined(1/x)`. A value such as `x^2` is an input error there. In the other
  commands a comparison by itself is one; a condition stands there only inside a
  call that takes it, such as `piecewise`.
- `:history` and `:quit` take nothing after them, not even a space.
- A command word that is not in the table writes
  `input error: UnknownCommand`, and a command whose fields do not fit it,
  such as `:diff x` without an expression, `:diff  x x^2` with two spaces,
  `:subs x+1` without a binding, `:at x x^2; 1; 2` with two values, a variable
  with a byte outside 0x21 to 0x7E or `:quit now`, writes
  `input error: MalformedCommand`. Neither enters anything into the current
  line or submits anything, and the terminal reads the next line.
- The syntax is the terminal's own for now, and it can change: it has no
  aliases, no `:eval` and no comment lines.

## Answers to `:ask`, `:refine` and `:ineq`

`:ask exp(i); nonzero`, `:refine x x^2-2; 1/4` and
`:ineq x (x-1)*(x-2) > 0`, each as the first line, write

```text
query (source 6, settings 0): true; evidence: proved
roots (source 5, settings 0): root(-2 + x^2, (-3/2, -5/4)); multiplicity: 1; root(-2 + x^2, (5/4, 3/2)); multiplicity: 1
relation (source 15, settings 0): completeness=complete; solutions=union(Iio(1), Ioi(2)); domain=reals()
```

The answer to `:ask` is `true` when kalyx has proved the property, with the
evidence `proved`, and `false` when it has refuted it, with the evidence
`refuted`. `unknown` with the evidence `unknown` says that kalyx could not decide
the question, not that the expression lacks the property.

In the answer to `:refine`, `root(p, (a, b))` is the only root of the polynomial
`p` between `a` and `b`, here `-sqrt(2)` and `sqrt(2)`. A root that kalyx finds
exactly is written as a number. Not every rational root is one of these:
`:refine x 9*x^2-9*x+2; 1/4` gives its roots, 1/3 and 2/3, by intervals.

The answer to `:ineq` has up to four parts:

- `completeness` says whether `solutions` holds all solutions. It is `complete`
  when it does. With `partial` and `unsolved` the solutions are only those that
  kalyx has proved, and there can be more.
- `solutions` is a set of real numbers: `Iio(1)` is the numbers below 1 and
  `Ioi(2)` those above 2, `Iic` and `Ici` are the same with the end itself, and
  `Ioo`, `Ico`, `Ioc` and `Icc` have two ends, of which `c` marks one that
  belongs to the interval and `o` one that does not. `union` joins them,
  `reals()` is all real numbers and `union()` the empty set.
- `domain` is the numbers for which both sides of the comparisons have a value:
  for `1/x > 0` all but 0, `union(Iio(0), Ioi(0))`. A part of the condition that
  is not solved takes nothing away from it, even when it has no value for some
  of them.
- `residual`, when the answer is not complete, is the part of the condition that
  is not solved. The answer does not repeat the rest of the condition, which still
  counts: of `and(x > 0, sin(x) > 0)` the residual is `sin(x) > 0`, and only the
  positive numbers among its solutions solve the whole condition.

kalyx solves comparisons of quotients of polynomials in the variable with
rational coefficients, and `and`, `or` and `not` of them. Of `sin(x) > 0` it
proves nothing:

```text
relation (source 10, settings 0): completeness=unsolved; solutions=union(); domain=reals(); residual=sin(x) > 0
```

The empty set stands here for no solution found, not for no solution: only with
`completeness=complete` does `solutions=union()` say that there is none.

## Lines and the current line

- A line is the bytes before its line feed; the last line of the input may
  lack one. One carriage return at the end of a line is dropped, so a line
  that ends with a carriage return and a line feed reads as one that ends
  with a line feed.
- A line holds at most `MAX_LINE_BYTES`, 4,096 bytes, a carriage return at
  its end included. It is read into a buffer that never grows beyond that. A
  longer line is read on to its line feed and discarded: it writes
  `input error: LineTooLong`, enters nothing and submits nothing. 4,096 is
  also the most items of the current line, so an expression that fits a
  line fits the current line.
- The expression is entered into the current line of the Scratchpad one
  character at a time through the insert operation, the function `enter`.
  Each character is an edit that increases the source version by 1.
  Entering stops at the first character that the line rejects and writes
  `input error: <kind> at position <i>`, where `<i>` is the position of its
  byte in the expression, counted from 0. The kind is
  `OutsideCharacterSet` for a character outside the
  [character set](../math/one-line-editing.md#the-line) and for bytes that
  are not UTF-8, and otherwise the name of the rejection, such as `TooDeep`
  for a 65th level of brackets and unary minus signs. The rejected bytes are
  not written back.
- An entered line that is not complete is not submitted. An incomplete line
  writes all its holes in reading order, as
  `input error: MissingOperand at position 3, MissingRightBracket at position 3`
  for `(1/`. An invalid line writes its first invalid part, as
  `input error: MalformedNumber at items 0..5` for `1.2.3` and
  `input error: SurplusComma at items 5..6` for `sin(x, y)`. The kinds are
  those of the [holes](../math/one-line-editing.md#holes) and of the [invalid
  parts](../math/one-line-editing.md#invalid-parts) of a line. An empty line
  and a line of spaces are expressions with the hole `EmptyLine`, at position 0
  and at the end of the spaces.
- Each operand is entered in the same way into a line of its own, not into the
  current line, once the expression is entered whole. A binding is read as a
  name, `=` and a value, and every other operand as an expression. An input
  error of an operand ends with ` of operand <k>`, where `<k>` counts the
  operands from 1 and the position counts from the first
  byte after its `;`: `:subs x; x = ` writes
  `input error: MissingOperand at position 5 of operand 1`. First the
  expression and then the operands, in their order, are entered; only when all
  of them are entered whole are they checked, in the same order, for being
  complete. So a character that one of these lines rejects is reported even
  when an earlier line is not complete: `:subs x+; y$ = 1` writes
  `input error: OutsideCharacterSet at position 2 of operand 1`. An error that
  kalyx finds in an operand is placed in its line in the same way:
  `:at x 1/x; 1/0` writes `error (source 3, settings 0): DivisionByZero at
  items 1..4 of operand 1`.
- A complete line is submitted on the job layer with kosmo's [default
  limits](../framework/job-layer.md#jobs-and-bounds) and no time limit, and the
  terminal waits until the job has reached its terminal state before it reads
  the next line. The submission is a [group of
  jobs](../framework/scratchpad.md#submission-groups), here of the exact job
  alone, and the terminal waits for every job of it. So at most one job is live,
  and the output of an input does not depend on when results arrive.
- After the result of an expression is written, the current line is cleared
  when it is not empty, which is an edit of its own. So source versions
  count up over a session: above, `x^2` is entered at source version 3,
  clearing it makes 4, and `x^3` is entered at 7.

## Output

- Everything that the terminal writes goes to standard output, as lines
  each ended by a line feed, and is flushed before the next line is read.
  Standard error gets only the usage and the reason why the terminal could
  not start.
- A result is written as the display model renders it, with its source and
  settings versions: `value (source 7, settings 0): 1/2` for `1/3+1/6`, or
  `error (source 3, settings 0): DivisionByZero at items 0..3` for `1/0`. An
  error is written by the name of its kind and its place in the submitted
  line: ` at items a..b`, ` at position i` or ` on the whole line`. A result
  is current when the terminal writes it, because the line is cleared only
  afterwards; a result that is not would be marked `, stale`.
- A value that holds only under a condition is followed by a line for it,
  such as `condition (source 6, settings 0): x != 0`, and so is one that was
  computed under assumptions, as [what a result
  shows](../math/formula-conversion.md#what-a-result-shows) describes.
- A job whose deadline passed before its request ran writes
  `error (source S, settings T): DeadlineExceeded on the whole line`. The
  program sets no time limit, so only a caller of the library function that
  gives one sees it. Any other job that ends without an output line writes
  `internal error (source S, settings T): ` and the reason. A submission
  that the job layer does not accept, and a job that the job layer gives no
  terminal state for, write `internal error: ` and the reason, the latter in
  the history too; with one live job, neither is expected.
- `:history` writes `job <n>: <line> => <result>` for each entry: `<n>` counts
  the jobs of the session from 1, `<line>` is the expression for an evaluation
  and otherwise the command as it was typed, with the variable and the operands
  that it takes, and `<result>` is the line that was written for it. A second
  and a third line that were written for it follow, each after `job <n>: `. The
  history is the Scratchpad's own: at most the last 32 submissions, in memory.
- Every character outside the bytes 0x20 to 0x7E is written as `\u{h}`, with
  `h` its code point in lower-case hexadecimal, so standard output holds only
  those bytes and line feeds; with `--unicode` the rows of formulas also have
  the signs of [their character set](../../architecture.md#character-grid), and
  nothing else has them. kalyx writes values, states and kinds in
  printable ASCII, but the name of a parameter of a resource limit may hold
  any character, such as a C1 control character or one that changes the
  direction of text; escaped, it cannot act on the host's terminal. A name
  with letters outside ASCII is written escaped too. A backslash is written
  as it is, so a name that holds the text `\u{9b}` is written the same as one
  that holds the character U+009B.

## Formulas in two dimensions

A value, a condition and assumptions are drawn above their line, which stays as
it is, when what they show has more than one row: a fraction, a power, a root
or a function by cases, or several conditions, one below the other. What has one
row, such as `2*x` or `abs(x)`, is written once, as its line, unless the formula
alone, without the words before it, has more than 80 characters and is drawn
shorter or in several lines. `sqrt(2)`,
`:fexpr piecewise(x > 0, x, -x)` and `:fexpr log(x)+log(y)`, each as the first
line, write

```text
  _
\/2
value (source 7, settings 0): sqrt(2)
```

```text
{ x   x > 0
{
{ -x  otherwise
function-value (source 23, settings 0): piecewise(x > 0, x, -x)
condition (source 23, settings 0): or(x > 0, not(x > 0))
```

```text
function-value (source 13, settings 0): log(x) + log(y)
x != 0
y != 0
condition (source 13, settings 0): and(x != 0, y != 0)
```

and with `kosmo --unicode` the formulas are

```text
┌─
√2

⎧ x   x > 0
⎨
⎩ −x  otherwise

x ≠ 0
y ≠ 0
```

- The [character grid](../../architecture.md#character-grid) says how each part
  is drawn, and the [presentation tree](../math/presentation-tree.md) what each
  result shows. A value of a kind that is only shown, such as a list of roots or
  a factorization, is one row and so has its line alone.
- A long value is drawn with parts of it [left
  out](../../architecture.md#what-a-long-formula-leaves-out), and `[31 terms]`
  beside the mark `...` says how many. The word is always English. Conditions and
  assumptions are drawn whole. There is no command that shows the parts, since the
  line below has them all.
- A formula that is wider than 80 columns is broken [into
  lines](../../architecture.md#lines-of-a-long-formula) before the signs of
  relations, sums and products, and each line after the first starts with its
  sign, two columns to the right.
- A formula is drawn when it then needs at most 80 columns and 40 rows, however
  wide the host's terminal is, which kosmo does not ask. Otherwise there is only
  the line, which always says everything.
- The rows of a formula start at the left edge and end without spaces. They have no colours
  and no control sequences.
- The default set is ASCII. Only the argument `--unicode` chooses the other one;
  the environment, such as `LANG`, is not read. The host's terminal has to draw
  each sign of that set in one cell.
- `:history` lists the lines alone.

## Exit codes

| Exit code | When |
| --- | --- |
| 0 | The input ended or `:quit` was read, `--version` printed the version, or `calc` (without `--display`) wrote the calculator's record |
| 1 | Reading the input or writing the output failed, the job layer could not start its worker thread or open a session, the calculator could not run on the headless backend, or `calc --display <path>` failed to connect to or was disconnected by the display server |
| 2 | Arguments other than none, the single `--unicode`, `--version` or `calc`, or `calc --display <path>` |

The job layer is shut down before the program exits, so its worker thread
has ended. The error of a line never changes the exit code.

## The library function

The terminal is
`kosmo::run(input, output, pad, layer, session, time_limit, charset)` in the
library of the `kosmo` package. It reads a `BufRead` and writes a `Write`, with
a `Scratchpad`, a job layer and a session of it that the caller holds, an
optional time limit in nanoseconds for every submission, and the characters that
formulas are drawn with. It returns `Ended::Done` or `Ended::Failed`, whose
`exit_code()` is 0 or 1, and shuts the job layer down before it returns, so the
caller can read the history of the Scratchpad and the worker threads of the host
stub afterwards. It expects an empty current line and a history whose entries
all come from that job layer, and after it returns, the Scratchpad and the job
layer are for reading. `kosmo::job_layer(clock)` builds the job layer of the
terminal, the host stub with the kalyx runner, on the clock it is given.
`kosmo::program(args, input, output, errors)` is what `main` calls with the
standard streams and the arguments: it builds the monotonic clock of the
host, the job layer and a Scratchpad and runs the terminal, so `main` binds
only the standard streams, the arguments and the exit code. This is the
example of the crate documentation, which `cargo test` runs:

```rust
use kosmo::{Ended, job_layer, run};
use kosmo_sdk::kosmo_jobs::JobClock;
use kosmo_sdk::kosmo_math_model::presentation::Charset;
use kosmo_sdk::kosmo_scratchpad::Scratchpad;

struct Still;
impl JobClock for Still {
    fn now(&mut self) -> u64 { 0 }
    fn fork(&self) -> Box<dyn JobClock> { Box::new(Still) }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut layer = job_layer(Box::new(Still))?;
    let session = layer.open_session()?;
    let mut pad = Scratchpad::new();
    let mut output = Vec::new();
    let input = b":diff x x^3\n:history\n";
    let charset = Charset::Ascii;
    let ended = run(&mut &input[..], &mut output, &mut pad, &mut layer, session, None, charset);
    assert_eq!(ended, Ended::Done);
    assert_eq!(
        String::from_utf8(output)?.lines().collect::<Vec<_>>(),
        [
            "   2",
            "3*x",
            "value (source 3, settings 0): 3*x^2",
            "job 1: :diff x x^3 => value (source 3, settings 0): 3*x^2",
        ]
    );
    assert_eq!(pad.history().len(), 1);
    assert_eq!(layer.backend().live_threads(), 0);
    Ok(())
}
```

## The SDK facade

The library `kosmo-sdk` in the `framework/` workspace is the SDK facade of
kosmo. It only re-exports framework libraries and the shared types of
`display/`, each as a module under its own name, so
`kosmo_sdk::kosmo_scratchpad::Scratchpad` is the Scratchpad:
the shared types `kosmo_types`, `kosmo_math_model`, the job layer
`kosmo_jobs`, the rendering library `kosmo_render`, the text library
`kosmo_text`, the platform interface `kosmo_platform`, `kosmo_math_kalyx`,
the framework core `kosmo_ui`, the headless backend
`kosmo_backend_headless`, the basic controls `kosmo_controls`, the math
controls `kosmo_math_controls` and `kosmo_scratchpad`. The signatures of
the framework core name types of the rendering and text libraries, the
platform interface and the shared types, so the facade re-exports those
crates as well, and no framework crate changes its interface for it. The
terminal uses only `kosmo_math_model`, `kosmo_jobs`, `kosmo_math_kalyx` and
`kosmo_scratchpad`: the editing structure, the display model and the character
grid, the job layer, formula conversion with the kalyx runner, and the
Scratchpad.

The facade has no functions, types or constants and no direct external
dependency of its own. It has two features, off by default, which only the
command line turns on, directly or through the feature of the same name of
a crate that depends on the facade: `call-probes` turns on the call probes
of the framework crates that have them and an optional dependency on the
test support `kosmo-testkit`, which the facade then re-exports as
`kosmo_sdk::kosmo_testkit`, and `test-hooks` turns on the test hooks of the
headless backend and of the display server backend. They are there for the
tests of crates outside `framework/`, which reach the framework only through
the facade, and [call probes](../../../CONTRIBUTING.md#call-probes) states
the rules that keep them out of ordinary builds. The package `kosmo` has
features of the same two names for its own tests, which turn on those of the
facade and of `kosmo-calc`, and `call-probes` also that of `kosmo-shell`; they
are off by default too, so an ordinary build of the program has neither call
probes nor test hooks.

Because the facade re-exports these crates, the packages that they bring
in are packages of `desktop/` too: kalyx and the packages that kalyx
depends on, through `kosmo-math-kalyx`, the raster library, the text stack
and AccessKit with the packages that they depend on, through
`kosmo-render`, `kosmo-text` and `kosmo-platform`, and, for the tests of
the calculator `kosmo-calc` (both through `kosmo-testkit` when the
`call-probes` feature turns on that of the facade, and through the
dev-dependency `sha2` of `kosmo-calc` for unconditional digest tests),
sha2 with the packages that it depends on. The allowlist of `desktop/`
lists them with the same entries as the allowlist of `framework/` (except
that `crates` also lists `kosmo-calc` for `sha2` and the packages that it
depends on), and the program `kosmo` compiles them all but `sha2` and the
packages that it depends on, which only tests use, and those that only a weak
dependency feature names, glifo and the serde packages, as
[limits of the fetch and deps steps](../../../CONTRIBUTING.md#limits-of-the-fetch-and-deps-steps)
describes, although the terminal needs only kalyx and the packages that
kalyx depends on. The
facade is unstable, so its modules can change in any version, and it is
not published.

It is the framework's facade export crate (alongside `kosmo-client`, the
framework's exported display client library), and the crates of `desktop/`
reach the framework only through its export crates. The layout table marks
`kosmo-sdk` as an export crate and facade, and the
layout and deps steps of `cargo xtask check` fail when a crate of
`desktop/` depends on a crate of `framework/` that is not an export crate.
An SDK interface of its own, with its contracts and documentation for the
developers of applications, is planned; until then the facade is only
these re-exports. Its crate documentation has an example, which this
command runs:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-sdk
```

## Limits

- The terminal runs only on a host computer.
- It takes whole lines. It has no editing within a line beyond what the
  host's terminal offers before Enter, no recall of earlier lines and no key
  that cancels a running job: a computation runs until its job ends, within
  kosmo's default limits. A raw-mode terminal, if one is added, is an adapter
  crate of its own.
- It waits for each job, so it never cancels one and never gets a late
  result of an older version; the [Scratchpad](../framework/scratchpad.md)
  and the [job layer](../framework/job-layer.md) describe how those are
  handled.
- A formula that needs more than 80 columns or 40 rows, also in several lines and
  with parts left out, is shown only as its line. What is typed is not drawn, only
  what comes back.
- A line holds at most 4,096 bytes. The history holds at most the last 32
  submissions, only in memory, and is lost when the program exits. The
  syntax has no command that reuses an input or a result of the history.
- That the `kosmo` package uses no interface of the operating system beyond
  its standard streams, arguments, exit code and monotonic clock, starts no
  thread of its own and neither reads nor changes terminal attributes is
  checked by review until the layout step checks the platform boundary. The
  deps step checks that it has no direct external dependency.
- That `kosmo-sdk` holds only re-exports, and that its two features turn on
  only call probes, test hooks and its dependency on `kosmo-testkit`, is
  checked by review; the layout step checks that it is an export crate and
  that no dependency declaration and no other feature turns on call probes
  or test hooks.

## Requirements

The tests are in `desktop/kosmo`: the unit tests in the `tests` modules
under `src/` (named here with their module, such as `line::tests::…`) and
the integration tests in `tests/` (named with their file). The integration
tests run the terminal on the host stub with the kalyx runner and a clock
that always reads 0, so no test sleeps or reads the wall clock.

1. The terminal is a library function that reads a `BufRead` and writes a
   `Write`. It ends at the end of the input, after a last line without a
   line feed too, and at `:quit`, which leaves the rest of the input unread,
   with exit code 0 and the worker thread of the job layer ended; a failed
   read or write ends it with exit code 1, also with the worker thread
   ended, and it reads no further line. Tests: `tests/terminal.rs`:
   `the_terminal_ends_at_the_end_of_input_with_its_worker_thread_ended`,
   `quit_ends_the_terminal_without_reading_further`,
   `a_failed_write_stops_the_terminal_with_exit_code_one`,
   `a_failed_flush_stops_the_terminal_with_exit_code_one`,
   `a_failed_read_stops_the_terminal_with_exit_code_one`;
   `tests::the_program_runs_the_terminal_without_arguments`.
2. Without arguments, and with the single `--unicode`, the program runs the
   terminal, `kosmo --version` prints the program name and version, `kosmo calc`
   writes the view model record of the one-line calculator, run on the headless
   backend until it is idle, with exit code 0, `kosmo calc --display <path>`
   connects the calculator to the display server at `<path>` and exits with 1 on
   connection failure or disconnect, and any other arguments print the usage to
   standard error with exit code 2.
   Tests: `tests/version.rs`: `prints_the_name_and_version`;
   `tests/calculator.rs`:
   `the_calculator_writes_its_view_model_record_and_exits_with_zero`;
   `tests/display_disconnect.rs`:
   `kosmo_calc_display_exits_with_one_without_panic_when_server_is_killed`,
   `kosmo_calc_display_exits_with_one_when_socket_cannot_be_reached`;
   `calculator::tests::the_calculator_runs_rounds_until_its_surface_has_the_focus`;
   `tests/arguments.rs`: `other_arguments_get_the_usage_and_exit_with_two`;
   `tests::no_arguments_run_the_terminal_and_only_the_single_version_flag_prints_the_version`,
   `tests::the_version_goes_to_the_output_and_the_usage_to_the_errors`.
3. Each form of the syntax does what its row of the table says: an expression is
   submitted as an evaluation with an empty variable, a command that computes
   with its operation, its variable if it takes one, only the expression, or for
   `:ineq` the condition, entered into the current line and each operand in a
   line of its own, `:history` lists the entries with their lines and results
   and changes neither the current line nor its source version, and `:quit` ends
   the terminal. The expression of `:at` is a quotient of polynomials in its
   variable and its value a rational number. Each submission reaches the job
   layer as a group. Tests:
   `tests/terminal.rs`:
   `an_expression_line_is_submitted_as_eval`,
   `a_line_reaches_the_job_layer_as_a_group`,
   `expand_submits_its_expression_in_its_variable`,
   `diff_differentiates_in_the_variable_it_names`,
   `roots_factor_and_fexpr_submit_their_expressions`,
   `history_lists_each_entry_with_its_line_and_result`,
   `history_without_entries_writes_nothing`,
   `quit_ends_the_terminal_without_reading_further`;
   `tests/typed_functions.rs`:
   `an_entry_keeps_the_lines_of_its_operands`,
   `at_takes_a_quotient_of_polynomials_and_a_rational_number`,
   `a_question_is_answered_with_its_evidence`,
   `a_rational_root_can_be_given_by_an_interval_too`,
   `an_inequality_says_whether_its_solutions_are_all`;
   `command::tests::each_form_of_the_syntax_gives_its_command`,
   `command::tests::operands_come_after_semicolons_with_their_spaces`,
   `command::tests::every_line_without_a_colon_first_is_an_expression`,
   `command::tests::the_expression_keeps_its_spaces_and_may_be_empty`.
4. A line outside the syntax writes `UnknownCommand` or `MalformedCommand`,
   enters nothing and submits nothing, and the terminal goes on; the
   variable goes to kalyx as it is written. Tests: `tests/terminal.rs`:
   `an_unknown_command_is_written_as_an_error_and_not_submitted`,
   `commands_with_fields_that_do_not_fit_are_malformed`,
   `kalyx_judges_the_variable`;
   `command::tests::command_words_outside_the_syntax_are_unknown`,
   `command::tests::fields_that_do_not_fit_are_malformed`.
5. The expression is entered one character at a time by the same function
   that the terminal uses, and the current line then equals, field by field,
   the items, cursor, selection and completeness written out in the test,
   with the source version increased by the number of characters; through
   the terminal, the entry keeps that line as its input. Test:
   `tests/terminal.rs`:
   `an_entered_line_has_the_structure_written_out_directly`.
6. A line that is not entered whole or not complete writes the position of
   the rejected byte, every hole or the first invalid part, and submits
   nothing; for an operand it writes which one. A byte that is rejected in any
   line of a command comes before a line that is not complete. Tests:
   `tests/typed_functions.rs`:
   `an_operand_that_is_not_complete_is_named_and_nothing_is_submitted`;
   `tests/terminal.rs`:
   `an_incomplete_line_writes_its_holes_and_is_not_submitted`,
   `empty_lines_and_lines_of_spaces_give_the_empty_line_hole`,
   `an_invalid_line_writes_its_first_invalid_part`,
   `calls_and_conditions_write_their_holes_and_invalid_parts`,
   `a_character_outside_the_character_set_is_an_error`,
   `nesting_deeper_than_the_limit_is_an_error`;
   `enter::tests::entering_stops_at_the_first_rejected_character_and_keeps_those_before`,
   `enter::tests::bytes_that_are_not_utf8_are_outside_the_character_set`,
   `enter::tests::other_rejections_are_named_by_their_kind`,
   `output::tests::holes_and_invalid_parts_are_written_by_their_kind`.
7. A line of more than 4,096 bytes, a carriage return at its end included,
   writes `LineTooLong`, is not submitted and never grows the line buffer
   beyond 4,096 bytes, and the next line runs; a line of exactly 4,096 bytes
   is submitted, and one carriage return before the line feed is dropped.
   Tests: `tests/terminal.rs`:
   `an_over_long_line_is_an_error_and_the_next_line_runs`,
   `a_line_of_exactly_the_limit_is_submitted`,
   `one_carriage_return_before_the_line_feed_is_dropped`;
   `line::tests::lines_end_at_line_feeds_and_the_last_may_lack_one`,
   `line::tests::one_carriage_return_at_the_end_of_a_line_is_dropped`,
   `line::tests::a_line_of_the_limit_is_read_and_one_byte_more_is_too_long`,
   `line::tests::a_line_without_a_line_feed_beyond_the_limit_never_grows_the_buffer_past_it`,
   `line::tests::an_interrupted_read_is_retried_and_another_error_is_returned`.
8. Results and errors are written as the display model writes them, with
   their source and settings versions and the place of an error, and with the
   condition and the assumptions of a value on lines of their own, also in
   the history; an error in an operand is written with its place in the line
   of that operand; a job whose deadline passed before its request ran writes
   `DeadlineExceeded` on the whole line; any other job without an output line
   writes an internal error with its versions and the reason; a job without a
   terminal state writes an internal error without versions, and the same
   in the history. Tests: `tests/typed_functions.rs`:
   `an_error_in_an_operand_is_placed_in_its_line`; `tests/terminal.rs`:
   `an_error_with_a_span_is_written_with_its_items`,
   `a_condition_and_assumptions_are_written_on_lines_of_their_own`,
   `a_job_past_its_deadline_writes_deadline_exceeded`,
   `jobs_that_end_without_a_line_write_an_internal_error_with_their_versions`,
   `a_job_without_a_terminal_state_writes_the_same_internal_error_in_the_history`.
9. Every line but the rows of a formula is written with each character outside
   0x20 to 0x7E escaped, the name of a parameter with control characters
   included, and the rendering itself is unchanged. The rows of a formula hold
   only the characters of [their character
   set](../../architecture.md#character-grid). Tests:
   `output::tests::printable_ascii_is_written_as_it_is`,
   `output::tests::every_other_character_is_escaped`,
   `output::tests::a_parameter_name_with_control_characters_is_written_escaped`;
   `tests/session.rs`: `a_session_writes_no_character_that_acts_on_the_terminal`.
10. The session script `tests/data/session-input.txt`, with two derivatives,
    an incomplete line, a line outside the syntax and the history, goes
    through a pipe into the built `kosmo`, and its standard output equals
    `tests/data/session-output.txt` byte for byte, with nothing on standard
    error and exit code 0, in two runs. Test: `tests/session.rs`:
    `the_session_writes_the_expected_output_in_two_runs`. Roots, a
    factorization, a value with its condition and an error are compared with
    the calculator, as its [requirements](calculator.md#requirements) say.
11. A second script, `tests/data/typed-functions-input.txt`, with a function,
    a root, a call with two arguments, `:simplify`, `:subs`, `:at`, a call of
    a name that kalyx does not know and the history, gives
    `tests/data/typed-functions-output.txt` byte for byte in the same way,
    also in two runs. Test: `tests/typed_functions.rs`:
    `a_session_with_functions_and_operands_writes_the_expected_output_in_two_runs`.
12. A value, a condition or assumptions whose formula has more than one row, or
    whose text has more than 80 characters, and which fits into 80 columns and 40
    rows, has it above its line, which is the same as without it, and the history has
    the lines alone. Tests: `tests/terminal.rs`:
    `a_formula_with_more_than_one_row_stands_above_its_line`,
    `a_value_its_condition_and_its_assumptions_stand_each_above_its_own_line`,
    `a_formula_of_eighty_columns_is_drawn_and_a_wider_one_is_not`,
    `a_formula_of_forty_rows_is_drawn_and_a_taller_one_is_not`,
    `history_lists_each_entry_with_its_line_and_result`. Of a long value the ends
    are drawn, with the number of what is left out, and what is too wide is broken
    into lines; a condition is only broken. Tests:
    `a_long_expansion_shows_its_ends_in_lines_above_all_of_it`,
    `a_long_product_shows_its_ends_in_lines`,
    `a_long_integer_is_shortened_and_a_long_condition_only_broken`,
    `a_formula_with_many_levels_shows_the_outer_ones`. A value beside a condition
    with too many nodes to leave anything out is drawn whole when it fits. Test:
    `a_value_beside_a_condition_with_too_many_nodes_is_still_drawn`.
13. A third script, `tests/data/formulas-input.txt`, with a fraction, a root, a
    function by cases, a value with its condition, `:ineq`, `:ask`, `:refine`, a
    state, an error in an operand and the history, gives
    `tests/data/formulas-output-ascii.txt` and `formulas-output-unicode.txt`
    byte for byte, each in two runs of the library function; the state comes
    from a job with ten times the work that kosmo allows. Neither output has a
    control character, and the lines of the results are the same in both. In
    the built `kosmo` only `--unicode` chooses the characters, whatever locale
    the environment names. Tests: `tests/session.rs`:
    `a_session_draws_its_formulas_as_expected_with_both_character_sets`,
    `a_session_writes_no_character_that_acts_on_the_terminal`,
    `only_the_argument_chooses_the_characters_of_the_formulas`.
14. The text of a term and of a function in a result, typed again, gives the
    same text. Test: `tests/typed_functions.rs`:
    `a_value_that_is_typed_again_is_written_in_the_same_way`.
15. A result that is written goes through the entries that make its parts, leave
    out parts of a long value and draw them, and a line that is not submitted
    through none of them. Test:
    `tests/result_call_relations.rs`:
    `a_result_reaches_its_pieces_and_its_characters`.
16. The clock of the program never goes back, and its forks read the same
    clock. Test:
    `clock::tests::readings_never_decrease_and_a_fork_reads_the_same_clock`.
17. The crates of `desktop/` depend on the framework only through
    `kosmo-sdk`, and the packages that `desktop/` resolves are exactly those
    of its allowlist: the layout and deps steps of `cargo xtask check`. That
    `kosmo-sdk` only re-exports is checked by review (see Limits). The
    example of the facade's crate documentation uses the Scratchpad and
    formula conversion through it.
