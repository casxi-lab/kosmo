# One-line editing

The library `kosmo-math-model` in the `framework/` workspace holds a formula
while you edit it on one line: the characters you typed, the cursor, the
selection and the source version. It keeps incomplete input such as `1/□`.
Holes are derived from the line, never stored, and the result of a
computation never changes the line you are editing.

The library does not depend on kalyx. It reads a line with the grammar of kalyx
0.2.0 into an operation tree, which says which operation works on which
operands, what is missing and what cannot be read. This is the only parser of
formulas in kosmo. The kalyx adapter crate `kosmo-math-kalyx` turns a line into
the text that kalyx reads, as [formula conversion](formula-conversion.md)
describes; the display model of exact results is in this library, and that
crate fills it from kalyx's output lines. The math controls crate
`kosmo-math-controls` shows the line in its formula editing control and the
results in its result view, as [controls](../framework/controls.md) describes.
A line can also hold templates, such as fractions, superscripts and roots, and
[two-dimensional editing](two-dimensional-editing.md) describes what they add to
this page.
The design rules that the library follows are in the [editing
structure](../../architecture.md#editing-structure) and
[versions](../../architecture.md#versions) sections of the architecture.

## Using it

An `EditBuffer` is one line. Its operations edit at the cursor and return
`Result<(), Rejected>`; cursor and selection commands cannot fail. This is
the same example as the crate documentation, whose copy `cargo test` runs:

```rust
use kosmo_math_model::{Completeness, EditBuffer, HoleKind, Item, Rejected};

fn main() -> Result<(), Rejected> {
    // `2*` misses its second operand, at index 2.
    let mut line = EditBuffer::new();
    line.insert_text("2*")?;
    let holes = match line.completeness() {
        Completeness::Incomplete(holes) => holes,
        _ => Vec::new(),
    };
    assert_eq!(holes.len(), 1);
    assert_eq!(holes[0].kind, HoleKind::MissingOperand);
    assert_eq!(holes[0].position.index, 2);

    // Copying the line `x+1` into the hole adds brackets.
    let mut other = EditBuffer::new();
    other.insert_text("x+1")?;
    let snapshot = other.snapshot();
    line.insert_fragment(&snapshot, snapshot.line())?;
    let expected: Vec<Item> = "2*(x+1)".chars().map(Item::Char).collect();
    assert_eq!(line.items(), expected.as_slice());
    assert_eq!(line.completeness(), Completeness::Complete);

    // Two edits changed the content, so the source version is 2.
    assert_eq!(line.version().get(), 2);
    Ok(())
}
```

Run the library's tests from the repository root with:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-math-model
```

## The line

- A line is the root block of the editing structure, a sequence of items.
  `insert_char` and `insert_text` insert only characters. The other items are
  [templates](two-dimensional-editing.md#the-templates), and both `Item` and
  `TemplateKind` are `#[non_exhaustive]`.
- The character set has 77 characters: the digits, the ASCII letters, `_`,
  `.`, `,`, `+`, `-`, `*`, `/`, `^`, `=`, `<`, `>`, `!`, `(`, `)` and the
  space. Every character is one item and one byte. Spaces are kept as typed
  and only separate tokens.
- The root block has the identity `NodeId` 0 for the life of the buffer.
  Identities are handed out in increasing order and never reused; clearing
  the line keeps the root and does not reset the counter. Characters have no
  identity.
- A `Position` is a block and an index between its items, from 0 to the
  number of items. A `Fragment` is a block and a half-open item range. A
  `Selection` is an anchor and an active end in the same block, never equal;
  the cursor is the active end, and `Selection::fragment` gives the selected
  items in order.

## Editing operations

The table is about a line of characters. In a line with templates the cursor can
stand in a slot. Inserting and deleting then work in that slot, and the arrow
keys go from slot to slot; going to the start or the end, selecting all and
clearing are still about the whole line.
[Two-dimensional editing](two-dimensional-editing.md#typing) describes the
operations at a template,
[moving and selecting](two-dimensional-editing.md#moving-and-selecting) among
them.

| Operation | What it does |
| --- | --- |
| `insert_char(c)` | Inserts `c` at the cursor, replacing the selection, and puts the cursor after it |
| `insert_text(text)` | Inserts the whole text or nothing, replacing the selection |
| `delete_backward()` | Deletes the selection, or else the item before the cursor; at the start of the line without a selection it changes nothing |
| `delete_forward()` | Deletes the selection, or else the item after the cursor; at the end of the line without a selection it changes nothing |
| `move_left()`, `move_right()` | Move the cursor one item; with a selection, to its start or end instead, ending the selection |
| `move_to_start()`, `move_to_end()` | Move the cursor to the start or end of the line and end the selection |
| `move_to(position)` | Moves the cursor to a position of the line and ends the selection; without such a position nothing changes |
| `extend_left()`, `extend_right()` | Move the active end one item, starting a selection at the cursor when there is none; at the line's end in that direction nothing changes, and coming back to the anchor ends the selection |
| `move_to_next_hole(start)`, `move_to_previous_hole(start)` | Move the cursor to the nearest [hole](#holes) after or before it that the line has when it is read from `start`, and end the selection; without one nothing changes |
| `move_to_first_hole(start)` | Moves the cursor to the first hole that the line has when it is read from `start` and ends the selection; without one nothing changes |
| `select_all()` | Puts the anchor at the start of the line and the cursor at its end; an empty line has no selection |
| `clear()` | Empties the line and puts the cursor at its start |
| `insert_fragment(snapshot, fragment)` | Inserts a copy of a fragment of a snapshot, replacing the selection, in brackets where it needs them |
| `insert(insertion)` | Inserts what a list offers: a [template](two-dimensional-editing.md#typing), a function with its brackets around the selection, or a name in the place of the selection |

Every edit checks the character set and the limits before it changes
anything. A rejected edit returns the reason and changes nothing: not the
items, the cursor, the selection or the source version.

`insert` writes a function that has no template as its name with brackets and the
fewest arguments that it takes, such as `root(□, □)`. What is selected becomes the
first argument, and the cursor goes to the first argument without content, or to
the end of the first one when all have some. A selection whose brackets do not pair
is rejected, because it would end the call elsewhere; one with a comma of its own
fills more than one argument. A function with a template goes in as this template.
Where a name would run into a letter, a digit or `_` beside it, there is a space
between them, so `x` with `sin` behind it is no `xsin` but misses an operator. A
name in front of a left bracket is read as a call, as when it is typed.

`insert_fragment` puts the copy in brackets when the fragment is not a single
operand (a number, a name, a call or a bracketed expression) and a value is
missing where it goes, so that the copy stays one operand: the line `x+1`
inserted after `2*` gives `2*(x+1)`, and before `*2` gives `(x+1)*2`. A value
is missing between the tokens around a `MissingOperand` [hole](#holes) whose
[place](#what-can-stand-where) asks for a value. A copy that goes where no
value is missing, and a fragment without a token, are inserted as they are.
That a whole line, condition, binding or name is missing does not count: `x+1`
inserted as the first argument of `piecewise(, 1, 2)` gives
`piecewise(x+1, 1, 2)`, where a comparison can follow it. Nor does a hole of
another kind, such as the `MissingArgument` of `rootn(8)`.

A fragment with a comparison, an equals sign or a comma outside its brackets,
such as `x > 0` or `x, y`, is inserted as it is everywhere: brackets hold one
value, so they would only make it wrong. The operators beside it then bind as
if it had been typed there: `x+1 > 0` inserted after the `*` of
`piecewise(2*, 1, 2)` gives `piecewise(2*x+1 > 0, 1, 2)`, whose condition is
$2x + 1 > 0$.

A fragment whose brackets do not pair is put in brackets too, but the added
brackets can then pair with brackets of the copy or of the line, so the copy
need not stay one operand: `(1` inserted after `2*` gives the incomplete
`2*((1)`, and `x)*2` inserted after `(3-` gives `(3-(x)*2)`,
which is complete and means $3 - 2x$, while typing the same characters gives
`(3-x)*2`, which means $(3 - x) \cdot 2$. The fragment must come from the
snapshot it is used with, such as its `line()` or the range of an error about
it: only a range outside the snapshot is detected, and such a fragment is
rejected.

## Reading a line

`parse` reads the items of a line from a start symbol and gives its operation
tree. The start symbol says what the whole line should be: a value for
`Start::Input`, a condition for `Start::Condition`, a binding such as `x = 2`
for `Start::Binding`, and a set of real numbers, a number field or an element
of one for `Start::RealSet`, `Start::NumberField` and `Start::FieldElement`. The
line that you edit is read from `Start::Input`, which is what
`EditBuffer::completeness()` and `Snapshot::completeness()` report.

### Tokens

A line is split from the left, and a token is always as long as it can be:

- a **number** is a run of digits and points. It forms a number when it has at
  most one point and at least one digit, as `1`, `.5` and `1.` do; any other
  run, such as `1.2.3` or `.`, is one token that forms no number;
- a **name** is an ASCII letter or `_`, followed by ASCII letters, digits and
  `_`. A number ends where a letter or `_` starts, so `2x` is the number `2` and
  the name `x`;
- an **operator** is `+`, `-`, `*`, `/` or `^`;
- a **comparison** is `==`, `!=`, `<`, `<=`, `>` or `>=`, without a space in it:
  `< =` is a comparison and an equals sign;
- the **equals sign** `=`, the **comma**, the **left bracket** and the **right
  bracket** are tokens of their own;
- a `!` without a `=` directly after it is an **unreadable** character. Apart
  from being an invalid part itself, it is read like a space, except that a name
  before it is not the head of a call.

Spaces only separate tokens and belong to none. `Snapshot::tokens()` gives the
tokens of any line in reading order, each with its kind and its items.

A name whose next token is a left bracket is the head of a **call**, with or
without spaces between the two. A name that is not a head is a **bare name**, as
is the `f` of `f!(x)`.

### What can stand where

Each part of a line is read as one of these forms. The start symbol gives the
form of the whole line, and the head of a call the form of each argument.

```text
value     = term , { ( "+" | "-" ) , term } ;
term      = unary , { ( "*" | "/" ) , unary } ;
unary     = "-" , unary | power ;
power     = primary , [ "^" , unary ] ;
primary   = number | bare name | "(" , value , ")"
          | call of a head that is no condition head ;
condition = value , comparison , value | "true" | "false" | call of a condition head
          | call of a name that is not in the table ;
binding   = bare name , "=" , value ;
call      = head , "(" , [ argument , { "," , argument } ] , ")" ;
```

| Head | Arguments |
| --- | --- |
| `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `exp`, `log`, `sqrt`, `abs` | A value |
| `rootn`, `root`, `croot` | Two values |
| `piecewise` | A condition and two values |
| `derivative` | A value, a bare name and a value |
| `substitute` | A value, then one or more bindings |
| Any name that is not in this table, such as `f` | One or more values; in a value, or as a whole condition |
| `not` | A condition; a condition head |
| `and`, `or` | Two or more conditions; condition heads |
| `defined`, `is_complex`, `is_real`, `is_integer`, `is_positive`, `is_negative`, `is_nonnegative`, `is_nonpositive`, `is_zero`, `is_nonzero` | A value; condition heads |

- The table is that of kalyx 0.2.0, the version that kosmo locks. kalyx gives
  no list of its functions, so a test holds the version for which the table was
  checked, and fails when another version is locked.
- Brackets that are not those of a call hold a value, never a condition. The
  left side of a comparison is a value, so it can start with a call such as
  `sin(x)`.
- `true` or `false` as the first token of a condition is the whole condition,
  so `true > 0` is none. Everywhere else, and always with a left bracket after
  them, the two are ordinary names.
- kosmo does not judge a head that is not in the table. `f(x)`, `f(x, y)` and
  `pi(x)` are complete values, and `is_even(x)` is a complete condition;
  [kalyx reports](formula-conversion.md#linear-text) the names that it does not
  know.
- The three results that have a grammar of their own are read from their start
  symbols. `Start::RealSet` takes one call of `reals`, without arguments, of
  `union`, with any number of intervals, or of an interval: `Icc`, `Ico`, `Ioc`
  and `Ioo` have two values, and `Ici`, `Iic`, `Ioi` and `Iio` one.
  `Start::NumberField` takes one call of `field` with two values, and
  `Start::FieldElement` one call of `field_element` with a call of `field` and
  a value. In a value or a condition these are names that are not in the table.

### Completeness

A line is exactly one of three. An invalid part outweighs every hole.

| Completeness | When | Examples |
| --- | --- | --- |
| `Complete` | The line has the form that the start symbol asks for | `1+2*3`, `-2^2`, `2^-2`, `--2`, `.5`, `1.`, `f (x)`, `pi`, `rootn(8, 3)`, `piecewise(x > 0, x, -x)` |
| `Incomplete` | It has holes and no invalid part | `1/`, `2x`, `(1+2`, `+1`, `1++2`, `f()`, `rootn(8)`, `piecewise(x >` |
| `Invalid` | It has an invalid part | `1.2.3`, `1)`, `sin(x, y)`, `x > 0`, `1 < x < 2` in a condition |

An unfinished line is not invalid for being unfinished: every beginning of a
complete input, condition or binding is complete or incomplete. The exceptions
are a token of which only the first character is there: a `.` before its digit,
a `!` before its `=`, and the first `=` of `==`.

`.5` and `1.` are complete. kalyx 0.2.0 does not read them, so
[formula conversion](formula-conversion.md) writes them as `0.5` and `1`. It has
no juxtaposition and no unary plus, so `2x` and `+1` miss something.

### Holes

`Incomplete` has the holes of the line in reading order. A hole stands at the
start of the token at which it is noticed, or at the end of the line when no
token follows.

| Hole | Meaning | Examples, with the hole's index |
| --- | --- | --- |
| `EmptyLine` | The line has no token | the empty line (0); a line of three spaces (3) |
| `MissingOperand` | An operand is missing before an operator, a comparison, an equals sign, a comma, a right bracket or the end. A whole argument that is empty is one missing operand, whatever its form | `1/` (2); `+` (0 and 1); `x^` (2); `-` (1); `1+-` (3); `()` (1); `f(,x)` (2) |
| `MissingOperator` | An operand follows an operand. The two are read as if `*` stood between them | `2x` (1); `2(x+1)` (1); `(x)(y)` (3) |
| `MissingRelation` | At the end of a condition that is only a value, the comparison and its right side are missing; at the end of a binding that is only a name, the `=` and the value | `piecewise(x, 1, 2)` (11); `substitute(x, y)` (15) |
| `MissingArgument` | At the end of a call, one hole for each argument that its head still needs | `rootn(8)` (7); `derivative(x)` (12 and 12) |
| `MissingRightBracket` | A left bracket is not closed; one hole for each, at the end of the line | `(` (1, after its missing operand); `(1+2` (4); `((1)` (4) |

At the end of the line the open brackets are closed from the inside out: each
first has the holes that its right bracket would show, and then its
`MissingRightBracket`; the holes of the line itself come last. As sets, `reals()`
and `union()` have no argument and no hole; the brackets of every other call hold
at least one argument.

Filling each hole with what its place asks for, such as an operand, a whole
condition in the place of a condition, a comparison with its right side, or a
comma with an argument, gives a complete line, unless a binding then repeats a
name.

### Invalid parts

`Invalid` has the invalid part that starts first in the line. When two rows of
this table fit the same token, the row that stands first counts.

| Invalid part | Its items | Examples, with the items |
| --- | --- | --- |
| `MalformedNumber` | A run of digits and points that forms no number | `1.2.3` (0..5); `.` (0..1) |
| `SurplusRightBracket` | A right bracket when no bracket is open | `1)` (1..2); `)(` (0..1) |
| `SurplusComma` | A comma whose innermost open bracket is not that of a call, or after the last argument that the head takes | `1,2` (1..2); `(1,2)` (2..3); `sin(x, y)` (5..6) |
| `MisplacedCondition` | A comparison where no condition is read, or a second one in a condition; the name of a condition head in a value, with its left bracket after it; and the first token that goes on after `true`, `false` or the call of a condition head as a condition, which nothing can follow | `x > 0` (2..3); `(x > 0)` (3..4); `1 + not(x > 0)` (4..7); in a condition `1 < x < 2` (6..7), `true + 1` (5..6) and `true = 1` (5..6) |
| `MisplacedEquals` | An equals sign outside a binding, a second one in a binding, or one after something other than a bare name; where only the name is missing, that is a hole | `x = 1` (2..3); `f(x = 1)` (4..5) |
| `NotAName` | Where a bare name must stand, and in a binding up to its equals sign or its end: the first token that does not belong to one bare name. After a head that is the left bracket | `derivative(x, 2, 1)` (14..15); `derivative(x, f(x), 1)` (15..16); `substitute(x, x+1 = 2)` (15..16) |
| `RepeatedName` | The name of a binding that an earlier binding of the same call has. Only names with their equals sign count, in both places, since a name can go on until then | `substitute(x, x = 1, x = 2)` (21..22) |
| `UnreadableCharacter` | An unreadable character, whatever its place asks for; no other row fits it | `!x` (0..1); `derivative(x, !y, 1)` (14..15) |
| `UnexpectedToken` | In a set, a field or an element of one, a token that the form does not allow, such as the argument in `reals(1)` | from `Start::RealSet` `x` (0..1) |

## The operation tree

An `OperationTree` has a node for each operation and each operand, and for each
operand, argument, operator and comparison that is missing. A missing right
bracket has none: the `brackets(node)` of its left one then have no right one.
Nor have the missing name and the missing equals sign of a binding: the node
of the binding then has no `name(node)` or no `sign(node)`. `root()` is the
node of the whole line; `kind(node)` says what a node is, `children(node)`
gives its operands in the order of the arguments, and `name(node)` the name of
a name, a call or a binding. `origin(node)` gives its items, and `sign(node)`,
`brackets(node)` and `commas(node)` those of its parts. `holes()` and
`completeness()` are the ones above.

| Node | Children | Example |
| --- | --- | --- |
| `Number`, `Name` | None | `2`, `x`, `pi`, `true` |
| `Call` | All its arguments, also those that the head does not take | `rootn(8, 3)`, `and(x > 0, y > 0)` |
| `Negate` | Its operand | `-x` |
| `Binary` | The left and the right operand | `x+1`, `x^2` |
| `Relation` | The left and the right side | `x > 0`; `1 < x < 2` is a comparison with a comparison on its left |
| `Binding` | The value; the name is that of the node, and there is none when it is missing | `x = 2` |
| `Group` | What the brackets hold | `(x+1)` |
| `Template` | What its slots hold, a superscript after its base | [Reading a formula](two-dimensional-editing.md#reading-a-formula) |
| `Missing` | None for an operand or an argument; two when what stands between them is missing | the operand after `1/`; `2x` |
| `Invalid` | None | `1.2.3` |

- The items of a node run from the first of its parts to the last. A node
  without a right bracket ends with its last part, and a missing operand covers
  no item and stands at its hole. So a node neither starts nor ends with a
  space, unless a missing part stands there.
- The tree of an empty line is one `Missing` node.
- Every item other than a space belongs to exactly one number, name, sign,
  bracket, comma or invalid part.
- A run that forms no number is an `Invalid` node in the place of the number.
  Any other character that cannot be read is an `Invalid` node outside the tree
  of its neighbours, and `unread()` gives them in reading order. The content
  around it is read on: an unreadable character is passed over, a surplus right
  bracket only ends the operand before it, and the content before and after a
  comma outside a call or a misplaced equals sign are the two children of a
  `Missing` node. In a binding that is the content after its equals sign, so
  `x = 1, 2` is a binding of `x` whose value misses something.
- The parser does not recurse. The tree of a line can be as deep as the line is
  long, for example that of a long sum, so a walk over it must not recurse
  either.

## Snapshots and results

`snapshot()` takes an immutable copy of the line's items and identities with
its source version. It does not borrow the buffer, which goes on changing,
and it keeps what it held. A computation receives a snapshot, never the
buffer, so a value, an error about a fragment of the snapshot or a
cancellation leaves the buffer as it was when the line was submitted.

## Source version

`version()` is the buffer's `SourceVersion`, from the module
`kosmo_math_model::version`. It starts at 0. Every accepted edit that changes
the items, including clearing and fragment insertion, increases it by exactly
1. Cursor and selection commands, rejected edits, edits that leave the items
as they were (such as deleting at the start of the line or replacing a
selection with the same characters), snapshots and results do not change it.
An edit that would increase it past `u64::MAX` is rejected. A snapshot keeps
the version it was taken at. The same edits on a new buffer always give the
same items, identities and versions.

## Undo state and restoration

`EditState` captures the editable state of one line — its content, its cursor
and an optional selection — without the source version or the structure's
identity counter. `EditState::new` takes characters and checks that the cursor
and anchor lie within them and that the anchor differs from the cursor.

`EditBuffer::state()` snapshots the current `EditState`, and
`EditBuffer::restore(&state)` restores a saved state atomically:

- It validates `MAX_ITEMS`, the character set, `MAX_PARSE_DEPTH` and
  `SourceVersion::next()` before mutating anything; a rejected restore returns
  its `Rejected` reason and leaves the buffer unchanged.
- When the content of the state differs from the buffer's, `SourceVersion` increases
  by exactly 1 and the method returns `Ok(true)`; restoring the same content
  updates only cursor and selection and keeps the source version unchanged
  (`Ok(false)`).
- `NodeId::ROOT` and the structure's monotonic identity counter are never reset
  or reused.

`EditState::bytes` is what a state counts toward the byte limit of an undo
history, and `EditState::only_types_to` says whether typing or deleting a
character did no more than that, so that the edit may share an undo step.
[Two-dimensional editing](two-dimensional-editing.md#undo) describes both.

Local undo/redo grouping and stack management live in `kosmo_ui::UndoStack`, as
[framework runtime](../framework/runtime.md#local-undo) describes.

## Limits

| Limit | Value | An edit past it |
| --- | --- | --- |
| `MAX_ITEMS`, the items of a line | 4,096 | is rejected with `TooManyItems`; brackets added around a fragment count |
| `MAX_INSERT_BYTES`, the bytes of one inserted text or fragment | 4,096 | is rejected with `InsertTooLong`, before its characters are checked |
| `MAX_PARSE_DEPTH`, the parse depth of a line | 64 | is rejected with `TooDeep`, also when it is a deletion |

- The parse depth is the deepest nesting of brackets and unary minus signs:
  each bracket pair and each unary minus adds a level for what it encloses,
  so `((1))` and `--1` have the depth 2. Exponents and chains of binary
  operators add none. A deletion can deepen a line: deleting the `1` of
  `1-` followed by 64 minus signs would make a chain of 65 unary minus signs.
- The items in the slots of templates count too, and each slot adds a level, as
  the [limits of two-dimensional
  editing](two-dimensional-editing.md#limits) state.
- A line within these limits is within kalyx's default limits on input bytes
  and syntax nodes. kalyx also counts exponents and operator chains in its
  depth, so a tall tower of exponents, or brackets nested deeply inside sums
  and products, can still be rejected by kalyx as a resource limit and is
  shown as an error.

## Requirements

The tests are in `framework/math-model`: the unit tests in the
`tests` modules under `src/` (named here with their module, such as
`parse::tests::…`) and the integration tests in `tests/` (named with their
file).

1. The characters of a line are all in the character set; any other character is
   rejected, alone or in a text. Tests:
   `buffer::tests::the_character_set_has_77_characters`;
   `tests/limits.rs`: `a_semicolon_is_rejected`; `tests/operations.rs`:
   `insert_char_rejects_a_semicolon`,
   `insert_text_rejects_text_with_a_semicolon_as_a_whole`.
2. The root takes the first identity and keeps it; clearing keeps the root
   and the identity counter. Tests:
   `structure::tests::the_root_takes_the_first_identity`,
   `buffer::tests::clearing_keeps_the_root_and_the_identity_counter`;
   `tests/operations.rs`: `clear_empties_the_line`.
3. Each editing operation does what the table above states, also at the
   start and the end of the line and with a selection. The tests of the moves to
   a hole are those of requirement 15 of
   [two-dimensional editing](two-dimensional-editing.md#requirements). The others
   are in `tests/operations.rs`, three or more for each operation:
   - `insert_char`: `insert_char_adds_a_digit_after_plus`,
     `insert_char_rejects_a_semicolon`,
     `insert_char_at_line_start_adds_a_unary_minus`,
     `insert_char_replaces_the_selection`;
   - `insert_text`: `insert_text_into_an_empty_line`,
     `insert_text_rejects_text_with_a_semicolon_as_a_whole`,
     `insert_text_at_line_end_completes_a_product`;
   - `delete_backward`: `delete_backward_removes_the_item_before_the_cursor`,
     `delete_backward_at_line_start_changes_nothing`,
     `delete_backward_at_line_end`, `delete_backward_removes_the_selection`;
   - `delete_forward`: `delete_forward_removes_the_item_after_the_cursor`,
     `delete_forward_at_line_end_changes_nothing`,
     `delete_forward_at_line_start`, `delete_forward_removes_the_selection`;
   - `move_left`: `move_left_steps_over_one_item`,
     `move_left_stops_at_line_start`, `move_left_from_line_end`,
     `move_left_goes_to_the_start_of_the_selection`;
   - `move_right`: `move_right_steps_over_one_item`,
     `move_right_stops_at_line_end`, `move_right_from_line_start`,
     `move_right_goes_to_the_end_of_the_selection`;
   - `move_to_start`: `move_to_start_from_the_middle`,
     `move_to_start_at_line_start_changes_nothing`,
     `move_to_start_from_line_end`;
   - `move_to_end`: `move_to_end_from_the_middle`,
     `move_to_end_at_line_end_changes_nothing`,
     `move_to_end_from_line_start`;
   - `extend_left`: `extend_left_selects_the_item_before_the_cursor`,
     `extend_left_at_line_start_selects_nothing`,
     `extend_left_from_line_end_to_line_start`,
     `extending_back_to_the_anchor_ends_the_selection`;
   - `extend_right`: `extend_right_selects_the_item_after_the_cursor`,
     `extend_right_at_line_end_selects_nothing`,
     `extend_right_from_line_start_to_line_end`;
   - `select_all`: `select_all_selects_the_whole_line`,
     `select_all_on_an_empty_line_selects_nothing`,
     `select_all_with_the_cursor_at_line_end`;
   - `clear`: `clear_empties_the_line`,
     `clear_on_an_empty_line_changes_nothing`,
     `clear_with_the_cursor_at_line_start`;
   - `insert_fragment`: `insert_fragment_brackets_a_sum_after_times`,
     `insert_fragment_past_the_item_limit_is_rejected`,
     `insert_fragment_at_line_start_brackets_a_sum`.
4. In a line of characters the cursor lies in the root between 0 and the number
   of items after every operation, and a selection has its anchor in the root,
   distinct from the cursor; a selection normalizes to a fragment. Tests:
   `structure::tests::a_selection_normalizes_to_a_fragment`;
   `tests/random_sequences.rs`: `random_edit_sequences_keep_the_invariants`.
5. A rejected edit changes nothing: not the items, the cursor, the selection
   or the source version. Tests: `tests/limits.rs`:
   `inserting_into_a_full_line_is_rejected`, `a_semicolon_is_rejected`;
   `tests/operations.rs`: `insert_fragment_outside_the_snapshot_is_rejected`;
   `tests/random_sequences.rs`: `random_edit_sequences_keep_the_invariants`.
6. Tokens follow the rules above: a number ends where a letter or `_` starts,
   has at most one point and a digit, a comparison takes the `=` directly
   after it, and spaces only separate. A snapshot
   gives its tokens in reading order with their kinds and items, also for
   incomplete and invalid lines, and keeps them while the buffer changes.
   Tests:
   `parse::tests::a_number_ends_where_a_letter_or_underscore_starts`,
   `parse::tests::a_number_has_at_most_one_point_and_a_digit`,
   `parse::tests::spaces_only_separate_tokens`,
   `parse::tests::a_comparison_takes_the_equals_sign_after_it`;
   `tests/tokens.rs`: `a_snapshot_gives_the_tokens_of_its_line`,
   `a_comparison_is_one_token_of_one_or_two_characters`,
   `spaces_belong_to_no_token`,
   `incomplete_and_invalid_lines_have_tokens_too`,
   `the_tokens_of_a_snapshot_stay_with_it`.
7. Incomplete input stays representable, with the holes of the table above
   at the places it states. Tests: `tests/incomplete_inputs.rs`:
   `one_over_a_hole`, `a_hole_plus_a_hole`, `x_to_the_power_of_a_hole`,
   `a_left_bracket_before_a_hole`,
   `an_unclosed_bracket_after_deleting_the_right_one`,
   `an_empty_line_after_deleting_its_only_item`,
   `a_number_before_a_name_misses_an_operator`,
   `a_number_before_a_bracket_misses_an_operator`,
   `a_unary_minus_before_a_hole`, `one_plus_a_unary_minus_before_a_hole`,
   `a_left_bracket_typed_before_a_closed_pair`,
   `a_call_after_deleting_its_last_argument`,
   `a_name_and_a_left_bracket_before_a_hole`, `a_condition_while_it_is_typed`;
   `parse::tests::the_holes_of_the_documented_shapes`,
   `parse::tests::a_hole_sits_at_the_token_after_it_or_at_the_line_end`,
   `parse::tests::a_line_of_spaces_is_an_empty_line`,
   `parse::tests::juxtaposition_is_a_missing_operator`,
   `parse::tests::unary_plus_and_repeated_operators_miss_an_operand`,
   `parse::tests::a_call_that_lacks_arguments_has_a_hole_for_each`,
   `parse::tests::a_condition_without_a_comparison_misses_it`,
   `parse::tests::a_call_of_an_unknown_name_can_be_a_condition`.
8. Every line is exactly one of complete, incomplete and invalid, as the
   grammar reads it; an invalid part outweighs holes, and the first one is
   reported. Tests: `tests/bounded_lines.rs`:
   `every_short_line_is_classified_as_the_grammar_reads_it` (every line of up
   to 5 characters over an alphabet of 10, against a recursive-descent
   reading of the grammar written in the test),
   `every_short_line_with_commas_and_equals_signs_reads_as_the_rules_say` (the
   111,110 lines of 1 to 5 of the characters `x 2 + - / ^ ( ) , =`, as an input
   and as a binding, against a second reader that was written from this page
   alone, with all their holes and the first invalid part),
   `every_short_sequence_of_parts_reads_as_the_rules_say_in_every_place` (the
   same for every sequence of up to three of 22 parts, such as `!`, `true` and
   the heads of calls, from each start symbol and inside six calls);
   `parse::tests::calls_and_reserved_names_are_complete_operands`,
   `parse::tests::the_forms_of_the_grammar_are_complete`,
   `parse::tests::malformed_numbers_and_surplus_brackets_are_invalid`,
   `parse::tests::a_surplus_argument_is_invalid_at_its_comma`,
   `parse::tests::a_condition_stands_only_where_one_is_read`,
   `parse::tests::the_start_symbol_decides_whether_a_condition_can_stand`,
   `parse::tests::a_binding_is_a_name_an_equals_sign_and_a_value`,
   `parse::tests::a_name_is_bound_once_in_a_call`,
   `parse::tests::the_variable_of_a_derivative_is_a_bare_name`,
   `parse::tests::the_results_with_a_grammar_of_their_own_have_a_start_symbol`,
   `parse::tests::a_character_that_no_formula_holds_is_invalid`,
   `parse::tests::a_token_that_is_wrong_in_two_ways_has_the_kind_that_comes_first`,
   `parse::tests::an_invalid_part_outweighs_holes_and_the_first_one_is_reported`.
   A beginning of a complete line is not invalid, apart from the first
   character of a token of two. Test: `tests/operation_trees.rs`:
   `every_beginning_of_a_complete_line_can_be_finished`.
9. Filling each hole of an incomplete line with what it misses gives a
   complete line. Tests: `tests/bounded_lines.rs` and
   `tests/operation_trees.rs`, both `filling_every_hole_completes_the_line`.
10. A fragment is inserted in brackets exactly when it is not a single
    operand, a value is missing where it goes, and it has no comparison,
    equals sign or comma outside its own brackets. Tests:
    `tests/operations.rs`: `insert_fragment_brackets_a_sum_after_times`,
    `insert_fragment_at_line_start_brackets_a_sum`,
    `insert_fragment_keeps_a_single_operand_as_it_is`,
    `insert_fragment_keeps_what_no_brackets_can_hold_as_it_is`,
    `insert_fragment_needs_no_brackets_where_no_operand_is_missing`,
    `insert_fragment_replaces_the_selection_and_brackets_where_it_was`,
    `insert_fragment_copies_part_of_the_line_itself`,
    `insert_fragment_brackets_a_fragment_whose_brackets_do_not_pair`;
    `parse::tests::single_operands_need_no_brackets`,
    `parse::tests::single_operands_may_hold_arguments_and_conditions`,
    `parse::tests::a_whole_condition_or_binding_needs_no_brackets`,
    `parse::tests::an_operand_is_needed_between_the_tokens_around_a_missing_one`.
11. A snapshot does not borrow the buffer and keeps what it held; a value, an
    error about a fragment of the snapshot or a cancellation leaves the
    buffer equal, field by field, to a copy taken before the submission.
    Tests: `tests/results.rs`: `a_value_leaves_the_buffer_as_it_was`,
    `an_error_about_a_fragment_leaves_the_buffer_as_it_was`,
    `a_cancellation_leaves_the_buffer_as_it_was`,
    `a_snapshot_keeps_its_content_while_the_buffer_changes`.
12. The source version starts at 0 and increases by exactly 1 for each
    accepted edit that changes the items; nothing else changes it; an edit
    past the maximum is rejected; the same edits give the same items,
    identities and versions. Tests: `tests/versions.rs`:
    `content_edits_increase_the_version_by_one`,
    `cursor_and_selection_commands_keep_the_version`,
    `rejected_edits_keep_the_version`,
    `edits_that_change_no_content_keep_the_version`,
    `the_same_edits_twice_give_the_same_structure_identities_and_versions`;
    `version::tests::starts_at_zero_and_steps_by_one`,
    `version::tests::has_no_version_after_the_maximum`,
    `buffer::tests::an_edit_past_the_maximum_version_is_rejected`;
    `tests/random_sequences.rs`: `random_edit_sequences_keep_the_invariants`.
13. An edit past the item limit or the byte limit of one insertion is
    rejected. Tests: `tests/limits.rs`:
    `inserting_into_a_full_line_is_rejected`; `tests/operations.rs`:
    `insert_fragment_past_the_item_limit_is_rejected`;
    `buffer::tests::text_of_the_byte_limit_is_accepted_and_longer_text_is_rejected`,
    `buffer::tests::text_that_would_overfill_the_line_is_rejected_whole`,
    `buffer::tests::replacing_a_selection_counts_the_items_that_remain`,
    `buffer::tests::a_fragment_of_the_byte_limit_is_accepted`,
    `buffer::tests::a_fragment_longer_than_the_byte_limit_is_rejected`,
    `buffer::tests::added_brackets_count_toward_the_item_limit`.
14. An edit past the parse depth limit is rejected, deletions included;
    exponents and operator chains add no depth. Tests:
    `buffer::tests::brackets_nest_up_to_the_depth_limit`,
    `buffer::tests::unary_minus_signs_nest_up_to_the_depth_limit`,
    `buffer::tests::exponent_towers_and_long_sums_are_within_the_depth_limit`,
    `buffer::tests::a_deletion_that_would_deepen_the_line_past_the_limit_is_rejected`;
    `parse::tests::the_parse_depth_counts_brackets_and_unary_minus_signs`,
    `parse::tests::exponents_and_operator_chains_add_no_depth`,
    `parse::tests::surplus_brackets_do_not_lower_the_depth_below_zero`.
15. `EditBuffer::state()` and `EditBuffer::restore()` capture and restore
    items, cursor and selection atomically, advance `SourceVersion` by
    exactly 1 whenever content changes (and reject past `u64::MAX` without
    mutating the buffer), preserve `NodeId::ROOT` and monotonic structure
    identities, and enforce all item, character-set and parse-depth bounds.
    Tests:
    `buffer::tests::restoring_an_edit_state_recovers_content_cursor_and_selection_and_advances_version`,
    `buffer::tests::restoring_keeps_root_identity_and_monotonic_identity_counter`,
    `buffer::tests::restoring_at_maximum_version_is_rejected_without_change`,
    `buffer::tests::edit_state_new_and_restore_enforce_limits_and_invariants`;
    see also the one-line undo/redo sequence, grouping and depth tests in
    `framework/ui/tests/undo_sequences.rs` documented under
    [framework runtime](../framework/runtime.md#requirements).
16. Every line has an operation tree as described above, from every start
    symbol: the nodes, their children in the order of the arguments, and their
    items, of which each other than a space belongs to exactly one part. Tests:
    `tests/operation_trees.rs`: `every_line_of_the_table_reads_as_it_says`
    (138 lines written by hand, with a complete one for each function,
    constant, comparison and start symbol and one that is not complete for
    each start symbol, which `the_table_covers_the_grammar` checks),
    `every_item_belongs_to_one_part_of_the_tree` (those lines and 137,561
    sequences of up to four parts);
    `tree::tests::a_call_has_its_name_and_the_range_of_each_argument`,
    `tree::tests::an_operation_has_its_sign_and_the_ranges_of_its_operands`,
    `tree::tests::a_binding_has_a_name_a_sign_and_its_value`,
    `tree::tests::an_open_bracket_says_so_and_ends_with_its_last_part`,
    `tree::tests::a_missing_operand_covers_no_item_and_stands_at_its_hole`,
    `tree::tests::a_character_that_cannot_be_read_stays_out_of_the_tree`,
    `tree::tests::a_call_without_arguments_has_no_children`,
    `tree::tests::a_node_of_another_tree_is_answered_for_without_a_panic`,
    `parse::tests::a_line_of_many_open_brackets_is_read_without_recursion`.
17. `insert` puts each of the 16 heads of a value in with the fewest arguments
    that it takes, or as its template, in one edit that undoing takes back. What
    is selected becomes the first argument, and the cursor goes to the first one
    without content; a selection whose brackets do not pair is rejected. A name
    never runs into what stands beside it. An insertion past the item limit or the
    depth limit is rejected. Tests:
    `buffer::insertion::tests::each_function_goes_in_with_its_arguments_empty`,
    `buffer::insertion::tests::what_is_selected_becomes_the_first_argument`,
    `buffer::insertion::tests::a_selection_whose_brackets_do_not_pair_is_no_argument`,
    `buffer::insertion::tests::a_name_does_not_run_into_what_stands_beside_it`,
    `buffer::insertion::tests::a_name_takes_the_place_of_the_selection`,
    `buffer::insertion::tests::a_template_goes_in_as_its_own_method_puts_it`,
    `buffer::insertion::tests::an_insertion_beyond_a_limit_changes_nothing`.

The random sequences start from a fixed seed: 1,000 sequences of up to 64
operations drawn from all the operations above, with random characters,
texts, fragments and snapshots, including characters outside the set and
inputs that reach every limit. The constants `SEQUENCES`, `MAX_STEPS` in
`tests/random_sequences.rs`, `MAX_LENGTH` and `MAX_PARTS` in
`tests/bounded_lines.rs` and `MAX_PARTS` in `tests/operation_trees.rs` set the
number of cases. When a check fails, the test reports the seed of the
sequence and how many random values it had drawn.
