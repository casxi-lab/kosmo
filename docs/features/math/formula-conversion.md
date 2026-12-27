# Formula conversion

The library `kosmo-math-kalyx` in the `framework/` workspace turns a line of
[one-line formula input](one-line-editing.md) into the text that kalyx reads,
maps the ranges of kalyx's errors back to the line, and reads the text of a
value back into a line of its own, from which a copy can be reused. It
follows kalyx 0.2.0 from crates.io, the version that `framework/Cargo.lock`
locks, and it is the only crate of kosmo that depends on kalyx directly: the
layout step of `cargo xtask check` fails when any other crate, or `xtask`,
declares it.

The text runs with kalyx as a job of the job layer `kosmo-jobs`, on the kalyx
runner of this crate, as the [job layer](../framework/job-layer.md)
describes. The function
`read_output_line` of this crate reads an output line of kalyx into the
display model of `kosmo-math-model`, which writes each result as one to three
lines of text: [what a result shows](#what-a-result-shows) lists what it can
be, and the documentation of both crates states the rules. The design rules
are in [formula conversion](../../architecture.md#formula-conversion) and
[holes and completeness](../../architecture.md#holes-and-completeness) in
the architecture.

## Using it

The library has eight functions for formula conversion. `convert` takes a
snapshot of a line and gives its linear text, or the reason why there is none.
`convert_from` does the same for a line that is read from another start symbol,
such as a condition or a binding, and `input_start` says which one the input of
an operation is read from. `map_span` takes the snapshot of `convert` and
the span of a kalyx error and gives the place in the line that the error is about,
and `map_span_from` does so for the snapshot and the start symbol of
`convert_from`. `read_back` takes the display text of a value and gives a
snapshot of a separate line, or the reason why the value cannot be reused.
`read_back_as` does so for a value of any kind, from the start symbol of that
kind, and `read_back_in_templates` with a template for each of its divisions
and powers and each call of `sqrt`, `rootn`, `abs` and `piecewise`.
`RequestLines` converts the lines of a request, reads its output line and maps
the errors in them. A request that has
[operands](#operands-of-a-request) beside its input needs it, and so does one
whose input is a condition. The crate documentation has an example, which
`cargo test` runs.
Run the library's tests from the repository root with:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-math-kalyx
```

## Linear text

Only a complete line is converted. An incomplete line gives its holes and an
invalid line its first invalid part, as
[reading a line](one-line-editing.md#reading-a-line)
describes, and neither gives any text, so nothing is computed from them.

The linear text of a complete line is its characters as you typed them,
spaces included, with two changes to numbers, because kalyx 0.2.0 reads only
numbers of the forms `1` and `1.5`: a number that starts with a point gets a
`0` before it, and a number that ends with a point loses the point. A fraction
is written with `/`, a superscript with `^` and every other template as the call
of its function, with brackets where the text would otherwise read differently:
[two-dimensional editing](two-dimensional-editing.md#linear-text) states the
rules.

| Line | Text |
| --- | --- |
| `1.5 +  12` | `1.5 +  12` |
| `.5+1.` | `0.5+1` |
| `x^.5` | `x^0.5` |
| `2*(x+1)`, after inserting the line `x+1` after `2*` | `2*(x+1)` |
| `piecewise(x >= .5, x, 1.)` | `piecewise(x >= 0.5, x, 1)` |
| `pi(x)` | `pi(x)` |

- Names are split as text: letters, digits and `_` that follow a letter or
  `_` belong to one name, so `xy` is one name, not $x \cdot y$. Names are
  case-sensitive, and `Pi`, `ii`, `pi2`, `e` and command words such as `diff`
  are ordinary names.
- Calls, a name followed by a bracket with spaces allowed between, and the
  reserved names `pi`, `i` and `undefined` are written as typed. The table
  below says what kalyx reads and what kosmo judges itself before it submits
  a line.
- A complete line holds no juxtaposition such as `2x`, no unary plus and only
  ASCII characters. So its text uses only the grammar of kalyx 0.2.0, apart
  from a call of a name that kalyx does not know and a reserved name in the
  place of a variable, as in `derivative(x, pi, 1)`, which kalyx reports as
  unsupported. kalyx reads the text with the precedence and associativity that
  the editing structure reads: `1+2*3` is
  7, `2^3^2` is 512, `-2^2` is $-4$, `2^-1^2` is $1/2$ and `-2^2 + 2^3^2` is
  508.

### What a line can say to kalyx

| Subject | Rule | Tests |
| --- | --- | --- |
| Applicable version | kalyx 0.2.0, the version that `framework/Cargo.lock` locks. A later version is checked against every row of this table, and its functions against the heads that kosmo knows | `tests/replay.rs`: `each_input_gives_the_frozen_output_or_a_listed_difference`; `tests/typed_lines.rs`: `the_heads_were_checked_against_the_locked_kalyx` |
| Calls and reserved names | A line can hold every function and operator of an expression: `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `exp`, `log`, `sqrt`, `abs`, `rootn`, `root`, `croot`, `piecewise`, `derivative` and `substitute`, and in a condition also `not`, `and`, `or`, `defined` and the nine predicates such as `is_real`, with the arguments that [one-line editing](one-line-editing.md#what-can-stand-where) lists. kosmo itself finds a wrong number of arguments, a condition in the place of a value and a variable that is no bare name, and does not submit such a line. It does not know the names of all functions: a call of any other name, a reserved name included, is submitted, and kalyx reports it as a syntax error with the range of the name alone. `pi` and `i` are constants. `undefined` has no value: evaluating it is an error outside the domain, with the range of the name | `tests/typed_lines.rs`: `no_submitted_line_is_a_syntax_error`, `each_head_takes_the_arguments_that_kalyx_takes`, `a_head_stands_only_where_kalyx_takes_it`, `a_call_of_an_unknown_name_is_a_syntax_error_at_the_name`, `a_line_that_is_held_back_is_a_syntax_error`, `an_invalid_part_is_where_kalyx_reports_the_error`; `tests/complete_inputs.rs`: `reserved_names_and_calls_are_passed_on_unchanged` |
| Operand table and start symbols | A request has its input and an ordered table of operands, each with the name of its role. `subs` has one or more with the role `binding`, one for each name; `at` has one with the role `point`, `ask` one with the role `property` and `refine` one with the role `width`; the other operations that kosmo submits have none. For `fexpr` and `ask` kalyx also takes assumptions with the role `scope`, which kosmo does not submit. The input of `ineq` is read from `Start::Condition` and every other input from `Start::Input`, a `binding` such as `x = 2` from `Start::Binding` and an operand of the other three roles from `Start::Input`. kalyx takes the bindings of a `subs` at once, so `x = y` and `y = x` exchange the two names, and it reports as an invalid binding, at the name, a name that an earlier one binds already and the names `pi`, `i` and `undefined` | `tests/job_requests.rs`: `an_operation_computes_with_its_operands`; `request_lines::tests::each_line_is_converted_from_the_start_symbol_of_its_role`, `request_lines::tests::the_input_is_read_from_the_start_symbol_of_its_operation`, `request_lines::tests::a_property_and_a_width_are_operands_that_are_read_as_values`; `tests/error_spans.rs`: `an_error_in_any_line_of_a_request_maps_back_into_that_line`, `a_reserved_name_is_not_bound_by_an_operand` |
| Base of positions | An error names an operand, 0 for the input and $k$ for the $k$-th entry of the table, and a half-open range of bytes of the text of that operand, counted from 0, or no range. It maps back into the line of that operand by the rules of [error ranges](#error-ranges). An error line that names no operand has its range in the text of the input; without a range the error can also be about the request as a whole: an operand that is missing, the variable, or the bytes of all texts together | `tests/error_spans.rs`: `an_error_in_any_line_of_a_request_maps_back_into_that_line`, `an_error_about_a_whole_operand_maps_to_its_line` |
| Limits | The texts of the input and of all operands together have at most 65,536 bytes under the default limits; the names of the roles, the operation and the variable do not count. One byte more is a resource limit without a range, or, when the request has no operands, with the range of the whole input. kalyx checks this, not kosmo. A complete line has at most seven bytes for each of its items, so one line always fits: [limits](#limits) | `tests/job_requests.rs`: `the_texts_of_a_request_have_the_limit_of_its_input_together`; `tests/template_lines.rs`: `random_formulas_keep_their_operations_in_the_converted_text` |
| Generated writing | The characters as typed, spaces included, with `0` before a number that starts with a point and without the point that ends a number. In a line of characters nothing else is added, left out or put in another order; a [template](two-dimensional-editing.md#linear-text) adds its sign and the brackets that it needs | `conversion::tests::numbers_with_a_point_at_either_end_are_normalized`, `conversion::tests::everything_but_numbers_is_written_as_typed` |
| Reading back by kind of value | The text of a value is read back from the start symbol of its kind: `term`, `function-value`, `real-algebraic` and `complex-algebraic` from `Start::Input`, so that a copy can go into a line, and `real-set`, `number-field` and `field-element` from the start symbol of the same name. The other 16 kinds are not read back, also when their text happens to be an expression. The condition and the assumptions of a value are not part of its text | `tests/read_back.rs`: `a_value_is_read_back_from_the_start_symbol_of_its_kind`, `a_value_of_the_other_kinds_is_not_read_back_whatever_its_text_is`; `read_back::tests::the_text_of_a_value_is_read_from_the_start_symbol_of_its_kind_only` |
| Linear targets of templates | Each of the six [two-dimensional templates](../../architecture.md#two-dimensional-templates) has one writing, with its parts in the order of the arguments: `(numerator)/(denominator)`, `(base)^(exponent)`, `sqrt(radicand)`, `rootn(radicand, degree)`, `abs(content)` and `piecewise(condition, value, otherwise)`. The brackets of the first two are written only where they are needed, and the whole template gets brackets where the text would otherwise read differently, as in `2*(1/3)`. `x^(1/2)` is not turned into a root. A derivative has no template and is typed as `derivative(u, x, 1)`, which kalyx keeps as it is; `:diff` computes one | `conversion::tests::templates_are_written_with_brackets_where_they_need_them`; `tests/template_lines.rs`: `the_templates_of_the_functions_are_converted_and_read_back_the_same`, `random_formulas_keep_their_operations_in_the_converted_text`, `the_errors_of_kalyx_are_marked_on_the_smallest_part_around_them`; requirements 6 and 9 of [two-dimensional editing](two-dimensional-editing.md#requirements) |
| Static tables of functions and operations | kalyx has no list of its functions and operations that a program can ask for, so the [catalog of kosmo](../framework/controls.md#the-panels-of-templates-and-functions) is a table for the locked version. An operation too many or too few fails a test, which compares the table with a copy of the index in kalyx's contract, and every new version is checked against it. No index lists the functions and the constants, so a new one shows only in the check of a new version | `tests/catalog.rs`: `the_functions_are_the_checked_heads_with_the_same_parameters`, `kalyx_reads_each_function_with_its_parameters_and_no_other_number`, `kalyx_reads_each_constant_as_a_value_and_reserves_its_name`, `kalyx_reads_each_template_that_is_inserted_and_filled_in`, `the_operations_are_those_of_the_index_in_its_order`, `an_operation_too_many_or_too_few_is_named`, `each_operation_reads_what_its_row_says_and_nothing_else` |

kalyx reads more than an expression in some places: an operation can take a
condition as its input, and the names `true` and `false` are truth values there.
In the place of a value they are ordinary names for kosmo and kalyx alike.

## Error ranges

An error line of kalyx 0.2.0 gives the span of the error: a half-open range
of bytes of the text, `start..end`, which may be empty, or `-` for an error
that has no range, such as an unknown symbol in an evaluation. The span maps
back to the line:

- The text is made of parts, one for each token and each space of the line, and
  one for the sign and each added bracket of a template.
  A non-empty span maps to the items from the first item of the part that
  holds its first byte to the end of the part that holds its last byte. A
  span over a number therefore covers all of the number's items, the point
  that conversion left out or wrote a `0` before included. kalyx 0.2.0
  reports spans that start and end at the edges of tokens; only a non-empty
  span that starts or ends inside a part grows to the edges of that part.
- When the two parts lie in different slots, the span maps to the items of the
  innermost block around both, in which a template is one item. A span over
  exactly the brackets that conversion added around the content of a slot, and
  what they hold, maps to all the items of that slot.
- The text depends on the start symbol from which the line was converted: a
  condition that starts with a template can have a pair of brackets more. So
  the span of an error is mapped with the same start symbol: in the input that
  of the operation, which `input_start` gives, and in an operand beside it that
  of its role.
- An empty span always maps to a position between two items: at the edge of
  a part, the position there or the nearest one before it, and inside a part,
  the position before the part. `-` maps to the whole line. A span that runs backwards or past the
  end of the text is rejected.

In this table, the items are a half-open range of the line, like the span:

| Line | Text | Error | Span | Items |
| --- | --- | --- | --- | --- |
| `0*(1/0)` | `0*(1/0)` | division by zero | `3..6` | `3..6`, `1/0` |
| `a*b/(x-x)*c` | `a*b/(x-x)*c` | division by zero | `0..9` | `0..9`, `a*b/(x-x)` |
| `.5+1./0` | `0.5+1/0` | division by zero | `4..7` | `3..7`, `1./0` |
| `2/0.` | `2/0` | division by zero | `0..3` | `0..4`, `2/0.` |
| `x^.5` | `x^0.5` | exponent not an integer | `2..5` | `2..4`, `.5` |
| `f (x)` | `f (x)` | unknown function | `0..1` | `0..1`, `f` |
| `2*log (0)+1` | `2*log (0)+1` | argument outside the domain | `2..9` | `2..9`, `log (0)` |
| `x` | `x` | unknown symbol in an evaluation | `-` | the whole line |

In a line with templates the items can lie in a slot, whose own items are
counted from 0:

| Line | Text | Error | Span | Items |
| --- | --- | --- | --- | --- |
| $\frac{\frac{1}{0}}{2}$ | `(1/0)/2` | division by zero | `1..4` | `0..1` of the numerator, $\frac{1}{0}$ |
| $2^{\frac{1}{0}}$ | `2^(1/0)` | division by zero | `3..6` | `0..1` of the exponent, $\frac{1}{0}$ |
| $\frac{1}{1-1} + 2$ | `1/(1-1)+2` | division by zero | `0..7` | `0..1` of the line, $\frac{1}{1-1}$ |
| $0^{-1} + 1$ | `0^(-1)+1` | division by zero | `0..6` | `0..2` of the line, $0^{-1}$ |

The same mapping works on a line that is not complete, with the span taken
over the line written by the same rules. Such a line is never converted. A
line with no number that starts or ends with a point is written as typed, so
if its characters are given to kalyx as they are, the span of its syntax
error maps back to the line. kalyx reports only the first error of a text,
however many holes the line has, and the tests check only three such lines,
whose errors map back as follows: the empty span at the end
of `1+` to the position of the missing operand; the error of `2(x+1)` to its
`(`, which starts at the position of the missing operator; and the error of
`1)` to the surplus `)`.

## Operands of a request

Some operations need more than one formula: a substitution has its bindings, the
value at a point has the point, a question has its property, and roots in small
intervals have the width of the intervals. Each of them is a line of its own,
with its own snapshot, and `RequestLines` holds these lines in order: the input,
operand 0, and then the operands from 1 on, each with its role. It has three
uses:

- `request` converts each line and gives the request for the
  [job layer](../framework/job-layer.md), or names the first line that is not
  complete, by its operand, with the reason. The input is read from the start
  symbol that `input_start` gives for the operation, a condition for `ineq` and
  a value for the others, and each operand from the start symbol of its role, so
  `x = 2` is a complete binding and no complete point. Without operands the
  request is the one that the text of `convert_from` gives.
- `map_span` takes the operation, the operand and the span of an error and gives
  the place in the line of that operand, in the snapshot from which its text was
  converted. The operation says from which start symbol the input was read. An
  operand that the request does not have is refused.
- `read_output_line` reads the [output line](#output-lines) of the request of an
  operation and places an error in the line of the operand that it is about, as
  `map_span` does. The function of the same name outside `RequestLines` takes a
  snapshot that `convert` converted, so it is not for the request of `ineq`,
  although that has no operand beside its input. In a calculation that the
  request ran inside itself, only the first text is known to be that operand; an
  error in another one keeps its location and span. A line that
  names an operand which the request does not have, or a span outside the text
  of its operand, is an internal error like any other line that cannot be read.

In this table, the lines of the substitution are given in order:

| Input and bindings | Error | Operand and span | Items of that line |
| --- | --- | --- | --- |
| `.5+x/0`; `x = 1`; `y = 2` | division by zero | 0, `4..7` | `3..6`, `x/0` |
| `x+y`; `x = .5/0`; `y = 2` | division by zero | 1, `4..9` | `4..8`, `.5/0` |
| `x+y`; `x = .5`; <code>&nbsp;&nbsp;x = 2</code> | invalid binding | 2, `2..3` | `2..3`, `x` |

kosmo does not check whether an operation takes the operands that it is given,
whether two bindings have the same name, nor whether a binding is one of a
reserved name: kalyx reports all three, a missing operand without a place and
the others at the operand. A request has the source version of its input. The
operands belong to that request alone and have no version of their own in it.

## What a result shows

kalyx 0.2.0 writes the outcome of a job as one output line of one of five
kinds. kosmo reads the line and writes the result as lines of text, whose
formulas the [calculator](../desktop/calculator.md#results) and the [line-mode
terminal](../desktop/line-mode-terminal.md#formulas-in-two-dimensions) also draw
in two dimensions:

```text
function-value (source 1, settings 0): log(x)
condition (source 1, settings 0): x != 0
```

The first line has the value, the state or the error. A condition under
which a value holds has a line of its own, and so have the assumptions that
the value was computed under. The line-mode terminal writes all of them, also
in its history. The calculator has them among the lines of the result and of
its entry in the history, which [scroll](../desktop/calculator.md#scrolling)
where a small window has no room for them. A [copy of a
value](presentation-tree.md#copying) takes its condition and its assumptions along.

A line that is not written as one of the five kinds, for example with a field
more or fewer, is shown as an internal error that says why. It is never left
out, and never shown as a result.

The tables below name everything that a line can hold as kalyx names it. The
last column of each names the test that checks the row, in
`framework/math-kalyx/tests/` or, for `result_view.rs` and `display_settings.rs`, in
`framework/math-controls/tests/`.

### Output lines

| Line | Fields | Shown as | Checked by |
| --- | --- | --- | --- |
| `value` | 5 | `value` and the text of an expression | `output_lines.rs`: `a_line_of_each_kind_is_read_and_one_with_a_field_more_or_fewer_is_not` |
| `state` | 5 | `state` and the name of a mathematical state, such as `NotApplicable` | `output_lines.rs`: `a_line_of_each_kind_is_read_and_one_with_a_field_more_or_fewer_is_not` |
| `error` | 11 | `error`, the kind of the error and its place in the line that you typed | `output_lines.rs`: `a_line_of_each_kind_is_read_and_one_with_a_field_more_or_fewer_is_not` |
| `answer` | 8 | the kind of the value and its text, then its condition and its assumptions | `output_lines.rs`: `a_line_of_each_kind_is_read_and_one_with_a_field_more_or_fewer_is_not` |
| `error-at` | 12 | an `error` with its location: the operand, and the calculation inside the job, that it is in | `output_lines.rs`: `a_line_of_each_kind_is_read_and_one_with_a_field_more_or_fewer_is_not` |

The text of an error ends with its place. In the line that you typed that is
` at items a..b`, ` at position i` or ` on the whole line`. The numbers count
the characters of the line as it is written in one line, so `1/0` is
` at items 0..3` also when it is one fraction, which is a single item of its
block. In the line of an [operand](#operands-of-a-request) ` of operand k`
follows, as in
`DivisionByZero at items 5..9 of operand 2`. When the error is in a text whose
line is not known, or in a calculation that the request runs inside itself, a
location follows, as in these two:

```text
OutsideDomain at items 0..6 (location 0>ineq#0)
ContradictoryAssumptions at bytes 13..24 (location 1)
```

The first number of a location says which text the error is in: `0` is the
line, `1` the first operand beside it, and so on. ` at bytes a..b` counts in
the text of an operand whose line is not known. `>ineq#0` adds that the error
is in the first text of the calculation `ineq` inside the request. The place of
an error in a slot of a template is counted in the whole line too, and the text
does not name the slot.

### Display items

| Item | Shown | Checked by |
| --- | --- | --- |
| `condition` | when the value has a condition other than `-` and `true`, which say nothing | `output_lines.rs`: `a_condition_and_assumptions_are_lines_of_their_own` |
| `assumptions` | when the value has assumptions other than `-` | `output_lines.rs`: `a_condition_and_assumptions_are_lines_of_their_own` |

Several conditions are one text, as in `and(x != 0, y != 0)`. A condition is
what kalyx states: a function such as `log` or `tan` adds one, and so does a
factor that cancels. A power with a negative exponent that stays in the value
adds none, so the value `x^(-1)` of `1/x` comes without a condition.

### Numbers in another notation

A value that is an integer or a fraction as a whole can be shown in [another
notation](presentation-tree.md#numbers-in-another-notation), as the reader
[chooses](../desktop/calculator.md#how-numbers-are-shown). The terminal always writes the
exact text, and so does a copy. A rounded number stands behind `≈`, and text says
`approximately` before it.

| Notation | `2/3` with 6 digits | `5/4` | Checked by |
| --- | --- | --- | --- |
| Fraction | `2/3` | `5/4` | `display_settings.rs`: `a_number_has_the_sign_and_the_word_exactly_when_it_is_rounded` |
| Decimal | `≈ 0.666667` | `1.25` | `display_settings.rs`: `a_number_has_the_sign_and_the_word_exactly_when_it_is_rounded` |
| Scientific | `≈ 6.66667·10^-1` | `1.25` | `display_settings.rs`: `a_number_has_the_sign_and_the_word_exactly_when_it_is_rounded` |
| Engineering | `≈ 666.667·10^-3` | `1.25` | `display_settings.rs`: `a_number_has_the_sign_and_the_word_exactly_when_it_is_rounded` |

Its digits are compared with those of a long division in
`framework/math-model/tests/number_format.rs`.

### Value kinds

A value of seven of the 23 kinds is text that kalyx reads back: the third
column names the start symbol of kalyx's grammar that reads it. The other 16
kinds can only be viewed and copied.

| Kind | Value | Read back from | Checked by |
| --- | --- | --- | --- |
| `term` | an expression | `input` | `output_lines.rs`: `a_line_of_each_kind_is_read_and_one_with_a_field_more_or_fewer_is_not` |
| `divrem` | a quotient and a remainder | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `gcdex` | a greatest common divisor and the two factors that give it | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `squarefree` | a factorization into squarefree parts | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `roots` | real roots with their multiplicities | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `root-count` | the number of real roots | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `function-value` | an expression, with the condition under which it equals the input | `input` | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `factorization` | a factorization into irreducible factors | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `partial-fractions` | a partial fraction decomposition | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `rational-function` | a quotient of two polynomials | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `query` | the answer to a question, and what it rests on | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `multivariate-ring` | a ring of polynomials in several variables | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `multivariate-polynomial` | a polynomial in several variables | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `multivariate-division` | the quotients and the remainder of a division by several polynomials | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `multivariate-factorization` | a factorization of a polynomial in several variables | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `series` | the beginning of a power series | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `real-algebraic` | a real algebraic number | `input` | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `complex-algebraic` | a complex algebraic number | `input` | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `complex-roots` | complex roots with their multiplicities | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `real-set` | a set of real numbers | `set_input` | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `relation` | the solutions of an inequality or a system, and what is left unsolved | view and copy only | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `number-field` | a number field | `field_input` | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |
| `field-element` | an element of a number field | `element_input` | `output_lines.rs`: `every_kind_of_value_is_read_by_its_name` |

### Error kinds with an explanation

The calculator shows a line of explanation below an error of these kinds, in
the language of its interface. The line-mode terminal, whose texts are not
translated, shows the name of the kind alone, as both do for every other kind.

| Kind | English | German | Checked by |
| --- | --- | --- | --- |
| `OutsideDomain` | A function or the operation is not defined for this input | Eine Funktion oder die Operation ist für diese Eingabe nicht definiert | `result_view.rs`: `each_error_with_an_explanation_shows_it_in_both_languages` |
| `VariableMismatch` | The operands do not belong together, such as elements of two fields | Die Operanden passen nicht zusammen, etwa Elemente zweier Körper | `result_view.rs`: `each_error_with_an_explanation_shows_it_in_both_languages` |
| `InvalidInterval` | The operation cannot use this interval or width, for example because the ends are in the wrong order | Die Operation kann dieses Intervall oder diese Breite nicht verwenden, etwa weil die Enden vertauscht sind | `result_view.rs`: `each_error_with_an_explanation_shows_it_in_both_languages` |
| `ContradictoryAssumptions` | The assumptions contradict each other | Die Annahmen widersprechen einander | `result_view.rs`: `each_error_with_an_explanation_shows_it_in_both_languages` |
| `InvalidBinding` | A name is given a value twice or cannot have one, or the value is not written as name = value | Ein Name erhält zweimal einen Wert oder kann keinen erhalten, oder der Wert steht nicht als Name = Wert | `result_view.rs`: `each_error_with_an_explanation_shows_it_in_both_languages` |

## Reading back

The display text of a value is read back by typing it into a new line as one
insertion. The line must be complete from the start symbol of the [kind of the
value](#value-kinds). Its snapshot is then returned, and its linear text is the
display text itself, which kalyx 0.2.0 reads as the same value. `read_back_as`
takes the kind and the text; `read_back` takes the text of an expression.
Reading back is only for reusing a value. What is shown in two dimensions is
made from the display text itself, as [presentation tree](presentation-tree.md)
describes, without a line in between.

The kind decides, not the text. A copy of a value can be inserted into the line
you are editing when its kind is read from `input`: `term`, `function-value`,
`real-algebraic` and `complex-algebraic`. A set, a number field and an element
of one are read back too, and a copy of one is a formula of its kind, but it does
not belong in that line: kalyx does not read it as an expression, although the
line takes `Iio(0)` as the call of a function that it does not know. kalyx 0.2.0 reads a set as the input
and as an operand of its operations on sets, and a number field as an operand;
none of its operations reads an element in the form in which it writes one. A
factorization is never read back although its text could be read as an
expression. Only the text of the value is read back: a condition or an
assumption of the value does not come along.

`read_back_in_templates` takes the kind and the text too, and gives a line in
which each division, each power and each call of `sqrt`, `rootn`, `abs` and
`piecewise` is a template, as [reading a line into
templates](two-dimensional-editing.md#reading-a-line-into-templates) describes.
That line has the same operations as the text, but not always the same linear
text, because the brackets that a slot does not need are gone. The text is read
as it is written: kalyx writes `1/pi` as `pi^(-1)`, and that gives `pi` with the
exponent $-1$. [Reusing a result](../framework/scratchpad.md#reuse) in the
Scratchpad goes through this function.

A value whose text the editing structure rejects, or whose line is not
complete, cannot be reused, and the reason says why: for example a text
longer than the 4,096 bytes of one insertion, or one whose brackets and unary
minus signs nest more than 64 deep. Nothing is inserted anywhere.

## Limits

- The rules hold for kalyx 0.2.0 and were checked against its grammar and
  output lines. It reads the same two forms of numbers as kalyx 0.1.0, and
  its spans have the same meaning, but it reads `pi`, `i` and the calls of
  its functions, which kalyx 0.1.0 reported as unsupported. When kosmo moves
  to a later kalyx version, the writing of numbers, calls and reserved names
  and the meaning of spans are checked again, and the outputs of a frozen
  corpus of old inputs are compared with those of the new version.
- Reading back is bounded by the limits of the editing structure: one
  insertion holds at most 4,096 bytes and a line at most 4,096 items. Of the
  49 answers of kalyx 0.2.0's answer vectors that are values, two, of 4,749
  and 10,567 bytes, are too long to be reused; the other 47 read back.
  Brackets and unary minus signs nest at most 64 deep in a line. A value can
  be nested deeper than the line that it was computed from, since kalyx
  writes `1/pi` as `pi^(-1)` and `sin(1)-exp(1)` as `-exp(1) + sin(1)`, so
  the value of a deeply nested line can be nested too deep to be reused.
  Neither bound holds for what is shown: a value, its condition and its
  assumptions share [65,536 bytes](presentation-tree.md#limits) there, and the
  calculator shows [fewer](../framework/controls.md#limits).
- Conversion adds one byte for each number that starts with a point, so the text
  of a full line of 4,096 characters has at most 5,461 bytes, far within kalyx's
  default limit of 65,536 input bytes. A fraction and a superscript are one item
  each and give at most seven bytes, their sign and three pairs of brackets. A
  root and a piecewise value give up to 15 for the name, the brackets and the
  commas, but a complete one has enough items in its slots that all of them
  together stay below seven bytes for each. So no line has more than 28,672. The
  operands of a request count towards the same limit, so twelve lines of
  characters, or two lines with templates, always fit. kalyx counts exponents
  and operator chains in its depth limit, which the editing structure does not,
  so a complete line such as `2` followed by 128 times `^2` is reported by kalyx
  as a resource limit, at the `^` that opens the level past the limit.
- kalyx reads display text under the limits of each request like any other
  input, so the text of a value near those limits reads back as a line but is
  read by kalyx only under larger limits.
- The tests read a copy of kalyx 0.2.0's answer vectors in
  `framework/math-kalyx/tests/data/`, whose README states its source and
  checksum. They check, by term, that each `ok` answer of the copy that fits
  one insertion is what the locked kalyx computes for its input, but not that
  the copy is byte for byte that version's file, nor its error cases.
- Some inputs that kalyx 0.1.0 computed exceed a resource limit with kalyx
  0.2.0 and have no value, for three reasons. A product or a quotient of long
  integers is charged by the product of their lengths in machine words. An
  integer power is charged in the same way for each step that computes it.
  And a number times a sum multiplies its numbers in another order, so that a
  step can need an integer longer than `max_integer_bits`, 4,096 bits. This
  is not only about expansions with long coefficients, such as that of
  `(x+1)^210` in `x`: 55 powers `2^4000` subtracted one after another, with
  no product and no expansion, need more than kalyx's default `max_work` of
  100,000 as well. The calculator and the line-mode terminal show results
  under kosmo's own [default
  limits](../framework/job-layer.md#jobs-and-bounds), whose `max_work` is
  1,000,000. Under these both inputs have their value. An input that needs
  still more work, or a longer integer, has none: it reports the resource
  limit, or its job reports that the result does not fit the limits.

## Requirements

The tests are in `framework/math-kalyx`: the unit tests in the `tests`
modules under `src/` (named here with their module, such as
`conversion::tests::…`) and the integration tests in `tests/` (named with
their file), which read text with kalyx 0.2.0. The tests of the layout step
are in `xtask/src/layout/tests.rs`.

1. Only a complete line is converted: an incomplete line gives exactly its
   holes, an invalid line its first invalid part, and neither gives text.
   Tests: `tests/incomplete_inputs.rs`: `one_over_a_hole`,
   `a_hole_plus_a_hole`, `x_to_the_power_of_a_hole`,
   `a_left_bracket_before_a_hole`,
   `an_unclosed_bracket_after_deleting_the_right_one`,
   `an_empty_line_after_deleting_its_only_item`,
   `a_number_before_a_name_misses_an_operator`,
   `a_number_before_a_bracket_misses_an_operator`,
   `a_unary_minus_before_a_hole`, `one_plus_a_unary_minus_before_a_hole`,
   `a_left_bracket_typed_before_a_closed_pair`,
   `a_call_without_its_last_argument`,
   `a_condition_without_its_comparison`; `tests/random_lines.rs`:
   `random_incomplete_lines_convert_to_their_holes_only`;
   `conversion::tests::incomplete_lines_give_their_holes_and_no_text`,
   `conversion::tests::invalid_lines_give_their_invalid_part_and_no_text`.
2. The text is the line as typed, spaces included, with a `0` before a
   number that starts with a point and without the point that ends a number.
   Tests: `tests/complete_inputs.rs`:
   `numbers_are_written_as_kalyx_reads_them`;
   `conversion::tests::numbers_with_a_point_at_either_end_are_normalized`,
   `conversion::tests::everything_but_numbers_is_written_as_typed`. A fraction
   and a superscript are written with the brackets that they need. Test:
   `conversion::tests::templates_are_written_with_brackets_where_they_need_them`.
3. kalyx 0.2.0 reads the text of a complete line as the reading of the
   editing structure: names split as text, the precedence and associativity
   of each operator, and the brackets that fragment insertion adds. Tests:
   `tests/complete_inputs.rs`: `names_are_split_as_text`,
   `precedence_and_associativity_follow_the_grammar`,
   `a_unary_minus_and_a_tower_of_powers_in_one_line`,
   `brackets_added_by_fragment_insertion_are_written`.
4. Calls and reserved names are written as typed. kalyx 0.2.0 reads `pi`,
   `i` and the calls of its functions as terms. It reports a
   call of a name that it does not know, a reserved name included, as a
   syntax error with the range of the name, and `undefined` and a call
   outside the domain of its function as an error outside the domain, with
   the range of the name or of the whole call. Tests:
   `tests/complete_inputs.rs`:
   `reserved_names_and_calls_are_passed_on_unchanged`;
   `tests/error_spans.rs`: `reserved_names_and_calls_map_to_their_writing`.
5. Of the random complete lines, whose calls all have names that kalyx 0.2.0
   does not know, exactly those that hold a call give a syntax error, with
   the range of the first of these names, and none is unsupported. A line
   with `undefined` has no term, and no line without it gives an error
   outside the domain. Test: `tests/random_lines.rs`:
   `random_complete_lines_convert_to_text_that_kalyx_reads_except_unknown_calls`.
6. The span of an error maps back by parts, so a span over a number covers
   all its items; on a line written as typed it covers the same items as its
   bytes. Tests: `tests/error_spans.rs`:
   `a_division_by_zero_maps_to_the_chain_up_to_the_divisor`,
   `an_exponent_that_is_not_an_integer_maps_to_the_exponent`,
   `spans_over_normalized_numbers_cover_all_their_items`,
   `a_tower_past_the_depth_limit_maps_to_the_operator_that_opens_the_level`;
   `tests/random_lines.rs`:
   `random_complete_lines_convert_to_text_that_kalyx_reads_except_unknown_calls`;
   `span::tests::a_span_of_a_line_written_as_typed_covers_the_same_items`,
   `span::tests::a_span_over_a_normalized_number_covers_all_its_items`,
   `span::tests::a_span_that_starts_or_ends_inside_a_part_grows_to_its_edges`,
   `span::tests::spaces_are_parts_of_their_own`; in `kosmo-math-model`,
   `linear_text::tests::the_parts_cover_the_text_and_every_item`.
7. An error without a span maps to the whole line, an empty span always to
   a position, also inside a part, and a span outside the text is rejected.
   Tests: `tests/error_spans.rs`:
   `an_error_without_a_span_maps_to_the_whole_line`;
   `span::tests::an_error_without_a_span_is_about_the_whole_line`,
   `span::tests::an_empty_span_marks_the_position_between_parts`,
   `span::tests::an_empty_span_inside_a_part_marks_the_position_before_it`,
   `span::tests::a_span_outside_the_text_is_rejected`.
8. For three lines that are not complete and have no number that starts or
   ends with a point, the syntax error of the line given to kalyx as it is
   maps back to the line: to its missing operand, to the bracket at which its
   missing operator starts, or to its invalid part. Test: `tests/error_spans.rs`:
   `syntax_errors_of_the_line_itself_map_back_to_the_line`.
9. The answers of kalyx 0.2.0's answer vectors that are values and fit one
   insertion, 47 of them, read back into complete lines whose text kalyx
   reads as the same terms, and so does the display text of each of those
   values. Tests: `tests/read_back.rs`:
   `the_answer_vectors_hold_forty_nine_ok_answers`,
   `answers_within_one_insertion_read_back_and_convert_to_the_same_terms`,
   `the_display_text_of_each_value_reads_back`;
   `read_back::tests::display_text_reads_back_into_a_complete_line`. Two
   values of each of the seven kinds that are read back give their display
   text again from the start symbol of the kind, and one of each of the other
   16 is not read back. Tests: `tests/read_back.rs`:
   `a_value_is_read_back_from_the_start_symbol_of_its_kind`,
   `a_value_of_the_other_kinds_is_not_read_back_whatever_its_text_is`,
   `the_values_are_two_of_each_kind_that_is_read_back_and_one_of_each_other`.
10. A value that does not read back into a complete line is not reusable,
    with the reason, and nothing is inserted. Tests: `tests/read_back.rs`:
    `answers_longer_than_one_insertion_are_not_reusable`,
    `a_value_nested_deeper_than_a_line_is_not_reusable`;
    `read_back::tests::text_longer_than_one_insertion_is_not_reusable`,
    `read_back::tests::text_that_the_editing_structure_rejects_is_not_reusable`,
    `read_back::tests::text_that_is_not_a_complete_line_is_not_reusable`,
    `read_back::tests::the_text_of_a_value_is_read_from_the_start_symbol_of_its_kind_only`.
11. No crate other than `kosmo-math-kalyx`, and not `xtask`, declares kalyx.
    Tests: `xtask/src/layout/tests.rs`:
    `rejects_kalyx_in_the_dev_dependencies_of_the_math_model`,
    `no_other_crate_declares_kalyx_in_any_table`,
    `an_export_crate_may_not_declare_kalyx_either`,
    `crates_of_other_workspaces_may_not_declare_kalyx`,
    `kalyx_is_found_by_its_package_name_when_renamed`,
    `an_entry_that_is_not_inherited_is_not_named_by_the_root`,
    `a_package_with_a_name_like_kalyx_is_not_kalyx`,
    `a_key_named_kalyx_that_renames_another_package_is_not_kalyx`,
    `an_inherited_kalyx_is_kalyx_whatever_package_the_entry_names`,
    `an_inherited_entry_naming_kalyx_is_not_kalyx_when_its_root_declares_another`,
    `xtask_may_not_declare_kalyx`,
    `an_optional_kalyx_is_still_kalyx`,
    `an_inherited_kalyx_that_no_root_declares_is_still_kalyx`,
    `the_kalyx_adapter_may_declare_kalyx_in_any_table`,
    `crates_may_reach_kalyx_through_the_adapter`.
12. An old input keeps its result on the locked kalyx: of the 479 inputs of
    the corpus frozen with kalyx 0.1.0 and the 602 of the corpus frozen with
    kalyx 0.2.0, each that read as a term, a condition or a set reads as the
    same one, each old value reads back as before, and each output line is
    the frozen one, byte for byte, or is listed with the new line and the
    place in kalyx's contract that states the change. Under kosmo's default
    limits every old value of the first corpus but one comes out again, byte
    for byte. Its operations, `eval`, `expand` and `diff`, write only value and
    error lines. The second corpus has every operation of kalyx 0.2.0, with
    every kind of output line, of value and of an error that a request can
    give, and inputs on both sides of each limit. Each typed line still converts
    to the text that kalyx read, and the lines of a request to its operands.
    Each corpus is the frozen file, by its SHA-256. Tests: `tests/replay.rs`:
    `each_corpus_is_the_frozen_file`,
    `the_first_corpus_holds_values_errors_and_the_reserved_names`,
    `the_second_corpus_holds_every_kind_of_line_value_and_error`,
    `each_typed_line_converts_to_the_text_of_its_row`,
    `each_input_gives_the_frozen_output_or_a_listed_difference`,
    `the_default_limits_of_kosmo_keep_every_value_of_the_first_corpus_but_one`,
    `the_first_corpus_writes_only_values_and_errors`,
    `the_comparison_finds_each_kind_of_problem`. Typing the text of each of
    them gives the same line, holes and invalid part as before, except for
    the five of the first corpus that hold a comparison sign or a comma and
    could not be typed then. Test: `tests/replay.rs`:
    `typing_each_text_gives_the_same_line_as_before_or_a_listed_one`.
13. No line that kosmo submits is a syntax error for kalyx 0.2.0, except for a
    call of a name that kosmo does not know, whose range is that of the first
    such name; and every line that kosmo holds back is a syntax error for
    kalyx, apart from one with a reserved name in the place of a variable,
    which kalyx reports first and as unsupported. The same holds for a
    condition and a binding that are read from their start symbols. In the
    lines of the last test below the invalid part is the first fault, and
    kalyx reports the error at that part, or, in three of them, at the whole
    call `sin(x, y)`, at the second point of `1.2.3` and at `2b` in
    `derivative(x, 2b, 1)`. In other lines that kosmo holds back it can report
    the error elsewhere: in `sin(x, y` at the end.
    Tests: `tests/typed_lines.rs`: `no_submitted_line_is_a_syntax_error`,
    `each_head_takes_the_arguments_that_kalyx_takes`,
    `a_head_stands_only_where_kalyx_takes_it`,
    `conditions_and_bindings_are_no_syntax_errors_from_their_start_symbols`,
    `a_call_of_an_unknown_name_is_a_syntax_error_at_the_name`,
    `a_line_that_is_held_back_is_a_syntax_error`,
    `an_invalid_part_is_where_kalyx_reports_the_error`.
14. The input of a request is converted from the start symbol of its operation
    and each operand from that of its role, and the first that is not complete
    is named by its operand. kalyx gets the operands unchanged and in their
    order, computes with them, takes every binding that kosmo submits as one,
    apart from that of a reserved name, which it reports as an invalid binding
    at the name, and reads the variable of an operation that kosmo says reads
    it, and of no other. A request without operands has the text of
    `convert_from` and an empty table. Tests:
    `request_lines::tests::the_input_is_read_from_the_start_symbol_of_its_operation`,
    `request_lines::tests::a_property_and_a_width_are_operands_that_are_read_as_values`,
    `request_lines::tests::each_line_is_converted_from_the_start_symbol_of_its_role`,
    `request_lines::tests::the_first_line_that_is_not_complete_is_named_by_its_operand`,
    `request_lines::tests::lines_without_operands_give_the_request_of_the_input`,
    `runner::tests::a_kalyx_request_has_the_operands_of_the_job_in_their_order`,
    `runner::tests::a_kalyx_request_carries_the_operation_text_and_versions_of_the_job`;
    `tests/job_requests.rs`: `an_operation_computes_with_its_operands`,
    `an_operation_reads_its_variable_where_kalyx_does`,
    `kalyx_reports_operands_that_do_not_fit_the_operation`;
    `tests/typed_lines.rs`:
    `a_submitted_binding_is_one_for_a_substitution_too`;
    `tests/error_spans.rs`: `a_reserved_name_is_not_bound_by_an_operand`.
15. An error in any operand maps back into the line of that operand: in the
    input, in the first and in the second operand, before the spaces at the end
    of a line and at its end. An error without a range maps to the whole line
    of its operand, and an operand or a span that the request does not have is
    refused. Tests: `tests/error_spans.rs`:
    `an_error_in_any_line_of_a_request_maps_back_into_that_line`,
    `an_error_in_a_condition_maps_back_past_the_brackets_that_it_needs`,
    `an_error_about_a_whole_operand_maps_to_its_line`;
    `request_lines::tests::a_span_maps_into_the_line_of_its_operand`,
    `request_lines::tests::a_span_of_the_input_is_one_of_the_text_that_its_operation_reads`,
    `request_lines::tests::a_place_outside_the_request_is_refused`,
    `request_lines::tests::an_error_line_is_read_against_the_line_of_its_operand`.
16. A request whose texts have exactly 65,536 bytes together is computed, and
    one with a byte more is a resource limit. Test: `tests/job_requests.rs`:
    `the_texts_of_a_request_have_the_limit_of_its_input_together`.
17. Each of the five kinds of output lines is read, and a line with a field
    more or fewer, of another kind, with a kind of value that is not in the
    table or with a byte that is not UTF-8 is an internal error. Of 10,000
    random lines and 10,000 damaged ones, none stops the reader, and each
    that reads as a result has the fields of its kind. Tests:
    `tests/output_lines.rs`:
    `a_line_of_each_kind_is_read_and_one_with_a_field_more_or_fewer_is_not`,
    `a_line_of_another_kind_or_not_utf8_is_an_internal_error`,
    `every_kind_of_value_is_read_by_its_name`,
    `random_and_damaged_lines_never_pass_for_a_result`.
18. A condition and assumptions are lines of their own, and only `-`, and
    `true` for a condition, are left out. Tests: `tests/output_lines.rs`:
    `a_condition_and_assumptions_are_lines_of_their_own`,
    `only_what_says_nothing_is_left_out`.
19. The five kinds of errors that kalyx 0.2.0 added have names, and an error
    in an operand or in a calculation inside the job says where it is. It is
    placed in a line only when the text that it is about is that of the line.
    Tests: `tests/output_lines.rs`:
    `the_kinds_of_errors_that_kalyx_added_have_names`,
    `an_error_inside_a_request_says_where_it_is`; in `kosmo-math-model`,
    `display::tests::an_error_in_the_line_of_an_operand_names_the_operand`.
20. The tables of [what a result shows](#what-a-result-shows) are those of
    the display model and of the message catalogs, row by row, and each test
    that they name exists. Tests: `tests/output_lines.rs`:
    `the_tables_of_the_documentation_are_what_the_reader_reads`;
    `framework/math-controls/tests/result_view.rs`:
    `the_table_of_explained_errors_is_that_of_the_catalogs`.
21. The text of a line with templates has the operations of the line, and so has
    the line that is read back from that text with templates: for 10,000 random
    complete formulas from a fixed seed, with divisions and powers both as
    templates and as characters, and at most seven bytes for each item. Each
    template of a function, alone, in a fraction, in an exponent and with a
    fraction in each slot, gives the text that kalyx 0.2.0 reads and evaluates,
    and that text gives the same templates again. Tests:
    `tests/template_lines.rs`:
    `random_formulas_keep_their_operations_in_the_converted_text`,
    `the_templates_of_the_functions_are_converted_and_read_back_the_same`.
22. The errors of kalyx 0.2.0 in a numerator, a denominator, an exponent, a base
    and each slot of a root, an absolute value and a piecewise value, and those
    about a whole template, map to the items that this page
    states, the text of the error counts the characters of the line, and a span
    of the text of a condition is mapped with that start symbol. Tests:
    `linear_text::tests::a_place_is_so_many_characters_of_the_text`,
    `display::tests::an_error_names_the_characters_of_a_line_with_templates` in
    `kosmo-math-model`; `tests/template_lines.rs`:
    `the_errors_of_kalyx_lead_into_the_slots`,
    `a_span_is_one_of_the_text_from_the_same_start_symbol`.
23. A value is read back with templates into a complete line with the operations
    of its text, in which no `/`, no `^` and no name of a function that has a
    template is left, or not at all, with the reason. Tests:
    `tests/template_lines.rs`: `a_value_is_read_back_with_templates`,
    `a_text_that_is_not_complete_is_not_reusable_with_templates`.

The random lines of `tests/random_lines.rs` start from a fixed seed: 1,000
complete lines written from the grammar, with numbers that start or end with a
point, spaces, calls and reserved names, and 1,000 incomplete lines made from
such lines by deleting, inserting or cutting off characters. The constant
`LINES` in that file sets the number of cases. The lines of
`tests/typed_lines.rs` have every function, operator, comparison and binding
too: 10,000 lines that are submitted, and 9,000 with one or two characters
changed, of which those with a number that starts or ends with a point are left
out: kosmo reads such a number and kalyx does not. When a check fails, the test
reports the seed of the line and how many random values it had drawn.
