# Architecture

This page states the design rules of kosmo's first release for the editing
structure of formulas, versions, formula conversion with kalyx, the host job
layer, the keyboard event record, the source layout, the platform boundary, the
framework, rendering, text and determinism, and the display stack. It also
names the two frontends of the first release and lists every component with its
verification level. The rules for two-dimensional formulas and their
typesetting, for approximate values and for the variables and functions of a
page were added after that release, before their code.

The rules are fixed before the code that follows them. Today the product code
spans all three workspaces: `display/` holds the shared types `kosmo-types`,
the provisional display protocol `kosmo-proto` and its conformance suite
`kosmo-proto-conformance`, the six pure cores `kosmo-scene` (view tree),
`kosmo-focus` (focus routing and reserved stop-key handling),
`kosmo-surface` (surface and buffer lifecycle), `kosmo-clipboard` (clipboard
mediation), `kosmo-indicator` (trusted indicator) and `kosmo-capture`
(screenshot authorization), software compositing
`kosmo-compositor`, the window policy module `kosmo-wm`, the display server
assembly `kosmo-server`, its headless backend `kosmo-server-headless` and its
nested host window backend `kosmo-server-host`; `framework/` holds the
editing structure, versions and exact-display model `kosmo-math-model`, math
typesetting `kosmo-math-layout`, the versioned job layer `kosmo-jobs`, formula
conversion and the kalyx runner `kosmo-math-kalyx`, the Scratchpad
`kosmo-scratchpad`, display lists, rasterization and deterministic math
wrappers `kosmo-render`, bundled fonts and text shaping `kosmo-text`, the
platform interface `kosmo-platform`, the exported display client library
`kosmo-client`, the framework core `kosmo-ui` (control tree, event loop rounds,
layout, design tokens, accessibility tree and shell), the headless backend
`kosmo-backend-headless`, the display server backend `kosmo-backend-display`,
the basic controls `kosmo-controls`, the math controls `kosmo-math-controls`,
the test support `kosmo-testkit` and the SDK facade `kosmo-sdk`; and `desktop/`
holds the graphical shell `kosmo-shell`, the one-line calculator `kosmo-calc`
and the `kosmo` program with its line-mode terminal. [Components](#components)
shows the verification level of every delivered component, and everything else
described here is planned. Crate names (`kosmo-jobs`, `kosmo-math-model` and
the others) and the names of types, traits and constants (`NodeId`,
`JobRunner`, `MAX_LIVE_JOBS` and the others) are provisional. Changing a rule
is a design change, not an implementation choice.

kalyx here means kalyx 0.2.0 from crates.io, the version that kosmo locks.
Function calls with a value and operands are part of it. Approximations,
sessions and value encodings need a later version of kalyx; the rules for them
are checked against that version when kosmo locks it, before the code that uses
them. The job-layer thread is the thread that holds the job layer and calls its
API. The layout table is `layout.toml` at the repository root, which lists the
workspaces, their layers and every crate that exists (see [Source
layout](#source-layout)); its platform boundary column registers the platform
categories of the crates at the [platform boundary](#platform-boundary).
[Scope](scope.md) describes what kosmo will provide.

## Editing structure

The editing structure is the form of a formula while you edit it. It is kept
apart from kalyx's expressions: it holds incomplete input such as `1/□` and
contains no kalyx type.

### Blocks, items and templates

- The structure is a tree in which blocks and templates alternate. A block is
  a sequence of items; an item is a character or a template. A template has a
  fixed number of slots for its kind, and each slot is a block. The root is a
  block.
- One-line input is a root block of characters only. Two-dimensional editing
  adds templates as items and, for each template, the list of its slot blocks.
  The types of positions, fragments and selections do not change.
- Items are stored per character. The character set is fixed when the
  structure is implemented; it is a subset of ASCII that includes the space,
  listed in [one-line editing](features/math/one-line-editing.md#the-line).
- Whitespace is stored as characters and is only a separator when tokenizing,
  as in kalyx's lexer. Frontends never remove it.
- Token boundaries are not stored; kosmo's tokenizer derives them. A name
  starts with a letter or `_`, followed by letters, digits and `_`. A number is
  a run of digits and dots; a digit followed directly by a letter ends the
  number at the letter, so `2x` is a juxtaposition. kosmo never sends `2x` to
  kalyx, which does not read it as `2*x`. If name splitting later differs
  between frontends, an explicit name-separator item is added; the item enum is
  `#[non_exhaustive]` and only grows.
- Brackets are characters and pair only within one block. Precedence comes from
  [one parser](#one-parser), written to the grammar of the locked kalyx
  version. It gives an operation tree, which everything that needs the
  structure of a formula reads.
- When an inserted fragment is not a single operand and a value is missing
  where it goes, it gets visible brackets: `x+1` inserted into `2*□` gives
  `2*(x+1)`. A fragment that no brackets can hold, one with a comparison, an
  `=` or a comma outside its own brackets, is inserted as it is. A slot groups
  its content, so a fragment that becomes the whole content of a slot needs
  none; [taking a template apart](#taking-a-template-apart) says when brackets
  take the place of that grouping. A temporary right bracket shown by an
  interactive frontend is presentation only.

### Node identity

- Blocks and templates carry a `NodeId(u64)`. An editing buffer allocates them
  in increasing order and never gives one out twice; the root takes the first,
  and neither clearing nor undo resets the counter. Undo and redo bring nodes
  back with the identities that they had ([undo and
  identities](#undo-and-identities)). Characters have no identity.
- Reuse, paste and fragment insertion produce copies with new identities. A
  history entry is an immutable snapshot that keeps the original identities.
- The structure is an ordered map keyed by identity, without pointers,
  serializable with a format version. The same edits run twice give the same
  identities.
- In one-line input only the root has an identity; in two dimensions every
  template and every slot block has one too. Diagnostics and ranges are (block,
  half-open item range) and are valid only within one source version. A node of
  the input means a position: a template identity, a block with an item range,
  or the whole input. A node count is the number of items in all blocks, in
  which a template is one item.
- The model contains no platform or input and output types, reads no clock or
  random source, and uses no interior mutability and no `unsafe`.
- A rejected edit changes none of the structure, the cursor and the versions.
- Limits are checked at entry: item count, depth and input bytes. The depth of
  a position is one number: the templates around it plus the brackets and unary
  minus signs around it in the blocks on the way. It is at most 64, for typing,
  pasting and reading a line into templates alike: 64 levels are accepted, and
  an edit that would make 65 is rejected with a notice and changes nothing. The
  other values are fixed when the structure is implemented and are meant to
  stay within kalyx's defaults (`max_nodes` 8,192, `max_depth` 128,
  `max_input_bytes` 65,536); the values are in [one-line
  editing](features/math/one-line-editing.md#limits).

### Positions, fragments and selection

- A position is `Position { block, index }`, with the index between items, from
  0 to the item count. The cursor is buffer state, not source content.
- Left and right follow reading order: right steps over a character, enters the
  slot of a template that is read first, moves from slot to slot and leaves
  after the template; left is symmetric. The slots are stored in the order of
  the arguments, which can differ from the order in which they are read
  ([two-dimensional templates](#two-dimensional-templates)). Line start and end
  are the ends of the root block.
- Up and down first ask the [layout queries](#layout-interface). Only when the
  answer is that the move leaves the formula does the control leave the key
  unhandled, and the calculator uses `Down` to select an entry of its history, never
  to bring an old line back into the input. Pointing uses
  the queries too and comes later.
- Edits elsewhere adjust the cursor's index. When the structure that holds the
  cursor is deleted, the cursor goes to the position the deleted structure
  occupied. Backspace and Delete at the edge of a slot do not delete it with
  its content but [take the template apart](#taking-a-template-apart), and the
  cursor stays with what remains.
- A fragment is (block, half-open item range), used for reusing
  subexpressions and for error ranges. A selection is an anchor and an active
  end in one block and normalizes to a fragment. Interactive selection
  commands are defined with the editing operations, listed in
  [one-line editing](features/math/one-line-editing.md#editing-operations).
- When the active end leaves a slot, the selection moves to the block around
  the template and covers exactly the template, with the anchor on the side
  that it came from. The same direction extends it further; the other direction
  shrinks it in that block and does not go back into the slot. With the cursor
  at the end of the denominator of $1/2$, extending to the right selects the
  whole fraction, and extending to the left then gives an empty selection with
  the cursor before it. A selection that touches a superscript covers its base
  as well, and the anchor moves in front of the base where needed: with the
  cursor at the end of the exponent of $x^2$, or between `12` and its
  superscript, extending to the right selects the base and the superscript
  together. Without a base only the superscript is covered.

### Holes and completeness

- Holes inside a block are not stored; parsing derives six kinds: empty
  line, missing operand, missing operator (juxtaposition, including `2x`,
  `2(x+1)` and adjacent templates), missing right bracket, missing argument of
  a call, and missing comparison, or missing `=`, of a condition or a binding.
- An empty template slot is an explicit hole, identified by its slot block's
  identity.
- Holes are ordered in reading order; matrix cells row by row.
- Every state is exactly one of complete, incomplete and invalid:
  - input is incomplete when filling its holes can complete it, and invalid
    when no filling can. Juxtaposition and unclosed brackets are incomplete,
    and so are a call that lacks arguments, as `rootn(8)`, and a value where a
    condition is read, since a comparison can follow it;
  - `.5` and `1.` are complete; conversion normalizes them to `0.5` and `1`;
  - writings that cannot form a number (`1.2.3`, a lone `.`), surplus right
    brackets, surplus arguments, a condition where a value is read, commas and
    equals signs outside their places, and a call or an expression where a bare
    name is read are invalid, at the place that makes them so. The state is
    that of a start symbol: `x > 0` is invalid as an input and complete as a
    condition;
  - a call (a name directly followed by `(`, whitespace allowed between) and
    reserved names are operands. kosmo knows the heads of the grammar with
    their arguments. A call of any other name is complete with one complete
    value or more: whether that name is that of a function is for kalyx to
    judge.
    kalyx reads `pi`, `i` and the calls of its functions. It reports a call of
    a name that it does not know, a reserved name included, as `Syntax`, and
    `undefined`, when it is evaluated, as `OutsideDomain`, both with the range
    of the name alone.
- Whether input is supported is decided by conversion against the grammar of
  the locked kalyx version.
- `□` appears only on the screen and is never sent to kalyx.

Lines of characters, without templates, have these holes:

| Input | Root items | Holes, as (block, index) |
| --- | --- | --- |
| `1/□` | `1`, `/` | Missing operand at (root, 2) |
| `□+□` | `+` | Missing operands at (root, 0) and (root, 1) |
| `x^□` | `x`, `^` | Missing operand at (root, 2) |
| `(□` | `(` | Missing operand and missing right bracket at (root, 1) |
| Empty line | None | Empty line at (root, 0) |
| `rootn(8)` | `r`, `o`, `o`, `t`, `n`, `(`, `8`, `)` | Missing argument at (root, 7) |
| `1)` | `1`, `)` | None; invalid at (root, 1) |
| `x>0` | `x`, `>`, `0` | None; invalid at (root, 1) |

### Results never change the editing structure

A job receives only linear text converted from an immutable snapshot. Its
result goes into the result slot and the history entry, never back into the
editing buffer; result types hold no mutable reference to the structure. A
result changes none of the structure, the cursor and the source version.

### Two-dimensional templates

A template holds only the slots it draws. There are six kinds. The slots are
stored in the order of the arguments; the cursor visits them in reading order.

| Template | Slots, in argument order | Reading order | Linear text |
| --- | --- | --- | --- |
| Fraction | Numerator, denominator | The same | `(numerator)/(denominator)` |
| Superscript | Exponent | Exponent | `(base)^(exponent)` |
| Square root | Radicand | Radicand | `sqrt(radicand)` |
| Nth root | Radicand, degree | Degree, radicand | `rootn(radicand, degree)` |
| Absolute value | Content | Content | `abs(content)` |
| Piecewise | Condition, value, otherwise | Value, condition, otherwise | `piecewise(condition, value, otherwise)` |

- A template is one operand of its block. A superscript has no slot for its
  base: the base is the preceding operand in the same block, found by parsing,
  and without one it is a missing operand.
- There is no template for entering subscripts; a name with `_` is shown as it
  is typed. Matrices come later: a matrix of $r \times c$ cells is row-major,
  its row and column counts are part of its kind, and adding or removing rows
  and columns are the only edits that change a slot count, and the other cells
  keep their identities.
- No slot is optional. After a template is inserted the cursor is in the first
  empty slot in argument order; around a selection, the selection becomes the
  content of the first slot. The superscript is the exception, whether it is
  typed as `^` or inserted from a panel: the selection becomes its base, in
  visible brackets if it is not a single operand, and the cursor goes into the
  exponent.
- The template-kind enum is `#[non_exhaustive]`, and so is each variant with
  fields.
- Each kind has one row in a table of `kosmo-math-model` with its slots, its
  key, its reading order, its linear form and what taking it apart gives back,
  and the code reads everything that depends on the kind from there. Conversion,
  the controls and the copies need no case for a kind: one function writes the
  [linear text](features/math/two-dimensional-editing.md#linear-text) of a
  formula for all of them.
- Brackets in the linear text are written in two cases only, judged from the
  innermost template outwards, once the slots have become characters:
  1. The written content of a slot is not a single operand as
     [typing](#typing-in-two-dimensions) defines it, or it is an exponent that
     carries a superscript itself. The four templates that are written with a
     function name need no brackets of their own.
  2. With the whole template written, the text would read back as a different
     operation tree; then the whole template is bracketed. How trees are
     compared, and the one exception, stand under [taking a template
     apart](#taking-a-template-apart).

  So $1/3$ after `2*` is `2*(1/3)`, a numerator `a*b` gives `(a*b)/c`, a base
  $1/2$ gives `(1/2)^x`, a denominator $1/2$ gives `1/(1/2)`, an exponent $x^2$
  gives `x^(x^2)`, and a denominator $\sqrt x$ gives `1/sqrt(x)`.
- A slot with unpaired brackets has no linear text, so it is neither converted
  nor turned into characters, and a template with no writing in the locked
  grammar reports that it has no linear form. The text that a control gives for
  display and accessibility exists in every state: it writes such brackets as
  they are and `□` for each hole.

### One parser

The product code has one parser for formulas, in `kosmo-math-model`. It reads
the items of a block together with the slots of the templates in it and gives
an operation tree. Holes, completeness, the base of a superscript, the brackets
of an inserted fragment, the presentation tree and formula conversion read this
tree; none of them splits the text again. The display text of a result is read
by the same parser. kalyx's own parser belongs to the engine and is not
counted.

```rust
// kosmo-math-model
pub fn parse(items: &Items<'_>, start: Start) -> OperationTree;
/// The start symbol: the input line and the operands, a condition, `x = 2`, and the results with a grammar of their own.
#[non_exhaustive]
pub enum Start { Input, Condition, Binding, RealSet, NumberField, FieldElement }
impl OperationTree {
    pub fn root(&self) -> OpId;
    pub fn kind(&self, node: OpId) -> OpKind;
    pub fn name(&self, node: OpId) -> Option<&str>;                  // of a `Name`, a `Call` and a `Binding`
    pub fn children(&self, node: OpId) -> &[OpId];                   // in the order of the arguments
    pub fn origin(&self, node: OpId) -> Origin;
    pub fn range(&self, node: OpId) -> Option<Fragment>;             // its items in its block, a superscript with its base
    pub fn sign(&self, node: OpId) -> Option<Fragment>;              // `+`, `<=`, `=`: the items of the sign of an operation
    pub fn brackets(&self, node: OpId) -> Option<Brackets>;          // of a `Group` and a `Call`; the right one can be missing
    pub fn commas(&self, node: OpId) -> &[Fragment];                 // of a `Call`
    pub fn unread(&self) -> &[OpId];                                 // the `Invalid` leaves that stand outside the tree
    pub fn holes(&self) -> &[Hole];                                  // in reading order, also when the tree is invalid
    pub fn completeness(&self) -> Completeness;                      // of the whole tree, slots included
    pub fn same_operations(&self, other: &OperationTree) -> bool;    // without places and brackets
}
#[non_exhaustive]
pub enum OpKind {
    Number, Name,
    Call,                                                            // a name and its arguments; also `and`, `or`, `not`
    Negate,
    Binary(BinaryOp),                                                // Add, Subtract, Multiply, Divide, Power
    Relation(RelationOp),                                            // the six comparisons
    Binding,                                                         // `x = 2`: the name, and the value as the only child
    Group, Template(TemplateKind), Missing, Invalid,
}
pub enum Origin { Template(NodeId), Fragment(Fragment), Frame }      // `Frame`: no source
```

- The range of each argument is the `origin` of its child. The connectives of
  conditions are calls with any number of arguments, as in the grammar of
  kalyx: `and(x > 0, y > 0, z > 0)` is a `Call` named `and` with three
  children, and `true` and `false` are names. `substitute(u, x = 2)` is a
  `Call` with two children; the second is a `Binding` named `x` whose child is
  the number 2.
- Each slot and each argument has its own start symbol. The condition slot of a
  piecewise template, the first argument of `piecewise` and the arguments of
  the three connectives are read from `Start::Condition`, the arguments of
  `substitute` from the second on from `Start::Binding`, and every value from
  `Start::Input`, so a condition in the place of a value is an error there.
  The second argument of `derivative` can only be a bare name, and the
  arguments of a set, a field and a field element are read as the forms of
  their own that the grammar of kalyx gives them. An operand with the role
  `binding` is read from `Start::Binding` as a whole. The start symbols of an
  assignment and of a function definition typed in a page are added with them.
- Seven kinds of result can be read. `term`, `function-value`, `real-algebraic`
  and `complex-algebraic` are read from `Start::Input`, so they can also be put
  back into a line; `real-set`, `number-field` and `field-element` are read
  from the start symbol of the same name.
- Unfinished and wrong input has a tree too. A missing operand or argument is
  a `Missing` node without children; a missing operator (`2x`, `2(x+1)`,
  adjacent templates) is a `Missing` node with two children, the operands on
  its sides, and so is a condition without its comparison; each character that
  cannot be read is an `Invalid` leaf and leaves the content beside it alone.
  A run of digits and points that forms no number stands in the place of its
  number, and the other such leaves outside the tree.
- The range of a node runs from its first part to its last, so every item other
  than a space belongs to exactly one leaf, name, sign, bracket or comma.
- `2*(x+` is a product of the number 2 and an unclosed bracket, which holds a
  sum of the name `x` and a `Missing` node; it is incomplete.

### Typing in two dimensions

A single operand is a number, a name, a pair of brackets, a call or a template,
together with its superscripts. A unary minus is not part of it.

Typing `/` takes the operand directly to the left of the cursor as the
numerator and puts the cursor in the denominator, in one undo step. One pair of
brackets around exactly the whole operand is dropped, and so are the spaces
between it and the cursor. With a selection, the selection is the numerator.
Without an operand there, both slots are empty and the cursor is in the
numerator.

| Typed | Result |
| --- | --- |
| `x+1/` | $x + 1/□$ |
| `(x+1)/` | $(x+1)/□$, without brackets in the numerator |
| `2x/` | 2 beside $x/□$, which still lacks an operator |
| `-x/` | $-(x/□)$ |
| `x^2`, Right, `/` | $x^2/□$ |
| `/` at the start of the line | $□/□$, the cursor in the numerator |

Typing `^` inserts a superscript after the preceding operand and puts the
cursor in the exponent. A selection that is not a single operand gets visible
brackets first: `x+1` becomes $(x+1)^□$. When the base is a fraction, a
piecewise template or carries a superscript itself, its presentation gets a
pair of brackets that the structure does not hold: `1/2`, Right, `^x` is drawn
as $(1/2)^x$, and `x^a`, Right, `^b` as $(x^a)^b$.

Typing `(` directly after one of the names `sqrt`, `rootn`, `abs` and
`piecewise` turns the name and the bracket into the template. This is two
steps, the character and then the template, so one undo leaves the typed
`sqrt(`, which does not turn again by itself and can still be completed and
submitted as characters. Content to the right of the cursor is not taken in. A
longer name such as `absx(` stays as it is, and so does any other function
name. A text that is pasted or reused is read into templates as a whole and
does not use this rule.

The cursor leaves a slot by moving. Right at the end of a slot goes to the next
slot in reading order and, after the last, behind the template; Left is
symmetric; Up and Down move by geometry; `Ctrl+Left` and `Ctrl+Right` go to the
ends of the root block, since there is no key meaning for Home and End. Typing
an operator never leaves a slot:

- `1/2+1/3` typed without Right is $1/(2 + 1/3)$, which is $3/7$.
- `1/2`, Right, `+1/3` is $1/2 + 1/3$, which is $5/6$.
- The line `1/2+1/3` pasted, or typed in the terminal, follows the linear
  grammar and is $5/6$.

Only a closing `)` and `,` leave a slot. At the end of a slot that has no
unpaired left bracket they could never be valid, so the first place that can
take them is looked for from the inside outwards:

1. If the slot belongs to a root, an absolute value or a piecewise template,
   `)` puts the cursor behind the template and `,` puts it in the next slot in
   argument order. No character is inserted; this is a cursor move, without an
   undo step and without a new source version.
2. If it belongs to a fraction or a superscript, and there is an unpaired left
   bracket to the left of the template in the block around it, the cursor goes
   behind the template and the character is inserted there.
3. Otherwise the search goes on one level out, if the template is at the end of
   the slot around it. When no place is found, or `,` has no next slot, the
   character is inserted where it was typed and parsing finds it invalid.

Typed without Right, `(1/2)^x` is $(1/2)^x$; `sqrt(b^2)` is $\sqrt{b^2}$ with
the cursor behind the root; `rootn(x/2, 3)` has the radicand $x/2$ and the
degree 3; `1/2)` has the denominator `2)` and is invalid; `(1/)` is $(1/□)$,
whose denominator is still a hole.

### Taking a template apart

Contents are never joined by accident: $1/2$ does not become `12`.

- Backspace behind a template moves the cursor to the end of its last slot in
  reading order, and Delete in front of it moves the cursor to the start of the
  first; nothing else changes.
- Backspace at the start of a slot and Delete at its end take the template
  apart, by the number of slots with content:
  - none: the template is removed;
  - exactly one, and it is neither an exponent nor the condition of a piecewise
    template: its content goes back to the block around it;
  - otherwise, every superscript with content and a piecewise template with
    only its condition included: the template becomes the characters of its
    linear text. A superscript becomes `^` and its exponent, with the base
    unchanged in front of it. An empty slot of a piecewise template is written
    as nothing between its commas: `piecewise(x > 0, , -x)`.
- What goes back keeps its meaning: with the part that became characters in its
  place (a superscript together with its base), the operation tree must be the
  one from before, in the second case with the template node replaced by its
  content. If it is not, the part gets one pair of visible brackets. A slot is
  read from its own start symbol and the root block as a value. The operation
  can also read the root block as a condition, so a line that was no invalid
  condition must not become one: `true > x` is one, and `(true) > x` is not.
  Origins and brackets are not compared; a fraction counts as a division, a
  superscript as a power, each of the other four templates as the call of the
  same name, and an empty slot as a missing operand.
- There is one exception. Directly after a name, a bracket reads as a call, so
  the tree can differ with and without brackets. This happens only where an
  operator was missing between the name and the template, in input that could
  not be submitted. The brackets are added all the same: the result is in plain
  sight, and one undo takes it back.
- Templates inside the slots stay, with their identities. The cursor stays at
  the same end of the content that it was at, inside any added bracket; from an
  empty slot it goes before or after what remains, by reading order.
- A template with unpaired brackets in a slot that would become characters is
  not taken apart: the edit is rejected with a notice, and the structure, the
  cursor and the version stay as they are.
- The base of a superscript is not a slot: when the exponent is empty, the
  superscript is removed and the base stays.

| Before | Key | After |
| --- | --- | --- |
| $1/2$ alone | Backspace at the start of the denominator | `1/2` as characters; one more Backspace gives `12` |
| `2` before $\sqrt 3$ | Backspace at the start of the radicand | `2(3)`, not `23` |
| `2` before $1/3$ | Backspace at the start of the denominator | `2(1/3)`, not `21/3` |
| $(1/2)^x$ with a fraction as the base | Backspace at the start of the denominator | `(1/2)` with the superscript $x$ |
| `y-` before $\sqrt{x+1}$ | Backspace at the start of the radicand | `y-(x+1)` |
| A piecewise template with only the condition `x > 0` | Backspace at the start of the condition | `piecewise(x > 0, , )` as characters |
| `x` before $\sqrt 3$ | Backspace at the start of the radicand | `x(3)`, a call: the exception above |
| $1/□$ | Backspace in the empty denominator | `1`, with the cursor behind it |
| $x^2$ | Backspace at the start of the exponent | `x^2` as characters, with the cursor behind `^` |

### Undo and identities

Each structural operation is one undo step. Undo puts the whole snapshot back:
blocks and templates get their original `NodeId`, and the cursor and the
selection return with them. The identity counter does not go back and the
source version still increases by 1. That an identity is never reused is a rule
about allocation: a new node always gets a new one. The history of a line is
limited by its steps and by its bytes ([undo](features/math/two-dimensional-editing.md#undo)).

- Insert a fraction (identities 5 to 7), undo, redo: it is 5 to 7 again.
- Insert a fraction (5 to 7), undo, insert a fraction: it is 8 to 10. The
  insertion cleared the redo entries, so 5 to 7 neither return nor are given
  out again.

### Display block of a result

The display text of a result becomes a read-only block of characters. It does
not pass through an editing buffer and cannot be edited.

```rust
// kosmo-math-model
impl DisplayBlock {
    pub fn new(text: &str) -> Result<DisplayBlock, DisplayBlockError>;
    pub fn text(&self) -> &str;
    pub fn items(&self) -> Items<'_>;                                // read by the same parser
    pub fn text_of(&self, fragment: Fragment) -> Option<&str>;
}
pub enum DisplayBlockError { TooLong { bytes: usize }, Control { byte: usize } }
pub const MAX_DISPLAY_BYTES: usize = 65_536;
```

- One character is one item, and an origin is the block with an item range.
- Every Unicode character is allowed except the control characters, those of
  category Cc as `char::is_control` defines them. A control character does not
  occur by contract, so one is an internal error.
- A character that is invisible or changes the display order is still one item
  and is drawn as visible text such as `\u{202e}`; copying gives the original.
  These are the 172 characters of the categories Cf, Zl and Zp of Unicode 16.0,
  kept as a fixed table.
- Output is split into lines only at the byte `0x0A`, never with a function
  that breaks at U+2028.
- A text of 65,536 bytes is accepted and one of 65,537 is refused; the caller
  cuts it first and states its length, as before.
- The seven kinds of value that [the parser](#one-parser) reads are parsed from
  this block and drawn in two dimensions; every other value is one text node.

| Input | Expected |
| --- | --- |
| `1/2` | Three items; a division of two numbers; the origin of the denominator is items 2 to 3, whose text is `2` |
| `a`, U+202E, `b` | Three items; the second is drawn as `\u{202e}` and its text is still the character |
| `a`, a tab, `b` | `Control { byte: 1 }` |
| 65,536 times `1`; 65,537 times `1` | Accepted; `TooLong { bytes: 65_537 }` |

`DisplayItem::parts` gives a value in two dimensions: a block with its
[presentation tree](#presentation-tree) for the value, one for its condition and
one for its assumptions, as the lines of the result have a line for each. A
state, an error and an output line that could not be read have no parts.

- Every block of a result has the identity 0. An origin names items of its own
  block and says nothing about another one.
- The parts share the 65,536 bytes as the lines do, so each holds the text of
  its line. A part that is cut gives the length of the whole text and is one
  `Text`: the beginning of a formula can be another formula.
- A condition is read from the start symbol of conditions. When its outermost
  operation is `and`, the conditions that it joins are a `ConditionList`, one
  below the other, whose origin is the call. An `and` further inside is drawn
  with ∧. Several assumptions are a `ConditionList` too, each a `Text`; they are
  separated by a comma and a space.

## Versions

### Three version types

| Version | kalyx `Request` field | Held by |
| --- | --- | --- |
| Source | `input_version` | The region whose input it numbers |
| Context | `context_version` | The region |
| Settings | `settings_version` | The settings holder, one per Scratchpad in the first release |

- They are three distinct `u64` newtypes, compared only within their region or
  holder. Each starts at 0, only increases and never wraps; a change that would
  increase one past its maximum is rejected, leaving structure, cursor and
  versions unchanged.
- The context version is what [Scope](scope.md) calls the environment
  version.
- Source version: every accepted edit command that changes the source content
  increases it by exactly 1, including clearing, fragment insertion, reuse
  insertion, and undo and redo. Cursor and selection moves, rejected
  commands, commands that change no content, submitting, result arrival and
  cancellation do not change it. Snapshots and history entries keep the
  version they were taken at. An empty line is not submitted, so a submitted
  source version is at least 1.
- Context version: every accepted change of the variables and functions of a
  page increases it by exactly 1, as [the context of a
  page](#the-context-of-a-page) states. It starts at 0, the kalyx default, and
  stays there until an operation that changes the context is implemented. It is
  a field of requests, result tags and region state, and it takes part in every
  comparison.
- Settings version: semantic settings count, options that only change the
  presentation do not. The holder increases it by 1 for every accepted
  operation that changes a semantic setting. kalyx 0.2.0 has no settings, so
  it is always 0 outside tests.
- Tests change the settings version by constructing region state, and the
  context version also through the operations that change the context.

### Current, superseded and stale results

A region records the latest [submission group](#submission-groups) that the job
layer accepted, and every result carries the identity of its group with its
three versions. The identity of a group of one job is that of the job. One pure
function, shared by the job layer and the result slot and generic over the
submission identity, judges a result:

| Result versions | Submission group | Judgement |
| --- | --- | --- |
| All three equal the region's current versions | The latest | Current |
| All three equal the region's current versions | An earlier one | Superseded |
| Any one differs | Any | Stale |

- Superseded and stale results are handled the same way in the first release.
- A group is accepted or rejected as a whole, and a rejected one does not
  become the latest. A cancelled or failed latest group does not roll back to
  an earlier one.
- The version newtypes, the triple `Versions` and this function are in a
  version module of `kosmo-math-model`, the first crate that needs them, where
  the display model's result types also carry versions. `kosmo-jobs`, in the
  same layer, depends on it through a same-layer edge listed in the layout
  table when `kosmo-jobs` is created, and uses only the version module. The
  result slot in `kosmo-ui`, a higher layer, calls the same function.
  `kosmo-math-controls` depends on `kosmo-math-model` without `kosmo-jobs`.

### Results that are not current

- A result that is not current is not written into the current result slot and
  does not change its display, except that a slot that still holds the result
  of the same entry [follows the entry](#effects-and-the-result-slot). It goes
  into the record of its own submission, the Scratchpad history entry found by
  the identity of the group, which has a column for the exact result and one
  for the approximate one. If that record was evicted, or the region keeps no
  record per submission, it counts toward the region's discard count.
- A current result goes into the slot and into its record.
- A result already in the slot is shown as stale once the region's versions or
  latest submission change, until the next current result arrives.
- A result that is not current never marks ranges or nodes of the current
  input.
- A cancelled job has no result.
- Handling a still-running job whose history entry was evicted is defined with
  the Scratchpad, in its [history](features/framework/scratchpad.md#history).

What kosmo needs from typed values to save and exchange its editing structure,
versions and results is listed in
[requirements on typed values](requirements/typed-values.md).

### Submission groups

Evaluating a line submits one or two jobs, a **submission group**: the exact
computation and, where the input allows it, the approximate one. Its identity
takes the place of the job identity in the judgement above and as the key of a
history entry. A **back-computation** asks for an approximation of an entry
that already has a result.

- A group's identity is the `JobId` of its first job, wrapped as `GroupId` in
  `kosmo-scratchpad`; there is no second counter, so for a group of one job it
  is the job identity. In a round's record a `GroupId` is written like a
  `JobId`, and a request of one job like the job alone.
- One `submit` of the execution port hands in a whole group and answers with
  one identity; the application takes `GroupId` as `JobPort::Submission`, and
  `cancel` cancels every job of the group that has not ended.
- A back-computation is a submission with a group identity of its own, but it
  has no entry and never becomes the latest group.
- For these rules a job has ended when its terminal state has been taken, not
  when its cancellation is requested. A job cancelled while queued is terminal
  at once, except for the [jobs that change the
  context](#encodings-and-committed-changes-in-reports); the application never
  sees its `Finished` report, and until that arrives the job layer still counts
  its place as taken.

The rules, in which G3 is the third group:

1. **Two roles.** The jobs of a group are exact and approximate, each with its
   own column in the entry. Evaluating `sqrt(2)` gives G1 two jobs, and both
   results are judged current; `x+1` has an exact job only.
2. **The approximate job goes first** where the input can be approximated
   directly: the operation is evaluation, the input is not a definition, and
   every name in it is a function of kalyx, `pi`, `i` or a name of the page. A
   wrong guess does no harm: the approximate column states why it has no value.
   If kalyx does not take a function of the page inside an expression, both
   jobs of `f(2)+1` fail, and the calculator suggests `call f(2)`.
3. **A pair needs two free places.** With 7 of the 8 live jobs taken, `sqrt(2)`
   is refused with `Full { live: 7 }`: neither job is created, and the history
   and the latest group are unchanged. With 6 it is accepted.
4. **What arrives first is shown first; the terminal waits for both.** With the
   approximation in round 5 and the exact value in round 8, round 5 shows the
   approximation and marks the exact value as pending. In the other order the
   last screen is the same, the exact value above. The terminal writes the
   exact line and then the approximate one, after both have ended.
5. **A back-computation leaves the group's versions alone, and only a value
   replaces a value.** G4 has 6 digits and is asked for 12: a value replaces
   the whole column; no convergence, an error or a cancellation keeps the 6
   digits and states the reason, unless another one was queued for the column
   since. The result slot [follows the entry](#effects-and-the-result-slot)
   while it holds the result of G4.
6. **At most one back-computation has not ended; the others queue.** The next
   one is submitted when the one before has ended. Those started automatically
   go from the newest entry to the oldest, also when they join the queue later;
   what the user asks for goes to the front, the last request first. Each
   column of an entry is in the queue at most once: a further request replaces
   the digits and moves it to the front. While the front waits, the ones behind
   it wait too. One refused with `Full` goes back to its place in this order,
   and the queue waits for the next terminal state; when none is to come,
   because cancelled jobs that the backend has not reported hold every place,
   the queue is emptied and the entries say that they have no approximation.
7. **A new submission, or leaving a display mode, cancels the running
   back-computation and empties the queue.** The group is submitted first; only
   when it is accepted are the others cancelled, and a refusal changes nothing.
   Leaving a mode means going from approximate-only back to both, or from polar
   back to Cartesian, and submits nothing. The context commands
   [below](#the-context-of-a-page) count as submissions. Between the submission
   of a group and its answer the front of the queue is held back. Until the
   backend has reported it, a back-computation holds its place, and rule 3
   counts it.
8. **Asking for more digits of the same column of an entry, deleting or evicting
   the entry, and a cancellation by the user cancel its back-computation too;
   editing does not.** New digits wait at the front of the queue for the
   cancelled one to end, and the old value stays meanwhile. While the other
   column of the entry is being computed, they wait without cancelling it.
   Deleting an entry removes only its own work; the queue goes on.
9. **Among the groups, the user's cancellation acts on the latest first.** With
   the exact job of G5 and a back-computation of G3 running, the first press
   cancels the jobs of G5, the second the back-computation and the queue. The
   whole order is in [the cancel key](#the-cancel-key).
10. **A back-computation does not count as a running job.** While only one is
    running, undo, paste, clear and evaluate are available.
11. **A back-computation never raises the limits.** The first approximation,
    more digits and polar form all run with `max_work` 10,000,000 and otherwise
    kosmo's default limits; exact jobs keep the default `max_work` of
    1,000,000. At the limit the old value stays, and nothing is tried again
    with more.

**Display modes.** Both modes submit the same jobs and differ in what they
show. Exact and approximate, the default, shows the exact value above the
approximate one and starts nothing by itself. Approximate only shows the
approximate column, and the exact value with a note where there is none. In
that mode a missing approximation is queued automatically, judged once for
every entry when the mode is entered and once for an entry when the last job of
its group ends, if all of these hold:

1. the approximate column has no value;
2. there is an expression to compute, as below;
3. no approximate job of this column is running or queued; one whose
   cancellation is requested does not count as running;
4. this column has not been tried in vain. It counts as tried when an
   approximation for it has ended without convergence, at a limit or with an
   error, and as soon as the user has asked to cancel one. One that rule 7
   cancelled, that was removed from the queue, or that a request for more
   digits replaced does not count, unless it had ended by itself before its
   cancellation.

A request by the user skips the fourth condition; it is disabled while the
first approximation runs. For an entry that is not real, while polar form is
shown, it is about the polar column, and otherwise about the approximate one.
More digits are submitted only if they exceed the digits already proven, which
come from the `bits:` part of the output line: $b$ bits prove
`max(1, b * 30103 / 100000)` digits, equal to
$\max(1, \lfloor b \log_{10} 2 \rfloor)$ for every $b$ up to 13,300. So 20, 40,
50 and 100 bits are 6, 12, 15 and 30 digits. The first approximation of a group
has the number of digits that is set when it is submitted, 10 by default;
changing the setting affects later submissions only and computes no old entry
again.

**What a back-computation computes.** If the entry has an exact value of one of
the four kinds that [the parser](#one-parser) reads from `Start::Input`, and
without variables, it is the display text of that value, computed outside the
session, so it still works after the variables have changed: with `x` equal to
2, `sqrt(x^2+1)` is `sqrt(5)`, and 30 digits asked for after `x` has changed
are computed from `sqrt(5)`. Otherwise it is the original input inside the
session, provided that the entry can be approximated directly (rule 2) and that
its context version is the current one; while a job that changes the context
has not ended, it waits in the queue. Otherwise nothing is submitted, and the
entry gives the reason: the result has no approximation, or a variable has
changed. The derivative of `x^2` is `2*x`, which has a variable, and the
operation is not evaluation, so there is nothing to compute; the input `x^2`
would give the value of the function, not of its derivative. The expression is
taken when the computation is submitted, not when it is queued, and one that no
longer has any leaves the queue with its reason.

**Polar form** is a back-computation too. With `z` the expression chosen above,
one approximate job computes `abs(z) + log(z) - log(abs(z))`; the real part of
its result is the modulus and the imaginary part the argument in radians. The
result has its own column and does not replace the Cartesian value. It is
written $r \cdot e^{\theta i}$; without an imaginary part the argument is 0.
Without convergence, at zero or at a limit the Cartesian form stays, with the
reason. Only an entry whose value is not real is queued, under the same four
conditions, read for the polar column, and at the same two moments: for every
entry when polar form is switched on, and for one entry when the last job of
its group ends while it is on. Submitting `-1+i` with polar form on thus gives
one polar job after both jobs of the group have ended. For a result that is not
a number polar form is disabled, with the reason. With both approximate-only
and polar on, an entry that is not real queues only its polar column and a real
one only its approximate column.

### The context of a page

The context version counts the changes of a page's variables and functions. It
starts at 0 and only increases, by 1 for each accepted change. The jobs that
change the context are assignments and function definitions, which have
entries, and the **context commands**: deleting a name, clearing the variables,
undo and redo of a change, which have none and write their result only into the
page's mirror of the names. A context command is disabled, with a reason, while
a job is running or a submission is waiting, and counts itself as a running
job.

1. **Judge first, then advance, in one delivery.** `a = 2` is submitted at
   source 7, context 3. Its result is judged current at context 3 and written,
   and then the context goes to 4; the entry keeps the 3. The result in the
   slot is marked with the advanced version by `ResultSlot::retag`, so it is
   not shown as stale at once; every other result in a slot goes stale with the
   versions as before. The context advances whenever the report says so,
   whatever the judgement.

   ```rust
   // kosmo-ui: marks the held result as computed for `versions`, if it is the one of `submission`
   impl<T, S> ResultSlot<T, S> { pub fn retag(&mut self, submission: &S, versions: Versions) -> bool; }
   ```
2. **While a job that changes the context has not ended, the next submission
   waits for it.** A submission whose answer is still due has not ended either.
   Evaluating keeps a snapshot of the input, the operation, the versions of the
   source and the settings and the number of digits; when its turn comes, only
   the context version is taken, and the names of that moment decide whether it
   can be approximated directly. Until then it has no group identity and takes
   no place, and if the places do not suffice then, rule 3 of the groups
   refuses it. `a+1` evaluated while `a = 2` runs shows that it waits, and then
   gives 3. If a `0` is typed meanwhile, `a+1` is submitted all the same, with
   its own source version: the 3 is judged stale and goes into its entry only.
   The waiting line is submitted also when the job before it failed. At most
   one waits; a further evaluation is refused with the reason. A result that
   arrives stale is never submitted again by itself. The order after the job
   before it ends is fixed: judge and advance, submit the waiting line, then
   judge the automatic back-computation of the entry that has ended. In
   approximate-only mode, with `a+1` waiting for `a = sqrt(2)`, the entry of
   `a` joins the queue, and the acceptance of `a+1` empties it (rule 7 of the
   groups) before any job was submitted for `a`.
3. **Undo and clearing advance the version too.** `a = 2` (1), `a = 5` (2),
   undo (3, `a` is 2), redo (4, `a` is 5), clear (5). Clearing the history does
   not change the context.
4. **Old entries are not computed again.** An entry computed at version 1 keeps
   its result and shows its version.
5. **Undo replays, all or nothing.** The page keeps each accepted change in
   order, as its original request and the mirror after it. Undo takes the last
   one away and replays the others in a new session, which takes the place of
   the old one only if every step succeeds; if a step fails or the job is
   cancelled before that, the old session, the names and the version stay, and
   the message names the step that stopped it. A cancellation after the new
   session has taken over does not take the undo back: the terminal state
   carries the new version, and the names follow it.
   - The replay is one job, `Request::restore(steps)`, whose steps are the
     original requests with their operands and can be none at all. Each step
     has its original limits; the time limit covers the whole job.
     `failed_step` counts from 0.
   - A replay is deterministic, so after a success the mirror is the recorded
     one, and the output of the replay is not read. Setting the old values back
     one by one would not do: kalyx has no transactions, so it could stop
     halfway, and a function that is defined again would capture the new
     values.
   - Redo submits the change that was taken away again; if that fails, the
     change can still be redone. A new change discards the ones that could be
     redone.
   - When the record is full, the last clearing in it and everything before it
     are dropped; without a clearing, a new definition or the deletion of a
     name is refused with the reason. Clearing the variables is always
     accepted; at the limit its own record is dropped at once, so this clearing
     cannot be undone, and the interface says so before it runs. The names of a
     page have a limit of their own, past which definitions are refused.
   - After `a = 2`, `b = 3` and `fn f(x) = x + a` the variables are cleared. If
     the undo of the clearing meets its deadline in the third step,
     `failed_step` is 2, none of the three names is back, the message names the
     definition of `f`, and the undo can be tried again.
   - `a = 2`, `fn f(x) = x + a`, `a = 5`, delete `f`, undo: `f` is defined
     again while `a` is 2, so `f(1)` is 3, and `a` is 5.

### The cancel key

One press does the first of these that applies; a job whose cancellation is
already requested no longer counts, so a second press goes one line further.

| Situation | One press |
| --- | --- |
| A submission waits for a job that changes the context | Takes the waiting one back; the line stays as it is |
| A context command has not ended | Cancels it. What was not committed has no effect; what was, an undo whose new session has taken over included, stands |
| The latest group has jobs that have not ended | Cancels all of them |
| A back-computation is running or queued | Cancels it and empties the queue |
| An older group has jobs that have not ended | Cancels all jobs of the newest such group |
| None of these | The command is disabled |

While `a = 2` runs and `a+1` waits, the first press takes `a+1` back and the
second cancels `a = 2`; after that nothing is submitted by itself. When `a = 2`
is queued behind a slow G1, the first press cancels `a = 2`, which ends only
after G1 has ended, and a new submission waits until then; the second press
cancels G1, and both end soon.

## Formula conversion

kosmo gives kalyx a formula as linear text, together with the
[operands](#requests-groups-and-sessions) of the operation in a fixed order,
each of them linear text too, and takes every result that it shows from kalyx's
output line. Conversion runs before submission, so a job carries only text.
These rules hold for kalyx 0.2.0, the version that kosmo locks.
When kosmo moves to a later kalyx version, they are checked again, and revised
where needed, against that version's grammar and output lines. [Formula
conversion](features/math/formula-conversion.md) describes how
`kosmo-math-kalyx` follows them.

- **Only complete input.** Conversion produces no text for an incomplete or
  invalid structure, so no job is submitted; it returns the holes or the
  position that makes the structure invalid instead, as
  [holes and completeness](#holes-and-completeness) defines them.
- **Only the locked grammar.** Conversion writes only forms that kalyx 0.2.0's
  grammar accepts, with two exceptions that the last items name; a call that
  lacks arguments or has too many, and a condition in the place of a value, are
  not complete and are not converted:
  - no juxtaposition, and no digit directly followed by a name: kosmo treats
    `2x` as a juxtaposition, and kalyx reads it as one invalid number literal,
    never as a product;
  - no unary plus and no character outside ASCII;
  - `.5` and `1.` are written as `0.5` and `1`;
  - the one exception is a call of a name that kalyx does not know, a reserved
    name included: conversion passes it on unchanged, and kalyx reports it as
    `Syntax` with the range of the name. The calls of its functions, with the
    arguments that they take, and the reserved names are in the grammar:
    `pi` and `i` are constants, and `undefined` gives the error
    `OutsideDomain` when it is evaluated;
  - the other is a reserved name in the place of a variable, as in
    `derivative(x, pi, 1)` or `substitute(x, i = 1)`: it is a name like any
    other for kosmo, and kalyx reports it as `Unsupported`, or as
    `InvalidBinding` when an operand binds it.
- **The grammar only grows.** Text that kalyx 0.2.0 accepts reads the same in
  every later kalyx version. Writings that it rejects, such as calls of names
  that it does not know, may later get a value or a different error, so they
  are judged again when kosmo moves to a later version.
- **Results only through output lines.** The submitter reads a result only from
  the output line that `kalyx::command::serialize` writes, and parses it with
  the display model. A report of a value can also carry its canonical encoding
  and the version of the engine, which are for checking and saving, never for
  display ([encodings](#encodings-and-committed-changes-in-reports)). kalyx
  terms and `Outcome` stay with the kalyx runner on the worker thread (see
  [host job layer](#host-job-layer)); the runner takes the outcome kind and the
  error class from the `Outcome`, or from `serialize` when writing the line
  fails, as [protocol stub types](#protocol-stub-types) states. kosmo never
  uses the `Debug` formatting of kalyx's types. The wording of an error's
  message is not part of kalyx's interface, so kosmo reads the other fields of
  the line.
- **Spans.** The span of an error is a half-open range of bytes of one text of
  the request, the input or one of its operands, and it may be empty. The
  submitter maps it back into the snapshot that that text was converted from: a
  non-empty span to a fragment, an empty span to a position between items, and
  an error without a span, written `-`, to the whole line.
- **Version echo.** The output line echoes the three versions of the request.
  The job layer first checks them against the request: outside
  `cancel_requested`, a mismatch ends the job as `failed`, as
  [terminal states](#terminal-states) describes. Whether the result is current
  is then judged from the three versions and the submission, as
  [current, superseded and stale results](#current-superseded-and-stale-results)
  describes.
- **Reading back.** A result is drawn from a [read-only
  block](#display-block-of-a-result) made of its display text, never from an
  editing structure. For reuse, a value whose display text the input grammar
  reads back as the same term is read into a separate editing structure, from
  which copies are inserted into the buffer. The text of every value that
  `eval`, `expand` and `diff` give in kalyx 0.2.0 is of this kind. Of
  the values of the other operations only the four kinds that [the
  parser](#one-parser) reads as input are, and the others cannot be inserted.
  That structure is checked against the editing structure's own limits, as
  [node identity](#node-identity) states. When the text is submitted again,
  kalyx reads it under the limits of that request like any other input, so the
  text of a term near those limits is read only under larger limits.

## Math typesetting

kosmo sets formulas with its own engine, `kosmo-math-layout`
(`framework/math-layout`), in layer F0. It depends on
`kosmo-math-model`, its only dependency within the layer, and on the basic
crates of the framework, has no external dependency, is marked `deterministic`,
and computes in 26.6 fixed point. It does not know fonts, and `kosmo-text` does
not know formulas; `kosmo-math-controls` connects the two.

The engine sets every kind of node; a kind that is added later is drawn as a
line of its linear text until the engine sets it. `kosmo-math-controls` gives it
the metrics of the bundled math font. The [layout interface](#layout-interface)
below shows the whole, and [typesetting formulas](features/math/typesetting.md) says how to use
it.

### Presentation tree

| Group | Node kinds |
| --- | --- |
| Tokens | `Number`, `Identifier`, `Operator` (with its form prefix, infix or postfix, and whether it stretches), `Text` |
| Structure | `Row`, `Fraction`, `SquareRoot`, `NthRoot`, `Superscript`, `Subscript`, `SubSuperscript`, `Table` (with its rows and columns) |
| kosmo's own | `Hole`, `Ellipsis`, `ConditionList`, `Badge`, `ErrorMark` |

- The enum is `#[non_exhaustive]` and only grows. An element of MathML Core
  that is not in the table has no node.
- `Subscript` and `SubSuperscript` are used only by the unit tests of the
  engine; no transform produces them. Absolute values, brackets and piecewise
  tables are made of `Row`, stretchy `Operator` and `Table`. A result that the
  parser cannot read is one `Text`.
- Every node has exactly one `Origin`: a template identity, or a block with an
  item range. A node without a source has `Origin::Frame`. No two nodes of a
  tree have the same source, except holes at the same place, and a `Row`
  together with the one node in it that is no hole: when only `-` is typed, the
  row of the block and the sign are both the item 0, and the source names the
  row. When one template is drawn as several nodes, the outermost has the
  source and the parts it adds are `Frame`: the bars of an absolute value, the
  `{`, the `Table`, the word `otherwise` and presentation brackets. The `Row`
  that brackets a base has the item range of the base in its block, and the
  fraction inside it keeps the template identity; in a tree made from text,
  where both would have the range, the `Row` has it and the node inside is
  `Frame`. `boxes_of(Frame)` is empty, and at a `Frame` part `origin_at` gives
  the nearest enclosing node with a source.
- In a tree made from an editing structure, the nodes of the `Row` of a block
  cover all its items end to end. A tree made from text has no node for a
  character that is not drawn, such as a space, the `/` of a fraction or the
  name `and`; it belongs to the innermost node whose source holds it.
- In a tree made from an editing structure, typed spaces are a `Text` node that
  is not drawn and has no width, and the spacing rules look past it.
- `PresentationTree::of_structure` makes the tree of an editing structure from
  its [operation tree](#one-parser), also of one that is not complete or
  invalid. It has every character that was typed and every hole. There is none
  when it would have more than 512 levels.
- `PresentationTree::of_line` makes the tree of a line of text from its
  operation tree. The terms of a sum and their signs stand in
  one `Row`, and so do the factors of a product; a product in a sum is a `Row`
  of its own. A pair of brackets is one `Row` that holds what is inside
  directly, unless that is a piecewise value or another pair. So a long sum or a
  long product adds no levels, while each `/` and each `^` of a chain adds one.
  A pair that a fraction or a superscript does not draw leaves its `Row`, also
  around a single node. The source of the root is the whole line, with the
  spaces around the formula.
- `PresentationTree::of_line` makes one `Text` of a line that is not complete,
  and of one whose tree would have more than 65,536 nodes, as many as the
  longest display text has bytes, or more than 512 levels.
- A node that merges several sources takes their smallest common enclosing
  origin. For a result the block is its [display
  block](#display-block-of-a-result). Version annotations and badges have no
  source.
- `PresentationTree::marked` puts one `ErrorMark`, a `Frame`, around the smallest
  node that shows the place of an error, or around a new `Row` of the neighbours
  in a row that do so together, which has their items as its source. All other
  nodes stay as they are. A token is marked whole, and the item of a superscript
  marks its base too.
- Each presentation transform produces origins; they are never recovered from
  text. The tree is read-only and rebuilt deterministically, and layout reads
  only the tree and metrics.

### What a presentation may rewrite

A tree made from a line of text, a result's display text or a line typed in the
terminal, is rewritten only as this table says. Everything else stays as it is
written, so that what the screen shows can be typed. The one exception is a value
that is shown [in another notation](#a-number-in-another-notation) because the
reader chose it.

| Rewriting | Done | Reason or bound |
| --- | --- | --- |
| `a/b` as a fraction, without one pair of brackets around exactly the numerator or the denominator | Yes | The line groups already; the origin still includes the brackets |
| `a^b` as a superscript, without one pair of brackets around exactly the exponent | Yes | The same |
| `sqrt`, `rootn`, `abs` and `piecewise` as roots, bars and a table | Yes | With `/` and `^`, the only functions with a shape of their own |
| Characters: `*` ⋅, `-` −, `==` =, `!=` ≠, `<=` ≤, `>=` ≥, `pi` π | Yes | One token for one token |
| `and(c, d, …)`, `or(c, d, …)` and `not(c)` as c ∧ d, c ∨ d and ¬c | Yes | Conditions are entered as calls and drawn in the usual notation |
| Names of one letter, π and i in math italic, longer names upright | Yes | Only the glyph changes |
| `2*x` as `2x` | No | kosmo reads a typed `2x` as a missing operator |
| `x^(-1)` as `1/x` | No | The screen would no longer match the copied text and the positions of errors |
| `x^(1/2)` as a root, `exp(x)` as a power | No | The same |
| Reordering terms, `a + (-1)*b` as `a − b`, dropping other brackets | No | That is simplification, which belongs to the engine |

- The editing side rewrites nothing. Its two dimensions come from templates
  only; typed brackets are drawn, and the characters `/`, `^` and `sqrt(` are
  drawn as characters. One character is one glyph. `*` and `-` are drawn as ⋅
  and −, and a name of one letter in math italic, since only the glyph changes;
  no other character is drawn differently from what is typed: a rewriting of
  several characters would leave no place for the cursor between them.
- An operand of `and` or `or` that is itself an `and` or an `or` is drawn in
  presentation brackets, and so is the operand of `not` when it is a
  comparison, an `and` or an `or`: `and(or(a == 0, b == 0), c == 0)` is drawn
  as $(a = 0 \lor b = 0) \land c = 0$. The row has the call as its origin, each
  ∧ and ∨ the comma in its place, and ¬ the name `not`.
- The conditions that the outermost `and` of a result's condition joins stand
  one below the other instead, without ∧, as [display block of a
  result](#display-block-of-a-result) says. The commas between them have no
  node.
- Which functions exist comes from the function catalog that kosmo keeps for
  the locked kalyx version; a function without a row above is drawn by its
  name.
- A transform of a line adds only three kinds of mark: the `{` of a piecewise
  table, the word `otherwise` in its last row, and presentation brackets, around
  the base of a superscript or an operand of a connective. `otherwise` is
  mathematical notation like a function name and is not translated.

### A number in another notation

kalyx writes an exact rational number as an integer or a fraction. An application
can let the reader choose one of three other notations for a result that is such a
number, and a number of significant digits from 3 to 30, as the
[calculator](features/desktop/calculator.md#how-numbers-are-shown) does. What is shown
then, such as ≈ 0.333333, is not for typing: ≈ belongs to no line.

| Exact | Decimal, 6 digits | Scientific, 6 digits | Engineering, 6 digits |
| --- | --- | --- | --- |
| `3/8` | 0.375 | 3.75×10⁻¹ | 375×10⁻³ |
| `1/3` | ≈ 0.333333 | ≈ 3.33333×10⁻¹ | ≈ 333.333×10⁻³ |
| `1/30000` | ≈ 3.33333×10⁻⁵ | ≈ 3.33333×10⁻⁵ | ≈ 33.3333×10⁻⁶ |
| `1234567` | 1234567 | ≈ 1.23457×10⁶ | ≈ 1.23457×10⁶ |
| `12345678/7` | ≈ 1763668 | ≈ 1.76367×10⁶ | ≈ 1.76367×10⁶ |
| `0` | 0 | 0 | 0 |

- The digits are calculated from the integers of the exact text, never from a
  floating point number. A number that does not fit them is rounded to nearest,
  a tie to the even digit.
- A rounded number always stands after ≈ and keeps all its digits, also zeros at
  the end. One that fits is exact: it has no ≈ and no needless zeros.
- A decimal has all digits before its point, however many were chosen: a zero in
  the place of a digit would look like one. So an integer is never rounded in a
  decimal, and another number is rounded to an integer at most. A number
  other than zero whose magnitude rounds to less than 0.0001 has a power of ten in
  a decimal too.
- 10⁰ is not written.
- Only a value that is [read back](features/math/formula-conversion.md#value-kinds)
  as an expression, and whose whole text is an integer or a fraction, is
  rewritten. A coefficient in a formula stays a fraction, and conditions,
  assumptions, sets, states, errors and numbers of roots stay as they are.
- One node has the origin of the whole exact text, the one that shows the number.
  When it is a row of a sign, digits and a power of ten, these are `Frame`, and so
  is the ≈ before the number. What is copied or put into the line is the text at
  the origin, the exact number.
- Parts of a long number are [left out](#what-a-long-formula-leaves-out) of what
  is shown, after it is written in its notation. The digits that are missing in a
  number that is written in another way are none of the exact text, so their mark
  is `Frame` too, and `Omission::origin` is that of the whole number, which a reader
  selects with the mark. An opened place is one of a tree: whoever changes the notation
  closes the places when the tree is another one. An integer has the same tree as a
  decimal and as a fraction, so its places stay open.

### What a long formula leaves out

A formula with many terms, factors, digits or levels is shown with parts of it
left out, each part that is missing marked by an `Ellipsis` with its number. This
is no rewriting: what is shown is as it was, and the reader can open the rest.

| What is long | Shown whole up to | Beyond that |
| --- | --- | --- |
| A sum: the terms between infix plus and minus signs of one row or of what one pair of brackets or bars holds, up to a relation, a comma or a connective | 20 terms | The first 5 and the last 5 terms |
| A product: the factors between multiplication signs, in the same way | 20 factors | The first 5 and the last 5 factors |
| A number without a point | 40 digits | The first 10 and the last 10 digits |
| Levels: the parts of a fraction, a radicand, a degree, a script, a cell of a table, and what typed brackets or bars hold are each one level deeper than what they stand in | 16 levels | The outer 8 levels |

- What is left out follows from the tree, from the bounds and from what the
  reader opened. It does not depend on a width, so that a value has the same
  parts in a wide window, in a narrow one and in a terminal.
- The mark has the origin of what it stands for, if that has one. The sign before it is the one
  that stood before the first part that is missing. The number of levels is how
  deep the missing part nests itself.
- Conditions are never shortened. The condition and the assumptions of a result
  are always whole, and so is each condition of a piecewise value that is shown;
  its levels do not count towards the 16. When a term or a level with a piecewise
  value in it is left out, its conditions go with it. States and errors are text
  and are not shortened either.
- Each time the reader opens a place, both numbers of the table are doubled there
  for a sum, a product or a number: one of 30 terms, of which 10 are shown, is
  then whole. A nested part that is opened is shown as if it were a formula of
  its own. Closing takes back the last step.
- The formulas of a result have at most 4,096 nodes together, with two more for
  the note beside each mark, and the value at most 12,288 characters and 64
  levels, in which a prefix sign and the levels of the conditions in a piecewise
  value count too.
  The condition and the assumptions take their nodes first. When the value is
  beyond that without anything opened, all limits of the table are halved, up to
  three times, but not below 4 terms or factors, 8 digits and 2 levels; when that
  does not help, the result is shown as text. A step that would go beyond the
  bounds is not taken, and the omission says so. Other places can still be
  opened.
- The linear text of a result, its accessibility value and what is copied are
  those of the whole result.

### Character grid

`CharacterGrid::draw` draws a presentation tree in rows of characters, each of
which takes one cell of a terminal. It uses no font and nothing of the layout
engine. There are two character sets: the printable characters of ASCII, and
the signs of mathematical notation with box-drawing characters. Some of those
are of ambiguous width in Unicode, such as `≤` and `─`; a terminal that is set
to draw them in two cells needs the ASCII set. A tree that needs more columns or
rows than it is given is not drawn. `CharacterGrid::draw_lines` breaks a formula
that needs more columns [into lines](#lines-of-a-long-formula) first. The signs
are:

| Sign | Unicode | ASCII | Spaces |
| --- | --- | --- | --- |
| `Plus` | `+` | `+` | Both sides |
| `Minus` | `−` | `-` | Both sides; none before a single operand |
| `Times` | `⋅` | `*` | None |
| `Cross` | `×` | `*` | None |
| `Slash` | `/` | `/` | None |
| `Caret` | `^` | `^` | None |
| `Equal` | `=` | `=` | Both sides |
| `NotEqual` | `≠` | `!=` | Both sides |
| `Less` | `<` | `<` | Both sides |
| `LessOrEqual` | `≤` | `<=` | Both sides |
| `Greater` | `>` | `>` | Both sides |
| `GreaterOrEqual` | `≥` | `>=` | Both sides |
| `Binding` | `=` | `=` | Both sides |
| `And` | `∧` | `and` | Both sides |
| `Or` | `∨` | `or` | Both sides |
| `Not` | `¬` | `not` | After the word |
| `Comma` | `,` | `,` | After |
| `LeftBracket` | `(` | `(` | None |
| `RightBracket` | `)` | `)` | None |
| `LeftBrace` | `{` | `{` | After |
| `Bar` | `\|` | `\|` | None |
| `PlusMinus` | `±` | `+/-` | Both sides |
| `AlmostEqual` | `≈` | `~` | Both sides |
| `Application` | — | — | Not drawn |
| `InvisibleTimes` | — | — | Not drawn |

In ASCII a sign is written as it is typed, unless what is drawn is an ASCII
character already, as the `=` for `==` is. The connectives have no typed sign
of their own and are words, since `/\` would look like a part of a tall
bracket. ± and ≈, which cannot be typed, are `+/-` and `~`. A sign has no space
where nothing stands beside it, and except after a piecewise value there is
never more than one space between two parts.

| Part | Unicode | ASCII |
| --- | --- | --- |
| The constant `pi` | `π` | `pi` |
| Line of a fraction | `─` | `-` |
| Root: its hook, the rows above the hook, and the line over the radicand | `√`, `│`, `┌─` | `\/`, `\|` in its second column, `_` |
| Brackets of two or more rows | `⎛⎜⎝` and `⎞⎟⎠` | `/\|\` and `\\|/` |
| Brace of two or more rows | `⎧` and `⎩`, `⎨` in the row of the baseline and `⎪` in the others | `{` in each row |
| Hole | `□` | `[]` |
| Ellipsis | `⋯` | `...` |
| Error mark, as long as what it marks | `^` in a row below | `^` in a row below |
| Badge, with a space before it | `[text]` | `[text]` |
| Any other character outside ASCII | `\u{h}` | `\u{h}` |

- Parts beside each other have their baselines in one row. The baseline of a
  fraction is its line, that of a table the blank row between its two middle
  rows, or, with an odd number of rows, the baseline of its middle row, and that
  of a list of conditions the baseline of the first. Everything else has the
  baseline of what it holds.
- The line of a fraction is two characters longer than the longer one of its
  sides, so the line of a fraction is always longer than those inside it. The
  sides are centered; an odd space goes to the right. A minus sign directly
  before that line has a space after it, or it would look like a part of it.
- An exponent stands to the right of its base and wholly above it, and a
  subscript wholly below it. So `x^2` takes two rows.
- The line over a radicand is as long as the radicand. A degree stands to the
  left of the hook, its last row above that of the hook.
- Brackets, bars and the brace are as tall as what they enclose.
- The cells of a table stand at the left of their columns, with two spaces
  between columns and a blank row between rows. A blank row parts conditions one
  below the other only when one of them has more than one row.
- Nothing closes a piecewise value at its right side, so what follows could look
  like a part of a condition. A sign after it stands beside the blank row in the
  middle, and three spaces part the value from everything to its right, also when
  it is under a root, the degree of a root, in a fraction or the value of another
  one. A fraction or a root with a degree does reach into the rows of the
  conditions, but not close to them. A right bracket or a bar follows without a
  space.
- How many cells a character outside ASCII takes is not known, so a text shows
  it by its code point. A piece of text from a result is the only place where
  one can occur.

### Lines of a long formula

A formula that is wider than its place is broken into lines, by the layout engine
and in the character grid at the same places. `PresentationTree::line_breaks`
gives these places:

- They are before the infix signs =, ≠, <, ≤, >, ≥, the = of `x = 2`, ≈, +,
  −, ±, ⋅ and × of the outermost row. A row that stands in the outermost row
  counts as a part of it, so a line can also end within a term, before one of its
  multiplication signs. Each condition of a list has an outermost row of its own.
- A sign between a pair of brackets or bars, or in a fraction, a root, a script or
  a table, is no such place. Nor is a comma, a connective or a multiplication
  that is not drawn.

A line ends before the last of these signs up to which it fits. When it does not
fit up to any, it ends before the first one and is too wide. So a formula never
needs more lines when it gets more room. The sign starts the next line, one em to
the right of the first line, or two columns in a grid, with its space on the
right only. The lines are as far apart as the conditions of a list are: in the
engine by the height of an x between the ink of both, rounded up to a whole
pixel, and in a grid with a blank row between them only when one of them has more
than one row.

The engine breaks a formula after it is laid out in one line. What is on a later
line moves to the left and down as a whole, so the parts of the formula have the
same shapes in every width at the same sizes. Since every length is cut at
$2^{18}$ pixels, which are 16,384 em at 16 pixels, `fit` refuses a formula that
has to be broken and reaches that in one line, or down in its lines.

`fit` sets all formulas of a result in one width. When a line of one of them is
too wide also when it is broken, all of them are set one step smaller, in the
sizes (first, second, second) of `MathSizes`, and are broken anew. When a line is
too wide even then, the control scrolls to the side. The smaller size can put
more on a line, so the number of lines falls with the width only as long as the
sizes are the same.

### Units and rounding

A length in design units becomes 26.6 in one way only, with $d$ in design
units, the size $s$ in $1/64$ pixel and $u$ units per em:

```math
\operatorname{fx}(d, s, u) = \left\lfloor \frac{2 d s + u}{2 u} \right\rfloor
```

It is computed in `i64` with `div_euclid`; ties go towards positive infinity,
as in the [numeric representation](#numeric-representation). So fx(530, 1024,
1000) is 543, fx(1, 500, 1000) is 1 and fx(−1, 500, 1000) is 0. A result beyond
the largest layout coordinate, $2^{18}$ pixels, is cut to it. Sizes are cut
too, so nothing overflows. A length written as a fraction of an em uses the
same formula with the denominator as $u$.

- Several design-unit lengths at one size are added first and converted once. A
  sum with half the rule thickness doubles both sides of the division, so
  fraction lines and minus signs come out of the same computation.
- Conversion happens with y upwards; the sign changes once, at the end.
- The rasterizer places glyph baselines on whole pixels and rectangles
  anywhere. Therefore the baseline shifts of numerators, denominators,
  superscripts, subscripts, degrees and radical signs are rounded up to whole
  pixels, the centering shifts of delimiters and tables to the nearest pixel,
  and the baseline of a formula to a whole pixel when it is drawn. `MathBoxes`
  does not round this baseline, so a formula is drawn up to half a pixel above
  or below the place that its size and baseline give.
- Sums of boxes saturate at the largest layout coordinate, $2^{18}$ pixels, and
  never panic; a larger box is cut to it.
- Each line of a formula has room for one em of its size, three quarters of it
  above its baseline, so that a cursor of that height is inside the formula,
  and the formula is as wide as its cursors need it. This makes the size of the
  formula larger and moves nothing in it.

### Rules

MathML Core, TeX and OpenType MATH differ in fourteen places. kosmo takes one
rule in each; the tests are named after them.

| Rule | What kosmo does |
| --- | --- |
| `operator_spacing` | The gap between two items is the right space of the first plus the left space of the second, in $1/18$ em, converted once. The values are in [operators](#operators) |
| `minus_form` | The tree says whether an operator is prefix, infix or postfix; the engine never infers it from the position |
| `script_operator_spacing` | At script level 1 and above, the spaces of every drawn operator are 0 |
| `row_edge_spacing` | The left space of the first item of a row and the right space of its last are 0, and so are the spaces next to the inside of a delimiter |
| `math_style` | Three properties: display or compact, cramped or not, and the script level, at most 2. A formula starts in display style, not cramped, at level 0; brackets and absolute values keep the style around them. A numerator is compact and, if its fraction is, one level deeper; a denominator is also cramped. A superscript is compact and one level deeper, and a subscript is also cramped; their base keeps the style. A radicand is cramped; a degree is compact, cramped and two levels deeper. The cells of a table are compact. Sizes come from the root size $s_0$ and are not multiplied step by step: level 1 is max(fx(`scriptPercentScaleDown`, $s_0$, 100), 512) and level 2 max(fx(`scriptScriptPercentScaleDown`, $s_0$, 100), 512), where 512 is 8 pixels |
| `superscript_shift` | The largest of `superscriptShiftUp` (cramped: `superscriptShiftUpCramped`), `superscriptBottomMin` plus the ink descent of the exponent and, only for a base that is a box, its ink ascent less `superscriptBaselineDropMax`; the constants are converted at the size of the base, and the result is rounded up to a whole pixel. A base is a box when it ends in a fraction, a root, a table, something with a superscript or a subscript, or a delimiter drawn with an assembly or with another glyph than its own |
| `script_horizontal_fit` | The exponent stands at the width of the base plus the italic correction of its last glyph plus the kern. The kern is the smaller of two sums, as stated [below](#scripts-delimiters-and-roots). The width ends with the italic correction of the last item of the exponent and `spaceAfterScript` |
| `delimiter_size` | Delimiters reach around the axis as far as their content, with the tolerance of TeX, and are chosen in the order of MathML Core, as stated [below](#scripts-delimiters-and-roots) |
| `large_operator_axis` | Large operators are centered on the axis in both styles; no large operator is drawn yet |
| `radical_excess` | When the radical sign is higher than needed, half of the excess goes above the radicand, as stated [below](#scripts-delimiters-and-roots) |
| `accent_placement` | Accents align their attachment points and sit on the baseline rule of OpenType; no accent is drawn yet |
| `script_glyph_alternates` | Level 1 takes the first script alternate of a glyph and level 2 the second, or the only one; delimiters and radical signs take none |
| `missing_font_constants` | There is no table of defaults: a font without a readable MATH table is refused as a math font. Only the data of a single glyph may be missing: an italic correction or a kern is then 0, and an accent attachment is half the advance |
| `line_breaking` | A long formula breaks only in its outermost row, before an infix relation, plus, minus or multiplication sign, which starts the next line without left space, indented by 1 em; each line takes the last break that fits. Nothing breaks inside fractions, roots, brackets, absolute values, tables and superscripts. [Lines of a long formula](#lines-of-a-long-formula) states the rest |

An italic correction counts once. Inside a row every item but the last is
followed by its own; the last one only reports it. A superscript, a subscript, a
fraction, a root, a degree, a cell and the whole formula add the correction of
their last item to their width, unless it is negative. A negative rule thickness
or `spaceAfterScript` counts as 0 too, also where it is a part of a sum.

An item that is not drawn, such as typed spaces, stands in the middle of the
gap between its neighbours, rounded down, or at the end of the row that it is
beside.

**Fractions.** With the axis height $a$ and the rule thickness $t$, the
numerator moves up by the larger of `ShiftUp` and $a + t/2$ plus `GapMin` plus
its ink descent, and the denominator down by the larger of `ShiftDown` and
$t/2$ plus `GapMin` plus its ink ascent less $a$. Display style takes the four
`DisplayStyle` constants. The rule runs from $a - t/2$ to $a + t/2$, as wide as
the wider of the two, with fx(3, $s$, 25), or 0.12 em, on each side; both parts
are centered, rounded down.

**Holes.** An empty line and a missing operand, relation or argument are a
frame on the baseline, half an em wide and 9/16 em high, with 1/18 em on each
side. A missing operator is a bar of the same height and as thick as
`fractionRuleThickness`, with 1/9 em on each side, and a missing right bracket
is the bracket itself; both are drawn in the ink `Secondary`.

**Badges, ellipses and error marks.** A badge is upright text in the ink
`Secondary`, with half an em of space on its left where an item is before it.
The space is added to the one on the right of that item and stays in scripts. An
ellipsis is ⋯ in the same ink, without the number of parts that it stands for.
An error mark draws everything in it in the ink `Error`, but for the frame of a
hole, which the control strokes. Below it is a line in the same ink: as wide as
the box of the mark, as thick as `fractionRuleThickness`, and its own thickness
below the ink, or below the baseline where no ink goes deeper. The line is not
in the box of the mark, so a mark moves nothing, but it is in the size of the
formula.

**Piecewise tables.** The left column holds the values and the right one the
conditions, both flush left; the last condition reads `otherwise`. A column is
as wide as its widest cell with the lean of its last glyph. The columns are 1
em apart and the `{` stands fx(3, $s$, 18) before the table. The distance of
two baselines is the descent of the upper row plus 1 ex plus the ascent of the
lower row, rounded up to a whole pixel, where 1 ex is `sxHeight` of the font's
`OS/2` table; both are those of the ink, and 0 in a row without ink. The ink of
all rows is centered on the axis, by a whole number of pixels. A row without ink
counts as a point on its baseline, there and in the ink of the whole table or
list. There is no right delimiter. A condition list is a table with one column
and no delimiter at all, and its baseline is that of its first row.

### Scripts, delimiters and roots

In the blocks below $a$ is the axis height, $s$ the size and $u$ the units per
em. Lengths are 26.6; only the height that a glyph is chosen by is in design
units.

**The kern of a superscript** is the smaller of two sums, one at the height of
the bottom of the exponent's ink and one at the height of the top of the base's
ink. Each adds the top right kern of the last glyph of the base at that height
and the bottom left kern of the first glyph of the exponent at that height less
the shift, all measured after the shift is rounded. Each side looks the height
up in its own design units, rounded to the nearest one with ties up, and is
converted at its own size; a side that is not a glyph, or whose glyph has no
kerns, counts 0. A height is measured from the baseline of the glyph itself,
which for a delimiter that is centered on the axis is not that of the base.

**Subscripts.** A subscript moves down by the largest of `subscriptShiftDown`,
its ink ascent less `subscriptTopMax` and, only for a base that is a box, the
ink descent of the base plus `subscriptBaselineDropMin`. Where the base has a
superscript too, the ink of the two is at least `subSuperscriptGapMin` apart:
first the superscript moves up, until the bottom of its ink is
`superscriptBottomMaxWithSubscript` high, and then the subscript moves down by
what is still missing. Each shift is rounded up to a whole pixel after that. A
subscript stands at the width of the base, without the italic correction of its
last glyph, plus a kern. This is again the smaller of two sums, of the bottom
right kern of the base and the top left kern of the subscript, one at the
height of the top of the subscript's ink and one at the height of the bottom of
the base's ink. A base with scripts is as wide as the farthest right end of the
base and of each script, and `spaceAfterScript` once.

**Delimiters.** The height that a pair of delimiters asks for is

```text
h    = max(Ua - a, Ud + a)          Ua, Ud: the largest ink ascent and descent of the content, stretchy items left out
D    = ceil(2 * h * u / s)
need = max(ceil(901 * D / 1000), D - floor(u / 2))
```

The first of these that is at least `need` high is taken: the base glyph by its
ink; the first variant by its advance; a valid [assembly](#stretched-glyphs)
with `need` as its target. If none is, it is the assembly with the most parts
or, when this is no higher than the largest variant, that variant; where there
is no variant, the base glyph takes its place. Both delimiters of a pair use the
same `need`. Each one, the base glyph included, is centered on the axis by its
ink: it moves by half of the difference between $2a$ and the sum of the top and
the bottom of its ink, rounded to the nearest whole pixel.
`delimitedSubFormulaMinHeight` is not read.

**Roots.** A radical sign is chosen in the same way, but without a tolerance:

```text
t    = radicalRuleThickness
g    = radicalDisplayStyleVerticalGap in display style, radicalVerticalGap in compact style
need = asc + desc + g + t           asc, desc: the ink of the radicand
e    = max(0, H - need)             H: the ink height of the sign that was chosen
top  = asc + g + floor(e / 2) + t   the top of the sign above the baseline of the radicand
```

- `g + t` is added in design units and converted once. To choose the sign,
  `need` is converted to design units and rounded up.
- The sign stands with the top of its ink at `top`, its baseline shift rounded
  up to a whole pixel; from here on `top` is where the ink then ends. The
  overbar has its top there and the thickness `t`. It reaches from $1/4$ pixel
  inside the sign to the end of the radicand, the italic correction of its last
  item included.
- The box ends `radicalExtraAscender` above `top`, or at the top of the
  degree's ink where that is higher, and below at the larger of `desc` and
  `H - top`. It is as wide as the overbar or the degree reaches.
- A degree starts at max(0, `radicalKernBeforeDegree`), and the sign follows it
  after max(−width of the degree, `radicalKernAfterDegree`), where the width
  holds the italic correction of the last item of the degree. The bottom of the
  degree's ink is `radicalDegreeBottomRaisePercent` of `H` above the bottom of
  the sign; its baseline is then rounded up to a whole pixel.

### Stretched glyphs

A glyph that no variant makes high enough is assembled from parts. All of this
is in design units and integers. A part is $(start, end, adv, ext)$, $o_{min}$
is `minConnectorOverlap`, and the target $T$ is the `need` of a [delimiter or a
root](#scripts-delimiters-and-roots).

```text
cap(p,q) = min(p.end, q.start, p.adv, q.adv)     lo(p,q) = min(omin, cap(p,q))
B  = sum over the extenders of adv - lo(p,p)
A0 = advances without the extenders - their lo    A1 = advances with each part once - their lo
r  = 0 if there are other parts and T <= A0; else 1 if T <= A1; else 1 + ceil((T - A1)/B)
rcap = floor((largest number of parts - number of other parts) / number of extenders)
       r > rcap: r = rcap, and the assembly is short
N  = number of parts used; S0 = their advances; o = max(omin, floor((S0 - T)/(N - 1))), or 0 if N = 1
joint k overlaps o_k = min(o, cap_k); y_0 = 0; y_{k+1} = y_k + adv_k - o_k; height H = last y + its adv
```

- The assembly is valid when it has an extender, every advance is positive,
  `B > 0` and `rcap >= 1`. The largest number of parts of one sign is 1,024.
  The validity condition of MathML Core is not used: it also
  asks the outer ends of the end parts for connectors, which OpenType says are
  0, and rejects 19 of 20 assemblies of the fonts that were measured.
- An assembly that is not valid, or that is short and no higher than the
  largest variant, gives way to that variant. Where there is none, the base
  glyph takes its place, with the height of its ink.
- A connector shorter than the minimum overlap, also one of length 0, still
  joins; that joint overlaps by its cap.
- $y_k$ is the height of the bottom of the ink of part $k$ above the bottom of
  the whole, so its baseline is at fx($y_k$, $s$, $u$) less the bottom of its
  ink. The whole is as wide as the widest advance, its ascent is fx($H$, $s$,
  $u$) and its descent 0; then it is placed as `delimiter_size` or
  `radical_excess` says.
- To draw it, neighbouring parts are cut at the middle of their overlap, and all
  parts are filled once as one path. The first part begins and the last one ends
  where its own ink does, which can be $1/64$ pixel off the height of the whole.
  Uncut parts would cover the antialiased edges twice, and separate glyph
  commands would round each baseline to a pixel and leave gaps.

With A = (0,100,400), (100,100,300,ext), (100,0,400) and $o_{min}$ = 20, where
A0 = 780, A1 = 1060 and B = 280:

| Input | r | o | Height |
| --- | --- | --- | --- |
| A, T = 1500 | 3 | 50 | 1500, with the parts at 0, 350, 600, 850 and 1100 |
| A, T = 700 | 0 | 100 | 700 |
| A, T = 0 | 0 | 800, and 100 at the joint | 700 |
| A, T = 1,000,000, at most 8 parts | 6 | 20 | 2460, short |
| (0,0,500), (0,0,200,ext), (0,0,500), $o_{min}$ = 50, T = 1500 | 3 | 50, and 0 at the joints | 1600 |
| (0,80,300), (120,120,200,ext), (80,80,500), (120,120,200,ext), (80,0,300), $o_{min}$ = 40, T = 2000 | 4 | 70 | 2000 |
| (50,50,300,ext) alone, $o_{min}$ = 20, T = 250 | 1 | 0 | 300 |

### Operators

The spaces are kosmo's own table, in $1/18$ em. A character that is not in it
is an ordinary item without space.

| Characters | Form | Left, right |
| --- | --- | --- |
| `+` − ± ∧ ∨ | Infix | 4, 4 |
| − ¬ | Prefix | 0, 0 |
| × ⋅ | Infix | 3, 3 |
| `=` ≠ `<` ≤ `>` ≥ ≈ | Infix | 5, 5 |
| `,` | Infix | 0, 3 |
| `(` `{` and the left bar | Prefix, stretchy | 0, 0 |
| `)` and the right bar | Postfix, stretchy | 0, 0 |
| ⋯ | Ordinary | 0, 0 |
| Function application (U+2061), not drawn | Infix | 0, 0 |
| Invisible times (U+2062), not drawn | Infix | 0, 0; beside an upright name of two or more letters 3 in all, also in scripts and when the name has a script |

### Layout interface

```rust
// kosmo-math-layout
/// `previous` is an earlier result for the same place, laid out with the same metrics. What has not changed is
/// reused; the result does not depend on it.
pub fn layout(
    tree: &PresentationTree,
    sizes: MathSizes,
    metrics: &mut dyn MathMetrics,
    previous: Option<&MathBoxes>,
) -> Result<MathBoxes, TooLarge>;
/// The formulas of a result in one width: those that are wider are broken into lines, and all are set smaller
/// when that is not enough. `previous` has an earlier result for each of the first ones, of any width.
pub fn fit(
    trees: &[&PresentationTree],
    sizes: MathSizes,
    width: Fx,
    metrics: &mut dyn MathMetrics,
    previous: &[&MathBoxes],
) -> Result<Fitted, TooLarge>;
pub struct Fitted { pub formulas: Vec<MathBoxes>, pub is_smaller: bool, pub is_wider: bool }
/// Points are relative to the top left corner of the formula, y down.
impl MathBoxes {
    pub fn size(&self) -> Size;
    pub fn baseline(&self) -> Fx;
    pub fn caret(&self, at: Position) -> Option<Rect>;               // exactly one for every cursor position
    pub fn hit(&self, point: Point) -> Position;                     // defined for every point
    pub fn selection(&self, fragment: Fragment) -> Vec<Rect>;
    pub fn vertical(&self, from: Position, x: Fx, up: bool) -> Option<Position>; // `None`: out of the formula
    pub fn boxes_of(&self, origin: &Origin) -> Vec<Rect>;
    pub fn origin_at(&self, point: Point) -> Option<Origin>;
    pub fn draws(&self) -> &[MathDraw];                              // what to draw, in order
    pub fn missing_glyphs(&self) -> usize;                           // the glyphs drawn as `.notdef`
    pub fn breaks(&self) -> usize;                                   // the places where a line ends and one more starts
    pub fn text(&self) -> String;                                    // all of the above as text, for goldens
}
#[non_exhaustive]
pub enum MathDraw {
    Glyph { glyph: MathGlyph, size: Fx, origin: Point, ink: Ink },   // `origin` is on the baseline
    Rule { rect: Rect, ink: Ink },                                   // fraction lines, overbars and underlines
    Assembly { pieces: Vec<AssemblyPiece>, size: Fx, ink: Ink },     // one path, filled once
    Hole { rect: Rect },                                             // the frame of an empty slot
}
/// One part of a stretched glyph, kept between the two heights.
pub struct AssemblyPiece { pub glyph: MathGlyph, pub origin: Point, pub top: Fx, pub bottom: Fx }
pub enum Ink { Text, Secondary, Error }                              // the control maps it to a color token
/// A glyph as the metrics name it: `font` 0 is the math font, 1 the fallback.
pub struct MathGlyph { pub font: u8, pub id: u16, pub missing: bool }

/// Metrics of the math font, in design units. Tests use synthetic metrics.
pub trait MathMetrics {
    fn units_per_em(&self, font: u8) -> u16;                         // the constants are in those of font 0
    fn constant(&self, constant: MathConstant) -> i32;
    fn x_height(&self) -> i32;
    fn glyph(&self, c: char, level: u8) -> MathGlyph;                // fallback and script alternates applied
    fn advance(&self, glyph: MathGlyph) -> i32;
    fn italics_correction(&self, glyph: MathGlyph) -> i32;
    fn kern(&self, glyph: MathGlyph, corner: Corner, height: i32) -> i32;
    fn variants(&self, glyph: MathGlyph, out: &mut Vec<Variant>);    // replaces what `out` holds
    fn assembly(&self, glyph: MathGlyph, out: &mut Vec<Part>);       // the same
    fn min_connector_overlap(&self) -> i32;
    fn ink(&mut self, glyph: MathGlyph, size: Fx) -> Rect;           // the bounds of the outline, already 26.6
}
```

- `kosmo-math-controls` wraps the math font of `kosmo-text` in a type of its
  own, implements `MathMetrics` for it, and turns `MathDraw` into display list
  commands: glyph runs, rectangles, and one filled path for each assembly.
  Drawing has no access to the font set, so the paths are made while measuring
  and kept with `MathBoxes` as the boxes of the leaf.
- `MathBoxes` keeps the tree and the sizes it was made from, which tell the
  [unchanged parts](#laying-out-again). Among results laid out with the same
  metrics, whichever is given as `previous`, or none, the result is the same
  byte for byte.
- The ink bounds of a glyph are the smallest box around all control points of
  its outline at that size, without hinting. The points are multiples of $1/64$
  pixel ([glyphs](#glyphs)), so the bounds need no floating point and are equal
  on every host. Only math typesetting reads them; the layout of text reads
  advances and line metrics, never outlines.
- `MathConstant` lists the constants that the rules above read, not all 56 of
  the MATH table.
- Up and Down in a formula ask `vertical` first and keep the x coordinate
  through consecutive presses; any other key clears it. When it answers `None`,
  the control leaves the key unhandled, and with Down the calculator selects an
  entry of its history; neither key ever brings an old line back into the input.
  Pointing at a formula comes later. The accessibility hook is the AccessKit
  tree that [accessibility](#accessibility) describes.
- `layout` answers `TooLarge` for a tree with more than 8,192 nodes, for one
  that needs more than 65,536 glyphs, and for one that is deeper than 64, as a
  result of kalyx may be. In the depth of a node, each fraction, root and script
  around it counts one, but a script does not count for its base. So does each
  piecewise table and each pair of brackets or bars around it, but for
  presentation brackets, and each prefix − or ¬ whose operand it belongs to. The
  operand ends where the editing structure ends it, at the next sign between two
  operands but a typed `^`, and at a missing operator. A pair of brackets is one
  operand with all that is in it, and so is a function with its brackets; a left
  bracket without a partner holds nothing together. The parts of an assembled
  sign are glyphs too. `fit` also answers it for a formula that reaches $2^{18}$
  pixels to the right or down, where its parts would be drawn over each other.
  The result view and the read-only formula control then leave parts of what is
  long out. When that does not help, the control draws one line of the linear
  text, cut at the width, and the result view the text of that part of the
  result, broken into lines. The formula editing control leaves nothing out and
  draws one line of text, moved so that the cursor is seen.

### Cursors, selections and points

A line of a formula is what stands side by side on one baseline: the items of a
row, those of the rows in it, and the base of a script. A numerator, an
exponent, a radicand, a cell and a condition of a list each have a line of their
own, and a formula that is [broken](#lines-of-a-long-formula) has several. The list has none: a cursor at an end of it is that of the condition there,
even when the `and(` or the `)` of the list is in between. A point there and the
way up or down lead to the position in the condition.

- **`caret`.** A cursor has no width. It is one em of the size of its line high,
  from fx(3, $s$, 4) above the baseline on. Between two items it stands in the
  middle between the right end of the outermost node with a source that ends
  there and the left end of the outermost one that starts there; at the ends of
  a line it stands at its ends. Beside a hole it stands to the left of the first
  one, on the line of that hole. Between a base and its exponent it stands at
  the right end of the base, without the italic correction. Inside a number, a
  name or a sign of several items it stands between two glyphs when there is one
  for each item, and otherwise at an equal part of the width, rounded down.
- After a root or a table, and after what follows it in the row, a cursor stands
  at least $1/18$ em to the right of those at the ends of all its slots. Nothing
  is drawn after the last slot, so otherwise two cursors would be the same line,
  or in the middle row of a table one a pixel or two lower, and nobody could see
  whether a character goes into the slot. What is drawn after a root or a table
  is wider than that, but typed spaces take nothing.
- In a tree that was read from a line of text, a position between two characters
  that are not drawn, such as inside `sqrt(`, has no cursor.
- Where a formula is broken, the position between two nodes on different lines
  has its cursor at the end of the first of these lines.
- **`hit`** answers the cursor with the shortest distance to the point, as a
  line of its height. Of two that are as close it takes the one whose middle is
  closer in height, and then the first in reading order. So the middle of a
  cursor leads back to its position, or to the first one that has this cursor:
  typed spaces take no width where no gap is.
- **`vertical`** first enters what is right beside the cursor: a fraction, a
  root, a script or a table with a slot whose baseline is on that side. A script
  is beside the cursor between it and its base and after it, not before the
  base. If there is none, it goes outwards from the slot of the cursor. At each
  level it takes another slot of the same template on that side, and then the
  line around the template if this is on that side. The conditions of a list are
  the slots of one template. Before it leaves a formula that is broken, it takes
  another of its lines on that side. A degree and its radicand are not above each other.
  The side goes by the baseline of the line that the cursor comes from, at every
  level. Of several lines of one template the one
  with the closest baseline counts, and of its positions the one closest to `x`,
  the left one of two. With a template on each side of the cursor, each has such
  a position, and the one closer to `x` counts, again the left one of two. The
  formula is never searched for the closest line as a whole: from the end of
  $1/2 + x$ the cursor would jump far into the numerator, and would hardly ever
  leave the formula.
- **`selection`** gives one rectangle for each line with some of the items. It
  reaches from the cursor at one end to that at the other, or as far as the
  nodes do, and is as high as the nodes and a cursor. Of a base with scripts
  that is selected without the base only the scripts count, and a number of
  which a part is selected counts in its whole height. The items of one block
  are on one line unless the formula is broken; otherwise only a tree that was
  read from a line of text gives more than one rectangle.
- **`boxes_of`** gives the boxes of the nodes with this origin, as wide as the
  node and as high as its ink. Where a row and a node in it have the same
  origin, it is that of the row; every hole at one position has its own box. A
  node that is broken has a box on each of its lines.
- **`origin_at`** answers the innermost node at the point, and of two that lie
  over each other, as an exponent with a negative kern does over its base, the
  one that is drawn later. On a part without a source it is the node around it,
  and between two lines of a formula it is the formula.
- **What is selected in a result** is named by a source, not by a node or a place on
  the screen, so it stays what it is when the formula is broken into other lines, set
  in another size or partly left out. `boxes_of` gives the ground behind it. A step to
  the part beside it goes to the box of that part and asks `origin_at` what is there:
  the part itself, or one in it. A node without room, such as the invisible sign of a
  product or typed spaces, has an empty box in which nothing is found, so the step goes
  on to the next one.

### Laying out again

After a change most of a formula is as it was. `layout` compares the new tree
with the one of `previous` and computes no shape a second time that it finds
there. This follows from the rules above: the shape of a node, which is its
width and its ink, where its parts are in it and what they draw, depends on the
node, on the nodes below it, on its style and on the sizes. Two kinds of nodes
in a row depend also on what is beside them: a sign that grows, and a row or an
error mark that gives way to its nodes, since these can begin or end with a
node that is not drawn, such as a typed space.

- Two nodes are the same when they are of the same kind and content, in the same
  style, and have the same nodes below them. Origins are not compared, but the
  result has those of the new tree.
- The comparison starts at the two roots. Of two nodes that are alike but for
  what is below them, the slots are compared one with the other. In a row these
  are the nodes that stand in it, so rows and error marks that give way to their
  nodes do not count. When both rows have as many, each is compared with the one
  in its place, and otherwise from both ends as far as they are the same.
- A row in a slot is compared by its nodes also with a single node that stood in
  the slot, and an error mark around a slot by what it is around. So the first
  sign after a large fraction, or an error in it, does not cost the fraction.
- The two kinds that depend on what is beside them belong to their row, and so
  do the lines of the marks. They get their shape anew when anything in the row
  is new.
- With other sizes nothing is the same. The font is not part of the boxes, so
  after a change of the font the caller gives no earlier result.
- In another width everything is the same, since a formula is broken after it is
  laid out.

After a change of one leaf this computes the leaf, the nodes around it and, in
the rows around it, the signs that grow and the rows and marks that give way.
The count of `MathBoxes::work` of the nodes that were laid out leaves out these
signs, rows and marks, since they come with their row. The comparison looks at
each node of the new tree once, and up to three times where the number of nodes
in a row has changed.

## Completion and cancellation

kalyx's command contract leaves the order of a cancel request and a stop
report to the job service. kosmo's job layer decides it by seven rules:

1. Only one state machine, in the pure core of the job layer, changes a job's
   state. Cancel requests, completion reports, `DeadlineExceeded` and stop
   reports are events applied one at a time in order of arrival; the first
   applied is accepted first. A one-request job completes when its request
   ends; a job of several requests when all have run or it stopped by kalyx's
   rule for a job of several requests. One request's result is not the job's
   completion.
2. On an accepted cancel request, a queued job, which has not started as far as
   the job layer knows, goes directly to `cancelled`: a backend that has not
   started it stops it before its first request, and whatever it reports for
   the job is discarded. A queued job that [changes the
   context](#encodings-and-committed-changes-in-reports) is the exception,
   because it may already have committed its change: it goes to
   `cancel_requested` like a running job. A running job goes to
   `cancel_requested`, and only then is its `CancelFlag` set, so kalyx's
   `Cancelled` always follows `cancel_requested`. Acceptance and terminal state
   are reported separately. A cancellation cannot be withdrawn.
3. A job in `cancel_requested` that receives any completion or stop report
   becomes `cancelled`; the report's lines and results are discarded. Its
   terminal record still holds the stop reason, and with it the mark of a
   forced stop; the mark belongs to the record and is not a delivered line. It
   also holds the context version after a change that was committed, which the
   cancellation does not take back.
4. A job whose completion is accepted first ends as Table 1 of kalyx's
   command contract and its rule for a job of several requests give; a later
   cancel request is answered "already terminal".
5. A passed deadline ends a job without an accepted cancel request in
   `resource_exhausted`, and one in `cancel_requested` in `cancelled`.
6. Every job has exactly one terminal state, which is absorbing, and its report
   is delivered exactly once, except that nothing is delivered for the jobs of
   a session that was [closed](#requests-groups-and-sessions). Cancelling a
   session applies one cancel request to each job of the session that is not
   terminal.
7. Tests order these events with a controllable backend and injected probes,
   never with sleeps or the wall clock.

## Host job layer

In the first release the job layer's backend is a protocol stub on the host:
a host stub in `kosmo-jobs` that runs jobs on one worker thread, and a kalyx
runner in `kosmo-math-kalyx` that executes a job's requests with kalyx.

### Pure core and shell

- The pure core is a module of `kosmo-jobs`, not a separate crate. It has no
  threads, channels, clock reads, input or output, interior mutability or
  kalyx types.
- It holds the bounded job table, the state machine, the terminal function, the
  race rule, the bounds and session cancellation. It is a step function: inputs
  are submit, for one job or a whole group, cancel, cancel session, close
  session, a report and take; outputs are the new state, commands to the shell
  (hand a job to the backend, set a cancel handle) and events for the
  submitter. Order depends only on input order, so bounded exhaustive
  enumeration needs no threads.
- The shell is the API on the job-layer thread (`submit`, `submit_group`,
  `cancel`, `cancel_session`, `close_session`, `poll`, `wait`, `shutdown`) and
  the host implementations of the ports. The host stub's worker thread and its
  two channels belong to the shell.
- The boundary check works per crate, not per module, so review checks that
  the core module stays pure.

### Host stub

The core hands a job to the backend in the same step in which it accepts it,
sets no bound on running jobs and assumes no report order. The host stub is
generic over the runner port and has a single worker thread, which runs one
job at a time in the order it receives them.

- **Worker thread.** The stub creates the worker when it is constructed, with
  `std::thread::Builder`, a fixed name and an explicit stack size, given in
  the [job layer](features/framework/job-layer.md#host-stub). If the worker cannot be created,
  constructing the job layer returns an error; nothing panics.
- **Channels.** Jobs reach the worker through a dispatch channel,
  `sync_channel(MAX_LIVE_JOBS)`. Every job in it is live, and live jobs never
  exceed `MAX_LIVE_JOBS`, so dispatch never blocks. When the notices of [closed
  sessions](#requests-groups-and-sessions) use this channel too, it is made
  larger, so that it still keeps room for `MAX_LIVE_JOBS` jobs. Reports return
  through `sync_channel(2 * MAX_LIVE_JOBS)`. A live job sends at most two
  reports and keeps its slot until `Finished`, so no report blocks either.
- **Reports.** The backend reports `Started` for every job that starts and
  exactly one `Finished` for every job it receives, carrying each request's
  report and the stop that the backend saw, as
  [protocol stub types](#protocol-stub-types) describes. A job that never
  starts (see worker death below) gets only `Finished`, and the core handles
  it the same way.
- **Runner calls.** The runner's `prepare` is called on the job-layer thread
  and its run call only on the worker thread; the port's shape is in the
  [job layer](features/framework/job-layer.md#ports).
- **Order.** Jobs complete one at a time, in submission order. A test with
  several jobs that only submits them and then waits for each to reach its
  terminal state in turn has a determined result without gates. Events
  interleaved with a running job, namely cancellation, session cancellation and
  advances of the fake clock, are still ordered through gates: the controllable
  backend's gates and probes or, on the host stub, handshakes with a test
  runner, a gate at a reading of a fake clock that the runner reads on the
  worker thread, or test gates around the stub. So are cases that need another
  completion order: both completion orders of an old and a new job of one
  region, and late and early results. The test gates around the host stub that
  the [resubmitted input](features/framework/resubmitted-input.md) example uses
  are two layers that use only the public ports: a runner on the worker thread
  that wraps the stub's runner and makes a chosen job wait before that runner
  gets it, and a backend that wraps the stub and holds a chosen job's `Finished`
  until the test releases it, so that the job layer sees the jobs finish in
  another order than the worker ran them. No test sleeps or reads the wall
  clock, and the core and the stub do not change for tests.
- **Cancellation before the first request.** When the core accepts a cancel
  request, the shell sets the job's cancel handle. The worker takes a job that
  is still in the dispatch channel as usual, reports `Started` and hands it to
  the runner; the runner finds the flag before the first request and reports a
  `Finished` with no request reports and the stop reason "cancelled", without
  running a request. A job that the worker has already taken, but whose
  `Started` the core has not handled, stops at the runner's next check of the
  flag: before its first request when the flag was set before that check. These
  jobs had not started as far as the core knows, so it ended them `cancelled`
  when it accepted the cancellation, and it discards whatever their backend
  reports for them; one that changes the context ends only [with its
  report](#encodings-and-committed-changes-in-reports).
- **Deadline while queued.** A job's absolute deadline is fixed when `submit`
  accepts it; time keeps passing while the job waits in the dispatch channel.
  A job already past its deadline when the worker takes it is found by the
  runner before its first request and ends `resource_exhausted`.
- **Worker death.** The worker holds a report guard for its current job. If
  the thread ends before reporting that job's `Finished`, unwinding from a
  panic included, the guard's `Drop` sends a `Finished` for the job with no
  request reports and the stop reason "backend internal error". On the
  job-layer thread the stub keeps the set of jobs handed to the worker whose
  `Finished` has not arrived; once the report channel is disconnected, it
  reports the same `Finished` for each of them. Every job submitted
  afterwards, including one whose dispatch fails, joins that set and gets the
  same `Finished` at once. No rejection kind is added; the job layer has to
  be rebuilt to run jobs again. Every received job thus gets exactly one
  `Finished`, and no live job stays taken.
- **Shutdown**, also on `Drop`: cancel every job that is not terminal and set
  its cancel handle, then drop the dispatch sender. The worker hands each
  remaining job to the runner, which stops it before its first request, and
  then exits; the stub joins it and does not re-raise a panic returned by
  `join`. Tests can read the number of live threads, which is 0 after
  shutdown. The public API has no thread or channel types.
- **Progress.** The worker takes its next job by itself, without waiting for
  the job-layer thread. Results are still delivered only when the job-layer
  thread calls `poll` or `wait`. The framework's event loop calls `poll` once
  in every round, and while a job that it submitted has not delivered its
  terminal state, each wait ends at most `JOB_POLL_INTERVAL`, 16 ms, after the
  round's clock reading. A report is thus taken in the round after it arrives,
  as [job reports](#job-reports) describes.
- **Memory.** Line bytes move with the reports as `Vec<u8>`; nothing is shared.
  kalyx terms, `Outcome` and `Context` stay on the worker thread and are freed
  when a request ends, except what a session of kalyx holds: it lives on the
  worker thread until its `SessionId` is
  [closed](#requests-groups-and-sessions). Delivered lines and value encodings
  belong to the submitter. On the host the stub bounds neither real memory nor
  CPU time, a limit that the [job
  layer](features/framework/job-layer.md#limits) states. The representative
  workload is the derivative example of the [first integration
  target](scope.md#first-integration-target). kalyx 0.2.0's resource profile
  measured a stack of at most 10,944 bytes and a largest heap peak of 966,792
  bytes among its cases, which run under kalyx's default limits or tighter
  ones, as measurements, not bounds.

### Cancellation and deadlines

- Cancellation goes through kalyx's `CancelFlag`, deadlines through an
  injected clock. The core reads no clock; tests inject a shared fake clock
  and order events with injected gates and probe handshakes.
- `kosmo-jobs` depends neither on kalyx nor on `kosmo-math-kalyx`, a higher
  layer. It defines the runner port, provisionally `JobRunner`, which the kalyx
  runner in `kosmo-math-kalyx` implements, so the runner holds each job's
  `CancelFlag`:
  - Before handing a job to the stub, the shell calls the runner's
    `prepare(id)` on the job-layer thread and gets an opaque handle owned by
    kosmo, provisionally `CancelHandle`: `Send`, cloneable, with setting as its
    only operation and no kalyx type. The runner creates and keeps a kalyx
    `CancelFlag` for the job; setting the handle sets it.
  - A work item is a `JobRequest` plus its `CancelHandle`, with no kalyx type;
    `JobRequest` has no cancellation field. The shell sets the handle when it
    executes the core's command, which the core issues only after accepting a
    cancel request.
  - The runner builds each request's `Context` with that flag on the worker
    thread. Within a request kalyx checks cancellation, then the deadline, at
    its charge points; between requests, and before the first, the runner
    checks the flag and then the deadline.
  - How handles map to flags, and the shapes of `prepare` on the job-layer
    thread and of the run call on the worker thread (for example whether the
    runner is `Sync`, or is split per job), are given in the
    [job layer](features/framework/job-layer.md#ports). The runner need not
    support two runs at once. This
    division stays.
- The job layer is built with an injected monotonic clock port: `u64`
  nanoseconds, the unit of kalyx's `Clock`, `Send` and forkable. The stub and
  the runner on the worker thread each hold a fork. `submit` reads it once on
  acceptance and writes the time limit into the request as an absolute
  deadline reading. Each request's context is
  `Context::with_observers(limits, job clock fork, job flag clone).with_deadline(job deadline)`,
  the first of the two ways kalyx's command contract gives.

### Bounds

| Bound | Value | Rule |
| --- | --- | --- |
| `MAX_LIVE_JOBS` | 8 per job-layer instance | Live: queued, running, `cancel_requested`, terminal but not taken, or `Finished` not yet returned by the backend |
| `MAX_REQUESTS_PER_JOB` | 4 | The most requests in one job |

- Jobs in the host stub's dispatch channel are live.
- Terminal states awaiting delivery never outnumber live jobs: a delivery slot
  is reserved on acceptance, so delivery never blocks and no terminal state is
  lost; only those of a closed session are dropped.
- A submission that would bring the live jobs above `MAX_LIVE_JOBS`, a group
  counted with all of its jobs, gets a distinct rejection, "full", with the
  current number of live jobs; no job is created, no identity used, nothing
  blocks or is evicted.
- Job and session identities are `u64` counters, never reused and never
  wrapping; exhaustion is rejected.
- kalyx charges every line's bytes and the job layer does not truncate again.
  The encoding of a value counts towards the same `max_output_bytes` as its
  line, so pending lines and encodings together are at most
  $8 \times 4 \times m$ bytes, where $m$ is the largest of 65,536 and every
  request's `max_output_bytes`; under kosmo's default limits this is 2 MiB.
- The values 8 and 4 are part of this design.
- Fallback line: when the error line of an `Err` outcome fails under the
  request's context, kalyx's contract has the host write it again under
  `Context::new(Limits::new(), CancelFlag::new())`, with kalyx's default
  limits, a fresh flag and no deadline, and `Context::new` builds a real clock.
  The kalyx runner writes the fallback line under
  `Context::with_observers(Limits::new(), job clock fork, new CancelFlag)`
  without a deadline: limits, flag and deadline as in the contract, but no
  real clock, so `kosmo-math-kalyx` stays a core library.

### Protocol stub types

- The backend port, provisionally `JobBackend` (`submit`, `cancel(id)`, taking
  reports), the runner port and their types are in `kosmo-jobs`, with no kalyx,
  krepi or thread types.
- A request, provisionally `JobRequest`, is `#[non_exhaustive]` and built with
  a constructor. It holds the job identity, the session, the
  [operation](features/framework/job-layer.md#protocol-stub-fields) (an
  `#[non_exhaustive]` enum), the variable, which some operations read, the
  linear text, the ordered [operands](#requests-groups-and-sessions) of the
  operations that take some, `Versions { source, context, settings }` from
  `kosmo-math-model`, nine-field limits, and the job deadline. The limits
  default to kosmo's own: `max_work` 1,000,000, and the other eight as in kalyx
  0.2.0's `Limits::new()`. The cancel flag is not in it; the work item carries
  the handle.
- Reports are `Started(id)` and `Finished(id, request reports, stop)`. The stop
  is the one the backend saw: a cancellation or a passed deadline between
  requests, a forced stop or an exhausted CPU budget within a request, which
  leaves that request without a report, or a backend internal error. A request
  report holds the outcome kind (Value, State, Fault, ResourceLimit, Cancelled,
  DeadlineExceeded), an error class from a kosmo enum that includes a failed
  `serialize`, the output line's bytes, the three version numbers that the
  outcome echoed and, where they exist, the value's encoding with the version
  of the engine, the context version after a change and the step that stopped a
  replay ([encodings and committed
  changes](#encodings-and-committed-changes-in-reports)).
- What is shown comes only from output lines, which the submitter parses with
  the display model.
- There is no settings field; the kalyx runner always passes `Settings::new()`.
- All conversion into kalyx types is in the kalyx runner, which builds
  `Request` and `Context` on the worker thread and keeps kalyx's sessions
  there; kalyx terms and sessions never leave it.
- A resource scope has no field yet; it will be a new field with a default.

| kalyx `Request` field | Filled from |
| --- | --- |
| `operation` | The operation by kalyx's name, such as `eval` or `roots`: one of those that the job layer names, to which later operations are added; no other name can be submitted. `restore` is carried out by the runner and never becomes a kalyx request |
| `variable` | `variable`, unchanged; kalyx judges it if the operation reads it |
| `operands` | The operands, unchanged and in the order of the request; empty for an operation on the input alone |
| `input` | The linear text, unchanged; mapping ranges back, those of operands included, stays with the submitter |
| `input_version` | `versions.source`, unchanged, checked against the echo |
| `context_version` | `versions.context`, which the runner translates into the version of the kalyx session and checks against the echo; 0 without a session |
| `settings` | Always `Settings::new()`, the only value kalyx 0.2.0 can build |
| `settings_version` | `versions.settings`, unchanged, checked against the echo |

The job identity stays in the job layer, and the session reaches the runner
only as the key under which it keeps the kalyx session; the limits go into the
context's `Limits`, the deadline into `with_deadline`, and the flag is the
context's probe, held by the runner.

### Requests, groups and sessions

```rust
// kosmo-jobs
pub struct Operand { /* role, text */ }
impl Operand {
    pub fn new(role: impl Into<String>, text: impl Into<String>) -> Operand;
    pub fn role(&self) -> &str;                                      // kalyx's name of the operand
    pub fn text(&self) -> &str;
}
impl Request {
    pub fn with_operand(self, operand: Operand) -> Request;
    pub fn operands(&self) -> &[Operand];                            // empty for an operation on the input alone
    pub fn restore(steps: Vec<Request>) -> Request;                  // the operation `Restore`
    pub fn steps(&self) -> &[Request];                               // empty for every other operation
}
impl Operation { pub const fn changes_context(self) -> bool; }       // assign, define, delete a name, clear, restore
impl Submission { pub fn without_context(self) -> Submission; }      // runs outside the session; the default is inside
impl JobRequest { pub fn uses_context(&self) -> bool; }

impl<B: JobBackend> JobLayer<B> {
    /// Accepts every submission, with consecutive identities in the given order, or none.
    pub fn submit_group(&mut self, group: Vec<Submission>) -> Result<Vec<JobId>, Rejected>;
    pub fn close_session(&mut self, session: SessionId) -> CancelCount;
}
pub trait JobBackend { /* … */ fn close_session(&mut self, _session: SessionId) {} }
pub trait JobRunner<T> { /* … */ fn close_session(&mut self, _session: SessionId) {} }
```

- **Operands** go to kalyx in the order they were added. Position 0 of an error
  is `input` and position $k$ the $k$-th operand, which the submitter maps back
  to a slot or a command argument. The number of digits of an approximation is
  the operand `precision`. Later options are new roles or new fields with
  defaults.
- `Operation::name()` answers `restore` for a replay. It is not a command of
  kalyx: the runner carries it out itself, and the name appears in records
  only.
- **Groups.** The free places and the identities left are counted before any
  job is created. A refusal, `Full { live }` or `Exhausted`, uses no identity,
  reads no clock and changes no job. The clock is read once for the whole
  group. A group of one job behaves as `submit`, and an empty group gives an
  empty list.
- **Sessions.** kalyx sessions cannot leave their thread, so the runner keeps
  one for each `SessionId` on the worker thread and creates it when it is first
  used. Each Scratchpad has its own, and two pages do not see each other's
  names. The runner keeps kosmo's context version beside the version of the
  kalyx session and translates between them, because a replayed session counts
  from its own start. A request whose context version is not the one the runner
  has is not executed and is reported as kalyx's `StaleEnvironment`.
- A job holds at most one request that changes the context: its requests share
  one set of versions, so a second would always be out of date. Deleting,
  clearing and listing names are jobs too, through `session-clear` and
  `session-vars` of kalyx, and are answered by output lines; the interface
  never touches a session. Clearing the variables removes every binding,
  functions included. kosmo does not rely on it to clear the assumptions of a
  session.
- A job with `without_context` runs without a session: its context version is
  not checked, and the report echoes the one it was given.
- **Closing** a session cancels all of its jobs that have not ended, then frees
  it on the worker thread after them; later submissions to it get the new
  rejection `Rejected::Closed`. The notice takes no place of a live job and
  does not block: when the dispatch channel has no room for it beside the jobs,
  it stays on the job-layer thread and is sent at a later `poll`. Nobody takes
  the terminal states of a closed session: the job layer drops them, `poll` no
  longer returns its jobs, `take` and `wait` answer `None` for them, and each
  job frees its place when its `Finished` arrives. Closing a session with one
  running and one queued job answers one queued and one asked to stop, and
  after both `Finished` reports no job is live. The application's port forgets
  the terminal states it was still waiting for, or the rounds would go on
  polling for them.
- When the worker thread has ended abnormally, its sessions are gone with it,
  and every later submission is reported as a backend internal error until the
  job layer is built again.

### Encodings and committed changes in reports

```rust
impl RequestReport {
    pub fn with_encoding(self, encoding: ValueEncoding) -> RequestReport;
    pub fn with_context_after(self, version: ContextVersion) -> RequestReport;
    pub fn with_failed_step(self, step: usize) -> RequestReport;     // `Restore` only: the step that stopped it
}
/// The canonical encoding of a value and the version of the engine that wrote it.
#[non_exhaustive]
pub struct ValueEncoding { pub bytes: Vec<u8>, pub engine: EngineVersion }
impl ValueEncoding { pub fn new(bytes: Vec<u8>, engine: EngineVersion) -> ValueEncoding; }
/// The three version numbers of the engine, as the engine itself gives them.
pub struct EngineVersion { pub package: String, pub wire_format: u8, pub cache_key_schema: u8 }
impl TerminalRecord {
    /// One entry for each request that ran, in order; empty for a `cancelled` job.
    pub fn encodings(&self) -> &[Option<ValueEncoding>];
    pub fn context_after(&self) -> Option<ContextVersion>;
    pub fn failed_step(&self) -> Option<usize>;
}
```

- An encoding is present only for a value; a result that is a state, such as no
  convergence, has none. It is for checking and saving, never for display,
  which reads the output line. Its bytes count towards `max_output_bytes`; if
  they do not fit, the report has no encoding and the result stands. Terms
  still never leave the worker thread. The first byte of an encoding is the
  version of its format, equal to `wire_format`.
- `context_after` is the context version after a request that changed the
  session. It is kept whatever the terminal state, `cancelled` included, and
  also when writing the output line failed: **a change that was committed is
  not taken back by a later cancellation.** The cancelled job delivers no line;
  the entry says that the definition is in effect and can be undone. A
  definition that is cancelled, or meets its deadline or a limit, before it
  commits changes neither the context nor its version.
- **A queued job that changes the context does not end at once when it is
  cancelled.** The worker takes jobs by itself, and the core learns of it only
  in `poll`, so a job that the core still counts as queued may already have
  committed. Cancelling such a job answers `Requested` and moves it to
  `cancel_requested`; it ends `cancelled` with its `Finished`, which every job
  gets exactly once. Every other queued job ends at once as before.
  - Committed: `a = 2` is done and both of its reports are still in the
    channel. It is cancelled; after the next `poll` it has ended `cancelled`
    with `context_after` 1, and `a+1` evaluated then is 3.
  - Not started: the runner sees the flag before the first request; the job
    ends `cancelled` without `context_after`, and the version is still 0.

### Terminal states

A job is `queued` (handed to the backend, not yet started, including waiting in
the stub's dispatch channel), `running` or `cancel_requested`, and ends
`completed`, `failed`, `cancelled` or `resource_exhausted`. Its terminal record
holds the state, the stop reason, the delivered lines, the echoed versions and,
where they exist, the encodings of values and the context version after a
change. A stop reason is one of five:

- cancellation;
- deadline;
- forced stop, reported only by a backend: it stopped the job by force after
  the grace period that followed its cancellation or its passed deadline;
- CPU budget, reported only by a backend: it stopped the job by force because
  its CPU budget ran out;
- backend internal error: in the host stub, the worker thread ended before
  reporting the job's `Finished`, or the job was submitted after the worker
  thread ended.

A record is marked as forced when its stop reason is a forced stop or a CPU
budget; the mark follows from the stop reason and is no separate flag. A
forced stop stands for no other exhaustion of a job's resource scope; the
first release has no input for those, and krepi's job contract will define
them.

One pure core function with a finite, exhaustively enumerable domain
computes the terminal state: the seven rows of kalyx's Table 1 below, the
cases after it, and the rules for completion and cancellation above. A job of
several requests stops at cancellation or a deadline, not at a fault or
ResourceLimit, and a stop takes precedence over earlier faults and
ResourceLimits. A `cancelled` job carries no lines, not even those of requests
that ran before the cancellation. This is stricter than kalyx's contract,
which publishes the line of every request that ran; the host stub still
produces those lines, and the core discards them. Outside `cancel_requested`,
echoed versions that differ from the request's give `failed`, marked as an
internal error, and no line is delivered as a result. Forced stops and CPU
budgets do not occur in the host stub; only the controllable backend produces
them, in tests.

| Request outcome | Delivered line | Without `cancel_requested` | After `cancel_requested` | Stops the job |
| --- | --- | --- | --- | --- |
| `Ok(Settled::Value)` | `value` for an expression, `answer` for a value of another kind | `completed` | `cancelled`, line discarded | No |
| `Ok(Settled::State)` | `state` | `completed` | `cancelled`, line discarded | No |
| `Err` Fault | `error`, `error-at` for one in an operand, or fallback | `failed` | `cancelled`, line discarded | No |
| `Err` ResourceLimit | `error`, `error-at` for one in an operand, or fallback | `failed` | `cancelled`, line discarded | No |
| `Err` Cancelled | None | Cannot occur: the flag is set only after acceptance | `cancelled` | Yes |
| `Err` DeadlineExceeded | Fallback `error`, or `error-at` for one in an operand | `resource_exhausted` | `cancelled`, line discarded | Yes |
| `serialize` fails | Fallback for an `Err`; none for a value or state | With Cancelled, cannot occur; with DeadlineExceeded, `resource_exhausted`; otherwise the request fails and the job goes on | `cancelled`, line discarded | As its error |

Outside the table:

- cancellation seen between requests: `cancelled`;
- a passed deadline seen between requests: `resource_exhausted`; that request
  does not run, and the terminal frontend writes `DeadlineExceeded` from the
  stop reason;
- cancelling a queued job: `cancelled` at once; the later report is discarded;
  one that changes the context goes to `cancel_requested` instead and ends
  `cancelled` with its report;
- a cancel request accepted after all requests ran but before their report is
  handled: `cancelled`, results discarded;
- a forced stop or an exhausted CPU budget reported by a backend:
  `cancelled` in `cancel_requested`, otherwise `resource_exhausted`, both
  marked as forced; a `resource_exhausted` job delivers the lines of the
  requests that ran, as for a passed deadline, and the interrupted request
  has none;
- a backend internal error: `cancelled` in `cancel_requested`, otherwise
  `failed` marked as an internal error, both without lines;
- no stop: `failed` if any request has a fault or ResourceLimit, otherwise
  `completed`.

### Cancelling a session

- An object-safe trait, provisionally `SessionCancel`, has
  `cancel_session(&mut self, session: SessionId) -> CancelCount`. The job layer
  issues each `SessionId` at `open_session`: opaque, `u64`, never reused.
  `close_session` ends a session: it cancels the jobs of the session and tells
  the backend, which frees the session of kalyx after them, as [requests,
  groups and sessions](#requests-groups-and-sessions) states.
- In one core step, the session's queued jobs end `cancelled` and its running
  jobs, with the queued ones that change the context, go to `cancel_requested`,
  each with its handle set, which sets its kalyx `CancelFlag`. Jobs already in
  `cancel_requested` or terminal, and other sessions' jobs, are unchanged. All
  jobs of the session that are not terminal, queued ones included, are
  cancelled.
- It returns the two counts accepted in this call, does not wait for terminal
  states and is idempotent. It uses the same core entry as `cancel(id)`, and
  its order against completions is the order of acceptance.
- It is called only on the job-layer thread: on the host by a stand-in for the
  system's stop-request port, on the device by krepi's job service.

### Replacing the host stub

The protocol stub, the host implementation of `JobBackend` made of the
single-worker host stub in `kosmo-jobs` and the kalyx runner, will be
replaced by krepi backends: on the host by krepi's host operating-system
backend once krepi runs interactively, on the device by the backend for
krepi's job service that krepi's integration provides. The pure core, the API
on the job-layer thread, the session-cancel port and the rules for terminal
states and version echoes stay; the host stub is known rework. This holds
while:

- the job layer reaches backends only through the ports, and `kosmo-jobs`
  depends on none of kalyx, krepi and `kosmo-math-kalyx`;
- port types are `#[non_exhaustive]` and only grow;
- the terminal function's domain includes krepi's job states, forced stops
  and CPU budgets;
- the job layer checks echoed versions itself;
- cancellation goes through `cancel(id)` and opaque handles, and the clock
  through a port;
- threads exist only in the host stub, which has one worker thread, and kosmo
  uses no threads on the device;
- the core assumes neither a backend's parallelism nor its report order; the
  first release's host stub completes jobs one at a time in submission order,
  and gates of the controllable backend or around the host stub cover other
  orders;
- the controllable backend implements the same port, with contract tests
  generic over it.

## Event record

Keyboard input has two record layers: the device record from an input device
and the key event that kosmo's display server delivers. Both are in the
shared types crate, provisionally `kosmo-types`: `no_std`, no dependencies,
fixed-size `Copy` types that never allocate. kosmo's keyboard input uses only
these two types, and no component defines its own.

### Device record

- `InputRecord { time: MonoTime, body: RecordBody }`. `RecordBody` is
  `Key { usage: HidUsage { page: u16, id: u16 }, state }` with `state` Press or
  Release, `PacketEnd` or `Dropped`.
- It holds only the HID usage, press or release, the IRQ timestamp and the
  packet-end and loss marks; no device identity or sequence number. Modifiers
  are ordinary usages. Repeat and long press cannot be represented.
- After a loss the server resynchronizes through the device state query; the
  device description and state query belong to the
  [device ports](#device-ports).

### Delivered key event

- `KeyEvent { usage, meaning: KeyMeaning, mods: ModSet, action: KeyAction, time: MonoTime, synthetic: bool }`.
  The delivered key event carries both the physical usage and the key
  meaning.
- `KeyAction` is Press, Release, Repeat or LongPress; `synthetic` marks a
  release that the server synthesized.
- Focus generation, epoch and trace number are added in outer layers by the
  framework, the trusted core and the display protocol.
- `ModSet(u16)`: the low 8 bits follow the HID modifier byte; the high 8 bits
  hold the layer state that
  [layer keys and layer state](#layer-keys-and-layer-state) defines. More bits
  are a change of the event record.
- `KeyMeaning` is `Char(char)` or `Named(NamedKey)`. `NamedKey` is a `u16`
  numbered table in `kosmo-types` that only grows and never renumbers; the
  framework and the display stack propose entries.
- Only kosmo's display server produces repeat and long press, timed by an
  injected clock; which keys and parameters is defined with the key maps, as
  [repeat and long press](#repeat-and-long-press) describes. The
  reserved stop key's long press belongs to krepi's driver: it is not in device
  records, and the server produces no LongPress for it. Host normalization
  drops the host's repeats and pointer events. The framework produces neither;
  framework scripts write repeat lines directly.

### Time, decoding and scripts

- `MonoTime` is `u64` nanoseconds, like kalyx's `Clock::now()`, with one
  monotonic clock domain per input path: the converted IRQ timestamp on the
  device, the injected clock's reading at normalization in the nested host
  backend, and the written time in scripts. Server-produced events take their
  planned time. `time` never decreases on one input path. The shared types
  crate's logical time is this type; the framework clock's semantics (who
  advances it, timers, timeouts) belong to the framework's [event loop and
  clock](#event-loop-and-clock).
- Decoding from bytes is bounded and returns errors, never panics. The wire
  format belongs to the display protocol's [wire format](#wire-format), device
  service messages to krepi's input device interface. `RecordBody` and
  `KeyAction` are `#[non_exhaustive]`; pointer, touch and input methods will
  be new bodies, added by a design change.
- An event script holds one record per line, in one layer only: framework
  scripts use delivered events, server tests may use device records. The
  projection from delivered events to device records takes usage, press or
  release, and time; lines with one time form a packet ending with
  `PacketEnd`. The key lines of scripts run through both the headless
  framework and the headless server are only presses and releases, and a test
  fails when the server's key meaning or modifiers differ from the script.
  [Headless backend and scripts](#headless-backend-and-scripts) defines the
  other lines of a script and where its text format is fixed.

## Source layout

The source is divided into Cargo workspaces, each with its own root manifest
and `Cargo.lock`; there is no `Cargo.toml` at the repository root, and no
workspace root contains another. The product code has three workspaces, each
with layers listed from the lowest:

- `display/`, the display protocol and the display server: layer D0, exports
  (the protocol and shared types); layer D1, the pure core (the state
  machines of the trusted core); layer D2, server libraries (compositing, the
  input pipeline and the window policy modules); layer D3, server programs
  and backends (the server and its headless and nested backends); layer D4,
  conformance tests, never published.
- `framework/`, the GUI framework: layer F0, foundations and models (rendering,
  text, the platform interface, the job layer, the math model, math
  typesetting, test support and the exported client library); layer F1, core,
  adapters and backends (the framework core, the kalyx adapter and the headless
  and display server backends); layer F2, controls, general and mathematical;
  layer F3, composition (the Scratchpad) and the exported SDK facade
  `kosmo-sdk`; layer F4, integration tests, never published.
- `desktop/`, the shell, the system interface and the first-party
  applications: layer S0, the shell and system interface; layer S1,
  first-party applications; layer S2, the program `kosmo`.

The repository tasks are the separate `xtask/` workspace, outside the product
workspaces and without path dependencies. Layer identifiers, directory names
and crate names are provisional.

The directory of a crate is named after the crate without the prefix
`kosmo-`, and a crate whose name does not start with the prefix has a
directory of the same name: the framework core `kosmo-ui` lies in
`framework/ui`, and the program `kosmo` in `desktop/kosmo`. Crate names keep
the prefix because a published crate keeps its name on crates.io, where the
names of all projects share one namespace; the name of its directory is not
part of a published crate, so it needs no prefix. The layout step checks the
last part of the path of every crate in the layout table.

Crates of the repository depend on each other through `path` dependencies,
only in these directions:

- `display/` depends on no other product workspace.
- `framework/` depends on `display/` only through its export crates.
- `desktop/` depends on `framework/` only through its export crates, the
  facade `kosmo-sdk` and the client library, and on no crate of `display/`.
  First-party applications depend on other workspaces only through the
  facade, as third-party applications do.
- Within a workspace, a crate depends only on crates of lower layers and on
  crates of its own layer that the layout table lists for it. The internal
  dependency graph, dev-dependencies included, has no cycle.
- A pure-core crate depends only on pure-core crates and never on a crate
  marked provisional.
- Export crates have no direct external dependency; pure-core crates and
  the export crates of `display/` have none at all. The other server crates
  and the host backends use only the few packages that the layout table
  allows for each of them, and the layout step enforces that the host window
  libraries (`winit` and `softbuffer`) are declared only by
  `kosmo-server-host`.
- Only the kalyx adapter `kosmo-math-kalyx` depends on kalyx directly: no
  other crate, and not `xtask`, declares the package `kalyx`. Other crates
  reach kalyx only through the adapter.
- The basic controls `kosmo-controls` depend directly on no crate whose name
  starts with `kosmo-math-`, in any dependency table; reaching the version
  module of `kosmo-math-model` through `kosmo-ui`, which depends on it, is
  allowed. `kosmo-ui` uses only that version module of it, and a [measured
  leaf](#measured-leaves) names no mathematical type; review checks both. The
  math controls `kosmo-math-controls` and the layout engine `kosmo-math-layout`
  depend on neither `kosmo-jobs`, nor `kosmo-math-kalyx`, nor kalyx, directly
  or through other crates: none of them is a dependency of theirs of any kind,
  nor a normal or build dependency, optional ones included, of a crate that
  they reach in this way. The dev-dependencies of their dependencies do not
  count, since Cargo does not build them.

The layout table, `layout.toml`, states these rules for each workspace: its
layers, the workspaces it uses, and its target platforms, for which
dependencies and licenses are evaluated (`aarch64-unknown-linux-gnu` and
`aarch64-apple-darwin` for the product workspaces, later also krepi's
user-space target). It lists every crate that exists with its directory,
layer and marks: export, facade (an export crate that only re-exports),
pure core (`no_std` with `alloc`, no unsafe code, no build script, no
external dependency and no interior mutability), provisional (with the
condition that ends it), publishable, and whether it may have a build script
or be a procedural-macro library, for a library crate at the platform
boundary, its platform categories (see [Platform boundary](#platform-boundary)),
whether it is on the deterministic path (see [Transcendental
functions](#transcendental-functions)), and whether it, or which of its
modules, runs only on the host (see [Standard library on the
device](#standard-library-on-the-device)).
The allowed direct external dependencies of
each crate are listed in its entry, and the allowed packages of each
workspace's `Cargo.lock`, with the license exceptions of the workspace, in the
allowlist that the workspace's `lock-allowlist` names; the deps step of
`cargo xtask check` compares both with what Cargo resolves and checks the
licenses and build scripts of the packages.

Crates and workspaces appear with their first code. So far `display/` exists,
with the shared types `kosmo-types`, the provisional display protocol
`kosmo-proto` and its conformance suite `kosmo-proto-conformance`, the six pure
cores `kosmo-scene`, `kosmo-focus`, `kosmo-surface`, `kosmo-clipboard`,
`kosmo-indicator` and `kosmo-capture`, software compositing
`kosmo-compositor`, the window policy module `kosmo-wm`, the display server
assembly `kosmo-server`, its headless
backend and step-mode binary `kosmo-server-headless`, and its nested host
window backend and binary `kosmo-server-host`; `framework/`, with the
libraries `kosmo-math-model`, `kosmo-math-layout`, `kosmo-jobs`,
`kosmo-render`, `kosmo-platform`, `kosmo-testkit`, `kosmo-text`, the exported
client library `kosmo-client`,
`kosmo-math-kalyx`, `kosmo-ui`, `kosmo-backend-headless`,
`kosmo-backend-display`, `kosmo-controls`, `kosmo-math-controls`, which holds
the formula editing control, the read-only formula control and the result view,
`kosmo-scratchpad` and the
facade `kosmo-sdk`; and `desktop/`, with the graphical shell `kosmo-shell`,
the one-line calculator `kosmo-calc` and the program `kosmo`. A change that adds
a crate registers it in the table, and the first crate of a workspace adds
the workspace root. The layout step of
`cargo xtask check` enforces this layout on the tracked files, and the deps
step on what Cargo resolves; Contributing describes the checks of [the
layout step](../CONTRIBUTING.md#the-layout-step) and of [the fetch and deps
steps](../CONTRIBUTING.md#the-fetch-and-deps-steps) and their limits.

## Platform boundary

- Every library crate is a core library unless the layout table's "platform
  boundary" column registers a platform category for it; a registered crate
  uses only the types of its category.
- Forbidden in a core library's `src/`, unit tests included:

  | Area | Forbidden |
  | --- | --- |
  | Files and paths | `std::fs`, `std::path`, `std::ffi::OsStr`, `OsString` |
  | Network and OS | `std::net`, `std::os` |
  | Processes and environment | `std::process`, `std::env`; compile-time `env!` is allowed |
  | Threads | `std::thread`, `thread_local!` |
  | Time | `std::time::Instant`, `SystemTime`, `UNIX_EPOCH` |
  | Input and output | All of `std::io`; `print!`, `println!`, `eprint!`, `eprintln!`, `dbg!` |
  | kalyx | `MonotonicClock`, and `kalyx::Context::new`, which builds one; the fallback line uses `Context::with_observers` |

- No core library declares an external window, terminal, async-runtime,
  `libc` or system font discovery package as a direct dependency; such a
  package reaches a core library only through test support in test builds,
  the builds with the feature `call-probes` among them, as `libc` does
  through `sha2` of `kosmo-testkit` (and, in `desktop/`, through the
  dev-dependency `sha2` of `kosmo-calc` in test builds). `HashMap` and `HashSet`
  with the default hasher are not listed; determinism belongs to the
  [rendering and determinism rules](#rendering-text-and-determinism). The
  list forbids; what code on the device may take from `std` is a list of its
  own, under [Standard library on the device](#standard-library-on-the-device).
  Adding frontends adds no external dependencies to core libraries.
- Capabilities are injected. Time comes from an injected clock (job deadlines
  in the job layer, the framework clock in the framework); real clocks are
  built only in boundary crates. Computation goes through the job layer. Fonts
  and resources come only from the owning crate's asset directory, loaded as
  the framework and rendering define. Surfaces, events and devices come
  through the platform interface and the ports.
- First-release registration: `kosmo` is a boundary crate for standard
  streams, arguments, exit code and the real clock, `kosmo-jobs` for
  threads, `kosmo-testkit` for files (allowing `std::fs` and `std::path`
  without `std::io`, so that the script runner reads script files and
  converts the errors where it reads them), `kosmo-client` for
  `local-sockets` and `shared-memory`, `kosmo-server-headless` for
  `local-sockets`, `shared-memory`, `arguments` and `exit-code`, and
  `kosmo-server-host` for `window-library`, `threads`, `real-clock`,
  `arguments`, `environment`, `exit-code` and `child-processes`;
  `kosmo-types`, `kosmo-proto`, `kosmo-proto-conformance`, `kosmo-scene`,
  `kosmo-focus`, `kosmo-surface`, `kosmo-clipboard`, `kosmo-indicator`,
  `kosmo-capture`, `kosmo-compositor`, `kosmo-wm`,
  `kosmo-server`, `kosmo-math-model`, `kosmo-math-layout`,
  `kosmo-math-kalyx`, `kosmo-render`, `kosmo-text`, `kosmo-platform`,
  `kosmo-backend-headless`,
  `kosmo-backend-display`, `kosmo-controls`, `kosmo-math-controls`,
  `kosmo-scratchpad`, `kosmo-sdk`, `kosmo-ui`, `kosmo-shell` and `kosmo-calc`
  are core libraries. Other
  crates are registered by the change that creates them;
  [host programs](#host-programs) lists the boundary crates of the display
  stack with their categories.
- The layout step of `cargo xtask check` parses the Rust files under the
  `src/` of every library crate, unit tests included, expands `use` trees and
  reports every forbidden path, macro and type with file and line, and in a
  registered crate every one that its categories do not allow. The comments
  of the layout table list the categories and the items that each allows; a
  category never allows more, and other categories are added with the first
  crate registered for them. Any hit fails the check; its negative cases are
  tests of the layout step. Its limits, among them paths that macros assemble
  and items reached through other crates, are stated with [the layout
  step](../CONTRIBUTING.md#the-layout-step). The column does not change the
  workspace's layering rules.

### Standard library on the device

The device has the standard library that krepi supplies for its user space.
kosmo states what it needs from it, and keeps that small.

- Every crate runs on the device unless the layout table marks it `host-only`,
  and so does every module of such a crate unless `host-only-modules` names
  it. Host-only are the protocol conformance suite `kosmo-proto-conformance`,
  the headless and the nested server `kosmo-server-headless` and
  `kosmo-server-host`, the test support `kosmo-testkit` and the program
  `kosmo`, a front end in a host terminal; in `kosmo-client` the host
  transport (`host` and `host_sys`), the in-process transport `channel` and
  the suite `conformance`; and in `kosmo-jobs` the host stub `stub`. These
  modules compile only on Linux and macOS. The check fixes the marks as well,
  so that no change takes code out of these rules by marking it.
- Code on the device writes a path of `std` only when `xtask/std-paths.toml`
  lists it for its crate. A row gives the path, the crates, what they use it
  for and what carries it on the device, so the table is what kosmo needs from
  the standard library of a device. An item that `core` or `alloc` also has is
  taken from there; its path through `std` stays in the table only until the
  crates that write it are changed.
- Code on the device uses nothing that the platform boundary forbids, listed
  or not. The platform categories of a crate stand for its host-only modules.
- A crate on the device depends on a host-only crate only for its tests, and
  names a host-only module only in items that compile only on Linux and macOS.

The layout step checks these rules and states [how far it
sees](../CONTRIBUTING.md#the-layout-step).

## Framework

kosmo's framework is its own: a tree of controls with fixed passes, a
single-threaded event loop with an injected clock, versioned result slots and a
platform interface with two backends. Its core is `kosmo-ui` in layer F1. The
platform interface `kosmo-platform`, test support `kosmo-testkit`, rendering
`kosmo-render` and text `kosmo-text` are in layer F0, and the headless backend
`kosmo-backend-headless` and the display server backend `kosmo-backend-display`
in layer F1. [Rendering, text and determinism](#rendering-text-and-determinism)
states the rules of drawing.

### Application model and passes

- The core is a retained tree of controls. A keyed declarative view sits on top
  of it, and application logic uses messages and effects, as in the Elm
  architecture. There is no immediate mode and, in the first release, no
  fine-grained signals.
- An application is a model and two functions. `update` handles messages one at
  a time in order; it is the only place that changes the model, and it outputs
  effects and timer requests. `view` reads the model and returns a view tree.
  Neither function can reach the platform interface, the execution port or the
  control tree.
- The framework holds the control tree. It compares each new view tree with the
  previous one by key and applies only additions, removals and changes; a
  control under the same parent with the same key and type keeps its identity.
- Controls hold only presentation state, such as a scroll offset or the phase of
  a blinking caret. Application state, the editing structure and results are in
  the model. The formula editing control turns the commands of key presses into
  messages of editing operations and keeps no copy of the editing structure,
  whose instance is the Scratchpad's current line. The result view shows only
  the display value that the result slot gives and reads no editing
  structure. A basic scroll view takes the offset it asks for from its value,
  and its presentation state keeps only the offset that the layout pass
  brought into range.

A round runs eight passes in a fixed order:

1. Events: the round's input becomes messages in this order: receipts of the
   previous round's effects, keys that the previous round
   [deferred](#measured-leaves), input events, other platform events (focus and
   surface changes), job reports and due timers. Key events reach controls
   through [dispatch](#dispatch-and-hit-testing).
2. Update: `update` is called once for each message, in order. For a job report,
   `update` hands the report to the result slot together with the region's
   state.
3. Effects: the effects go to the execution port in the order they were
   produced.
4. View: if the round handled a message, `view` is called once and its tree is
   compared with the previous one; a round in which only presentation state
   changed skips this pass.
5. Layout: only dirty subtrees are laid out again.
6. Drawing: the display list of each surface that may have changed is built
   whole and compared with the one before, which gives its update region.
7. Accessibility: the tree updates of each surface are produced.
8. Presentation: if there are update regions, the frame is rasterized and
   presented.

Each pass reads only what earlier passes produced. Receipts, reports and due
timers that arise after the round's effect pass wait for the next round.
Receipts come first so that a report is judged after the receipt of its own
submission has updated the region's latest submission; otherwise a current
result would be judged superseded. Input comes before reports so that an edit
changes the source version first, and a result of the same round is judged
against the new version instead of being shown as current and at once as stale.

### Layout pass

- A parent passes a minimum and a maximum size to each child; the child reports
  its size and an optional baseline, and the parent places it. Layout reads
  only the view model, display parameters, text metrics and the content of
  [measured leaves](#measured-leaves), whose measuring is a pure function too,
  and is a pure function.
- Each control gives a layout node from its value and presentation state: a
  row, a column, a weighted grid, a flex container, a token-derived
  fixed-height container, a scroll container, a scroll list, a padded painted
  frame (with an
  optional title header), a painted 1D band, a text leaf, a [measured
  leaf](#measured-leaves), or a leaf of a fixed size. A control that gives none
  is a leaf of size zero without a baseline.
- Rows and columns place their children one after another, each at its own
  size, with spacing between them and padding around them, and align them
  across at the start, the centre or the end; a row can also align them by
  baseline, where a child without a baseline uses its bottom edge. Weighted
  grids divide bounded width into up to 8 proportional tracks using exact
  integer fixed-point arithmetic with deterministic remainder distribution;
  flex containers measure zero-weight children first and distribute remaining
  bounded main-axis space by positive integer weights, and one zero-weight child
  can have a limit that keeps some of this space for them; fixed-height containers
  take a height from a font-size line multiple or component size token. Both
  flex and fixed-height containers pass a bounded height to a vertical scroll
  container child so it scrolls independently. A text leaf or titled frame
  breaks its lines at the largest width of its constraint and has the baseline
  of its first line; a measured leaf gives its own baseline; a row, column, or
  untitled frame has the baseline of its first child that has one.
- A scroll container has one child, its content, which the container does not
  limit along its axis. The offset that the control's presentation state
  requests is brought into the range from 0 to the content's length less the
  container's.
- Spacing and padding are spacing tokens, component thicknesses/radii are size
  tokens, and the size of text is a font size token, so a control cannot give a
  length in pixels in their place, and the only sizes derived from a font size
  token are its two [reduced
  sizes](#reduced-sizes-selection-and-disabled-commands);
  `Tokens::for_appearance` builds a 23-token table for any in-application
  `Appearance` (`ContrastMode::{Standard, HighContrast}` ×
  `FontTier::{Standard, Large, ExtraLarge, Double}`) meeting WCAG 2.2 contrast
  thresholds, while `TOKENS` remains the standard 100% default. Controls draw
  through `DrawContext` token helpers, the drawing pass refuses a command whose
  colour or glyph size is not in the round's token table, the reduced sizes in
  a measured leaf excepted, and `xtask` statically enforces zero raw
  colour/size literals and zero direct `TOKENS` reads in
  `framework/controls/src/`, and in the math controls and the calculator no
  raw colour and no `Fx::from_pixels` or `Fx::from_units` of integer literals
  alone, two listed conversions excepted ([the layout
  step](../CONTRIBUTING.md#the-layout-step)).
  Static compiled-in shell UI localization
  (`kosmo-ui::l10n`) keeps messages and 5-key locale data in the binary with
  zero external dependencies and leaves mathematical expressions unlocalized
  ([localization](features/framework/localization.md)).
- The layout pass runs in each round after the view pass, for each surface
  that has a size, with the size of the surface's latest configuration as the
  tight constraint of the root, the table of design tokens and the shell's own
  font set, which the shell hands to the round; the round builds no font set.
  The runtime keeps each surface's layout for the next round.
- Only dirty subtrees are laid out again. A control is dirty when it is new,
  when its layout node, which its value and presentation state give, differs
  other than in a scroll request, or when its children differ; the node of a
  measured leaf differs when its content or its font size token does. A subtree
  without a dirty control keeps its layout while its root gets the same
  constraint. A box whose control is not dirty keeps its size and its
  children's positions while its children come out with their sizes and
  baselines of the round before, so the work goes up from a dirty control only
  while sizes or baselines change; a node whose size depends only on its
  parent's constraint, such as one under a tight constraint, is a layout
  boundary and ends it unless its baseline changed. Another surface size,
  another table of tokens or another font set lays the whole tree out again,
  and the result is that of a whole layout byte for byte.
- Scrolling changes only the offset: a change of a scroll container's request
  alone lays nothing out. After the layout pass the round tells each
  container's control its offset, its request brought into range and, when
  several surfaces lay it out, the smallest of theirs, through
  `Control::scrolled`; a control that keeps its request in its presentation
  state writes the offset back there, so that requests beyond the range do
  not add up. The default writes nothing. Through `Control::reveal` it tells the
  controls of the containers around a measured leaf the offsets at which a place
  in the leaf is in view, once for each move of the user to it.
- A scroll list lays out only the children in view, from a child that it names and
  the distance of that child from its top, because the heights above are not known.
  After the layout pass `Control::listed` tells its control that place, brought
  into range, for the next layout. The other children stay in the control tree with
  their identity and state; their boxes are marked as skipped, they are neither hit
  nor drawn, and their accessibility nodes have no bounding box. The same holds for a
  child that a flex container shows as a whole or not at all, while it does not fit.
- Overflow is marked in the layout result, along each axis where a box's
  natural size exceeds its maximum size, never clipped silently; the box then
  takes its maximum size, and its children keep theirs.
- Coordinates use the [numeric representation](#numeric-representation). Its
  bound on layout inputs applies to constraints, to the sizes that leaves give
  (that of a [measured leaf](#measured-leaves) is cut to the bound instead), to
  scroll requests, to the offset that a scroll list asks for and to the spacings
  of the table of design tokens, whose font sizes must be sizes that the text
  layout takes; the sizes that rows, columns and scroll containers add up from
  their children are checked only for overflow. An input out of its range, a
  constraint whose minimum exceeds its maximum, a table of tokens out of its
  range, or a sum or a position of the text layout that does not fit makes the
  whole layout return a distinct error.
- Layout containers (`Row`, `Column`, `Grid`, `Flex`, `FixedHeight`, `Scroll`,
  `ScrollList`, `Frame`, `Band`) are written in kosmo in pure fixed-point
  arithmetic without an external layout library.
  [Layout](features/framework/layout.md) describes them, the appearance token
  tables, responsive display profiles and their tests.

### Measured leaves

A control's layout can be a leaf that measures itself. Its content, the way it
is measured and the result are bound in one type, and `kosmo-ui` names no
mathematical type.

```rust
// kosmo-ui
pub trait Measure: Debug + Eq + Send + Sync + 'static {
    type Boxes: Debug + Eq + Send + Sync + 'static;
    fn measure(&self, size: FontSize, cx: &mut MeasureContext<'_>) -> Measured<Self::Boxes>;
    /// The place that the user moved to, which the scroll containers around the leaf bring into view once.
    fn reveal(&self, boxes: &Self::Boxes) -> Option<Reveal>;         // `None` by default
    /// What the content and the boxes count among the layouts that are kept.
    fn bytes(&self, boxes: &Self::Boxes) -> usize;                   // the size of both values by default
}
pub struct Reveal { pub rect: Rect, pub turn: u64 }                  // another number is another move
pub struct Measured<B> { pub size: Size, pub baseline: Fx, pub boxes: B }
pub struct Leaf { /* a shared, type-erased `Measure` value */ }
impl Leaf { pub fn new<T: Measure>(content: T) -> Leaf; }            // `==`: the same allocation, or the same type and value
pub enum Node<'a> { /* … */ Measured { leaf: &'a Leaf, size: FontSize } }

impl<'a> MeasureContext<'a> {
    pub fn max_width(&self) -> Fx;
    /// The width for line breaks: `max_width`, or that of the viewport in a container that scrolls to the side
    /// and wraps its content.
    pub fn wrap_width(&self) -> Fx;
    pub fn fonts(&mut self) -> &mut FontSet;
    pub fn font_size(&self, size: FontSize) -> Fx;
    /// The value of the font size token reduced by `step`: a size of the next section.
    pub fn reduced_size(&self, size: FontSize, step: Reduction) -> Fx;
    /// The leaf that was at this place in the last layout, with its boxes, if it is of the same type and was
    /// measured with the same font set.
    pub fn previous<T: Measure>(&self) -> Option<(&'a T, &'a T::Boxes)>;
}
impl<'a, S> DrawContext<'a, S> { pub fn measured<T: Measure>(&self) -> Option<&'a T::Boxes>; }
impl<A: App, S> Context<'_, A, S> {
    /// The content and the boxes of the last layout. `None` while the boxes may be out of date: when an earlier
    /// key of this round has already produced a message, or when the view is marked to be rebuilt because the
    /// driver changed the model between two rounds, as after a paste. Also `None` when the control has no layout
    /// yet.
    pub fn measured<T: Measure>(&self) -> Option<(&T, &T::Boxes)>;
    /// This key and the later ones wait for the next round. A key that has waited and now comes first is not
    /// put off again: it goes on as one that the control did not handle. The exception is a round that starts
    /// with the view marked to be rebuilt: its end rebuilds the view and lays out, so the key may wait for that.
    pub fn defer(&mut self);
}
```

- The identity of the content is its value. Incremental layout compares the
  values of the leaves and lays out again when they differ; there is no version
  number to forget. The hash of a leaf covers only the type of its content,
  which also fixes the type of its boxes; equality is decided by their values.
- The content and its boxes are `Send` and `Sync`: the layout keeps both, and
  an application's shell, which holds the layout, may move to another thread.
- `measure` takes everything from `MeasureContext` and reads no clock, control
  state or application data, so the same input gives the same boxes. `previous`
  only saves work.
- The boxes stay in the layout tree of the surface until drawing and until the
  keys of the next round, and are not computed again. A key whose boxes may be
  out of date is deferred with `defer`: it is not handled at an old position,
  and it is lost only when it no longer belongs to its focus. A waiting key
  keeps its focus stamp and the region generation of the round that first took
  it, and is checked like any other key each time its turn comes: when its
  surface has lost the focus or has closed, or its region has advanced
  meanwhile, it is dropped and counted.
- Deferred keys come first among the keys of the next round, in their order.
  Only keys wait: the focus and surface events after them are taken in their
  own round. The event loop does not block while a key waits. Every round
  decides at least the first of the waiting keys, except a round that starts
  with the view marked to be rebuilt, so the first waiting key waits longer
  only when the driver marks the view again.
- `Context::measured` does not notice that an earlier key changed only a
  presentation state; a control whose content depends on that state compares
  it with the content that `measured` returns. Nor does it notice that a frame
  tick changed the application before the keys of its round, and the control,
  which holds the content of the last view, cannot see that. Where a tick can
  change the content, the message of the key says for which content it was
  made, and `update` compares that with the model.
- By default the accessibility node of a measured leaf is a generic container
  without a name. The default mapping lists every kind of layout node and has
  no fallback arm.
- A size above the largest layout coordinate is cut to it, and what is drawn
  outside the leaf's own box is clipped. A row aligns leaves by their
  baselines.

### Reduced sizes, selection and disabled commands

| Font size | Small | Body | Large |
| --- | --- | --- | --- |
| Standard, text, in pixels | 12 | 16 | 24 |
| Standard, first and second reduction, in $1/64$ pixel | 553, 512 | 737, 594 | 1106, 891 |
| 125% | 691, 557 | 922, 742 | 1382, 1114 |
| 150% | 829, 668 | 1106, 891 | 1659, 1336 |
| 200% | 1106, 891 | 1475, 1188 | 2212, 1782 |

- The reductions are `Reduction::{First, Second}`: 72% and 58% of the size, the
  script percentages of the math font, and at least 8 pixels, computed as
  max(fx(percentage, size, 100), 512) with the [rounding
  rule](#units-and-rounding). `MeasureContext::reduced_size` gives them. The
  drawing pass of a round accepts them for measured leaves only, and there all
  six of the round's font tier, whatever the font size of the leaf; `paint`,
  which draws from a layout result and does not know the measured leaves,
  refuses them.
- The colour token `Selection` is `#CCE0FF` in the standard theme and `#003A8C`
  in the high-contrast one. It is drawn behind the characters, which then use
  only `Text` and `TextSecondary`, and the contrast of these two on it is
  checked; of an error in a selection only the lines have its colour, not the characters.
- A disabled command can state why:

  ```rust
  pub struct CommandState { /* … */ pub reason: Option<String> }       // `None` in `new`; ignored while enabled
  impl CommandState { pub fn disabled_because(self, reason: impl Into<String>) -> Self; }
  ```

  `disabled_because` also sets `enabled` to false. Menus and the command
  palette write the reason on a second line and accessibility nodes in
  `description`; the name of the command never contains it, and a snapshot has
  it only while the command is disabled. Executing a disabled command gives
  `Disabled`, without text. Submenus carry no reason. The [framework
  runtime](features/framework/runtime.md#menus-and-command-states) and
  [controls](features/framework/controls.md#menus-submenus-and-modal-dialogs)
  describe them.

### Control tree

- Controls live in a slot table of `kosmo-ui`. A control's identity,
  provisionally `WidgetId`, is a `u32` slot and a `u32` generation and fits in a
  `u64` without loss.
- Removing a control increases its slot's generation and puts the slot on a free
  list that is used last in, first out, so the same sequence of operations gives
  the same identities. A lookup compares the generation, and a mismatch means
  that the control does not exist. Events, timers and accessibility actions
  aimed at a control that does not exist are dropped and counted. A slot whose
  generation would pass its maximum is retired; generations never wrap.
- Control identities are used only inside the framework. They never enter the
  application model, job requests or region state.
- The tree has one root. Each control records its parent and an ordered list of
  its children, in view tree order. Layout, drawing and accessibility traverse
  the tree in preorder, never in slot order, and the tree uses no hash
  containers.
- The number of controls and the depth of the tree are bounded, with values
  fixed with the implementation. A view rebuild first counts the new slots it
  needs; if a bound would be exceeded, the round leaves the tree unchanged and
  reports a distinct error, without panicking.
- Through its context, a control reaches only event values, its own identity and
  presentation state, the messages and requests that it outputs as values,
  layout constraints and results, the construction of display lists and its
  accessibility nodes. It reaches neither the platform interface, nor the
  execution port, nor a mutable reference to the model.
- The platform interface and its backends see only surfaces, pixel buffers and
  events returned by value, and know no controls. Rendering reads only display
  lists. A replacement of the control layer, made of the control tree, the
  control interface and the basic controls, is thus confined to that layer and
  leaves the view layer, the result slot, the event loop, the platform interface
  and display lists unchanged. Whether an outside control library fits this
  boundary is part of judging such a replacement.

### Effects and the result slot

- Effects are values that `update` and the event handlers of controls write into
  their output. After the update pass, the event loop hands them to the
  execution port in the order they were produced. `update`, controls and the
  drawing entry never reach the execution port.
- The effects of the first release make a submission, with a request that the
  application builds, and cancel one, named by the submission identity of its
  acceptance receipt. For the calculator a submission is a [group of one or two
  jobs](#submission-groups). The effect enum is `#[non_exhaustive]`; another
  kind of effect, such as a semantic edit or an exit that the application
  requests, is a design change.
- The execution port answers a submission, a whole group included, at once with
  one answer: an acceptance, which carries the submission identity, or one of
  the job layer's rejections. The event loop queues this receipt as a message
  at the start of the next round, and the region updates its latest submission
  only on acceptance. A cancellation gives the application no receipt: the job
  layer's acceptance report goes only into the event handling record, and the
  terminal state arrives as a job report.
- Effects and receipts are written one by one into the event handling record.
- The execution port, provisionally `JobPort`, is defined in `kosmo-ui`. It
  submits, cancels and takes reports, with the request, the submission identity
  and the report as associated types; the calculator's request is a whole group
  and its submission identity a `GroupId`. Taking reports also returns the
  number of jobs accepted through the port for which another report is to come,
  which sets the [polling deadline](#job-reports): those whose terminal state
  has not been taken yet and, for the calculator, those that have ended and
  still hold a place in the job layer.
- `kosmo-ui` depends on neither `kosmo-jobs` nor kalyx, so the control crates
  built on it, `kosmo-math-controls` included, do not depend on them even
  indirectly. In the first release the application's assembly, in
  `kosmo-calc` and never in `kosmo-ui` or a control crate, implements the
  execution port on the job layer with `submit_group`, `cancel` and `poll`; it
  never calls `wait`. The execution port is not part of the platform interface.
- The result slot, provisionally `ResultSlot`, is in `kosmo-ui` and generic
  over the result value and the submission identity. It holds at most one
  result with its three versions and its submission identity. Each region has
  one slot; in the first release that is the calculator's input region. The
  slot is part of the application model, beside the region's holder.
- The value that the calculator keeps in the slot has the columns of a history
  entry, the exact result, the approximate one and the polar form. When the
  second result of the latest [group](#submission-groups) arrives, the
  calculator delivers the value again with both columns, under the same
  identity and versions.
- **The slot follows the entry.** As long as the slot holds the result of a
  group, its value is the same as the columns of the history entry of that
  group, also after the user has deleted the entry, since results still go into
  a deleted entry that can come back. Deleting, clearing and evicting do not
  change the slot. The result of a back-computation goes into the entry that it
  was asked for. When a column of the entry changes later, by a back-computation
  or by a result of the group that arrives when it is no longer current, the
  calculator puts the columns as they are now into the slot with
  `ResultSlot::replace`; a delivery would not write them.

  ```rust
  // kosmo-ui: puts `value` in the place of the held one, if that is the result of `submission`, and answers whether it did
  impl<T, S: PartialEq> ResultSlot<T, S> { pub fn replace(&mut self, submission: &S, value: T) -> bool; }
  ```

  The identity and the versions in the slot stay, and with them the judgement.
  When G4 is asked for 12 digits in the place of 6 and gets them:

  - the slot holds the result of G4, which is current: both show 12 digits, and
    the slot stays current;
  - the line has been edited since: both show 12 digits, and the slot stays
    stale;
  - the slot holds the result of another group, or none: only the entry
    changes, and `replace` answers `false`.

  An entry that was evicted takes no more results, so a slot that shows it stays
  as it was at the eviction until the next current result.
- The region's holder, expected to be the Scratchpad, keeps the region's current
  versions and latest accepted submission and passes them to the slot at
  delivery and at display.
- Results are delivered only in the update pass: `update` calls the slot's
  delivery with the holder's state when it handles a job report, so the
  acceptance receipts of the round have always updated the latest submission
  first. The slot judges the result with the function of [current, superseded
  and stale results](#current-superseded-and-stale-results). A current result is
  written into the slot and returned to the caller to be written into its
  record; any other result is returned unchanged, to go into its own
  submission's record or count toward the region's discard count. The returned
  value is `#[must_use]`.
- The result view takes its display value only from the slot: empty, current or
  stale. The slot's operations take no reference to the editing structure or the
  cursor. The slot and the Scratchpad do not depend on each other; the
  application's assembly connects them.
- No effect of the first release changes shared values, and `kosmo-ui` has no
  interface that writes them. The only way to change them will be an effect that
  submits a semantic edit to the document service, added by a design change.

### Event loop and clock

- The framework runs only on the thread that calls `run`, and `kosmo-ui` creates
  no threads. The platform interface and its backends need no threads and never
  call into application code.
- The event loop has two parts in `kosmo-ui`: the round function and `run`. The
  round function neither reads a clock, nor waits, nor calls a port. Its first
  step takes the round's time as a `MonoTime` and the round's events, reports
  and receipts, runs the event and update passes and outputs the effects. Its
  second step runs the passes from the view to accessibility and outputs the
  update regions, the display lists, the accessibility updates of each surface,
  the next deadline and the event handling record.
- Before the first round, `run` obtains the [fonts](#fonts) and builds the
  font set of `kosmo-text` from them. In each round it waits for platform
  events with the round's deadline, reads the clock once, takes job reports
  through the execution port, calls the first step, hands the effects to the
  execution port, calls the second step, pushes the accessibility updates of
  each surface and, if there are update regions, prepares the glyphs of their
  display lists in the glyph cache of the font set, rasterizes them and
  presents them. A single-round entry, provisionally `run_round`, lets a driver
  advance the framework one round at a time.
- The wait does not block while receipts, messages or deferred keys are
  pending. Otherwise its deadline is the earlier of the next timer and the
  [polling deadline](#job-reports); with neither, it blocks without limit.
- The job-layer thread is the thread of `run`. Through the execution port the
  event loop calls only operations that do not block, so input, editing and the
  stop control stay usable while jobs run.
- The framework clock is the platform interface's `Clock`: read-only, with
  `MonoTime` readings and read only on the event loop's thread; it need not be
  `Send` or forkable. The job layer's clock port stays as [cancellation and
  deadlines](#cancellation-and-deadlines) describes; the two are separate
  traits.
- The application's assembly connects both clocks to one source: for the
  headless backend and tests, a virtual time source that the driver advances;
  for the display server backend, one real monotonic clock built in a boundary
  crate. On the device both will read krepi's monotonic time.
- `run` reads the clock once per round, and every judgement of the round uses
  that reading. Only the driver advances the headless backend's virtual clock,
  and waiting does not advance it. A real backend's clock reads the platform's
  monotonic clock, and no code advances it.
- Timing in the framework uses only the clock's readings. The `time` of event
  records is only recorded and passed on and may belong to another clock domain.

Timers:

- Timer requests are output values like effects and go into the event handling
  record. The round function registers each in a timer table with an absolute
  deadline as a `MonoTime`, the requester (a control's identity or the
  application) and a label. Timers fire once; the requester of a periodic timer
  registers it again at the previous deadline plus the period.
- Every timer whose deadline is not later than the round's time is due. Due
  timers become messages ordered by deadline and then by registration order; a
  timer whose requester no longer exists is dropped and counted. The next
  deadline is the earliest deadline in the table.
- The timer table is bounded, with its value fixed with the implementation;
  registering into a full table is rejected with a distinct error.
- Key repeat and long press, which the display server produces, job deadlines,
  which the job layer handles, and frame requests, which come later, are not
  timers of this table.

### Job reports

- The platform interface has no wake-up port; job reports reach the event loop
  by polling. In each round, `run` takes reports through the execution port
  once, after reading the clock and before the first step, and the job layer's
  `poll` never blocks. Submissions happen in the effect pass, so the reports
  that have arrived are always taken before the round's submissions. The
  acceptance receipt of a submission keeps the next wait from blocking, so the
  next round reads the new number of jobs for which another report is to come.
- While that number is above 0, the deadline of the next wait is at most the
  round's clock reading plus `JOB_POLL_INTERVAL`; when it is 0, only timers and
  deferred keys set the deadline. `JOB_POLL_INTERVAL` is 16 ms, one frame at
  60 Hz rounded down, and is a constant of `kosmo-ui`.
- A report that arrives after the round's take is taken in the next round. The
  next wait starts only after the round's layout, drawing, rasterization and
  presentation, and it returns at once if its deadline has passed. The delay
  from a report's arrival to the round that takes it is thus at most the larger
  of `JOB_POLL_INTERVAL` and the time of one round, from reading the clock to
  the start of the next wait, plus the host's wake-up latency. While that number
  is above 0, the loop wakes at least every 16 ms. A frame can take longer than
  16 ms, so 16 ms alone is not a bound.
- A job cancelled while queued ends `cancelled` as soon as the job layer
  accepts the cancellation, or with its report if it [changes the
  context](#encodings-and-committed-changes-in-reports), and it is counted
  until no further report about it is to come. For the calculator, that is when
  the backend is done with the job and its place is free.
- The headless backend's wait returns according to the virtual clock, and the
  order in which jobs complete comes from the release plan of a [script
  test](#headless-backend-and-scripts).
- Polling is used while job reports cannot arrive through the platform's wait.
  These rules are reconsidered when krepi's job service becomes the job layer's
  backend on the device; if reports then arrive through the platform's wait,
  the event loop stops polling.

### Dispatch and hit testing

- The first release has only keyboard input, and only key events go through
  dispatch. A key event that passes the [focus check](#focus) is dispatched as
  described below. Other input is delivered without dispatch: focus in and focus
  out go to the region's root, surface changes to the surface's holder, due
  timers to their requester, and job reports to the application as messages, for
  `update` to hand to the result slot.
- The command tables resolve a key event to a command. Dispatch starts at the
  focused control, the target; if it does not handle the command, its ancestors,
  the region's root and the application are tried in turn, bubbling, and the
  first that handles it ends dispatch.
- Every key event has exactly one outcome, written into the event handling
  record: dropped with its reason, handled with its handler, or unhandled. A
  key that a control [defers](#measured-leaves) gets its outcome in the round
  that decides it; each round in which it waits records a line that starts with
  `deferred key` and states no outcome.
- Controls of the first release receive no raw key events. The enum of dispatch
  phases is `#[non_exhaustive]`; a new phase is a design change, and an existing
  control returns unhandled for a phase it does not know.
- Hit testing is a geometric query over layout results: given a surface and a
  point, it returns the path from the root to the control hit, or nothing. Boxes
  are moved by their ancestors' scroll offsets and clipped by all ancestors; a
  box includes its left and top edges but not its right and bottom edges. Where
  boxes overlap, the last in drawing order is hit, and a control that draws
  nothing is never hit. Hit testing uses the [numeric
  representation](#numeric-representation), is a pure function and in the first
  release is called only by tests. Pointer dispatch is defined with the pointer
  bodies of the event record.

### Focus

- Each surface maintains window-level focus state in `FocusTable` and may
  attach a `FocusTree` and `FocusManager` via `Runtime::attach_focus_nav` for
  multi-region, multi-page, and multi-scope Tab and pure-integer four-way
  spatial navigation (while unattached surfaces keep the single-region view
  focus model).
- Focus in and focus out are platform events that carry the epoch and the focus
  generation. The framework enforces single-focus-holder semantics across
  surfaces, tracks held keys per surface, and synthetically releases held keys
  whenever focus leaves a surface or region (suppressing trailing repeats,
  long-presses, and orphan releases until a fresh press arrives).
  `Event::SurfaceClosed` clears the closed surface from `FocusTable`,
  `layouts`, `drawn`, and `pushed` accessibility state and returns focus along
  its surviving parent chain while advancing the restored ancestor's
  `RegionGen`.
- The framework checks focus stamps in one place, after it takes platform events
  and before dispatch; controls and regions do not check them. For each surface
  it records the epoch and the focus generation of the latest focus in and
  whether the surface holds focus. A key event whose epoch, focus generation,
  or region generation differs from them, or that arrives for a surface without
  focus, is dropped, counted by that reason and written into the event handling
  record.
- The focus generation and the epoch are each a `u64` newtype in the shared
  types crate, `Copy`, which the framework compares only for equality. How their
  values are produced and change, and what happens when they run out, is defined
  by the display server's trusted core, as
  [epoch and focus generation](#epoch-and-focus-generation) describes; the
  framework carries them in the outer layer of platform events.
- A region level of focus generation tracks focus moves within the framework.
  `RegionGen(u64)` only increases and
  never wraps; a focus change that would pass `u64::MAX` is rejected.
  `kosmo-ui::focus::FocusTable` combines `(Epoch, FocusGen, RegionGen)` into the
  effective focus stamp (`EffectiveGen`) and counts region-generation drops
  under `Dropped::RegionGeneration`: a key event is dispatched only when its
  epoch, its surface's focus generation and its region's generation all equal
  the current values, and a focus change within the framework or the
  destruction of a region each increases `RegionGen` by 1. At the start of a
  round, every buffered key event taken in that round receives the region
  generation current at round entry; if an earlier key in the same round
  triggers a focus move that increments `RegionGen`, all remaining buffered key
  events of that round are dropped rather than re-stamped with the new
  generation. A key that [waits for the next round](#measured-leaves) is not
  re-stamped either: it keeps the region generation of the round that first
  took it. `SurfaceManager` coordinates framework-side `Popup`, `Dialog`,
  and `Overlay` positioning, output clamping, cascade closure, and stacking
  queries (`Overlay` strictly above application `Dialog`) inside `kosmo-ui`.

### Commands and key bindings

- A command is a value: an identifier and its parameters. Identifiers are
  constants in namespaces: the framework's shared commands have one, and an
  application's own commands carry the application's namespace.
- Binding tables are constant data, compiled in. Each context can have one
  table, and the framework's minimal key map is the outermost. A table that maps
  one key meaning and set of modifiers to two commands is an error, which a unit
  test checks. Keys that the shell reserves are taken by the display server, so
  the framework has no "reserved" outcome.
- Each command states whether it repeats: moves and deletions repeat;
  submitting, templates and cancelling do not, and they ignore repeat events.
- The display server's key maps turn HID usages and layer state into key
  meanings and produce repeat and long press. The framework's key maps use only
  key meanings, never physical usages, and ignore the high 8 bits of `ModSet`.
  Framework scripts write key meanings directly, so framework tests do not
  depend on the server's key maps.
- A binding names a named key, a character, or any character, which then becomes
  the command's parameter. It lists the Shift, Ctrl, Alt and GUI modifiers it
  needs, read from the low 8 bits of `ModSet` without distinguishing left and
  right, and the event's modifiers must equal them. A character binding ignores
  Shift, because the display server has already applied it to the character.
- Press triggers a binding; Repeat triggers only repeating commands; Release,
  synthetic or not, triggers nothing. The first release has no LongPress
  bindings.
- Lookup goes along the focus chain from the innermost table outwards, ending
  with the minimal key map, and the first table with a match gives the command.

The minimal key map has five `NamedKey` bindings, three local undo/redo
bindings (`Ctrl+Z`, `Ctrl+Y`, and `Ctrl+Shift+Z`), and the any-character
insertion binding:

| Key meaning | Entry / Modifiers | Command | Repeats |
| --- | --- | --- | --- |
| Move the cursor left | `Left` | `MoveLeft` | Yes |
| Move the cursor right | `Right` | `MoveRight` | Yes |
| Delete backwards | `Delete` | `DeleteBackward` | Yes |
| Submit the current line | `Execute` | `EvaluateSelection` | No |
| Cancel the current job | `Cancel` | `CancelJob` | No |
| Undo local edit | `Char('z')`, `Ctrl` | `Undo` | No |
| Redo local edit | `Char('y')`, `Ctrl` | `Redo` | No |
| Redo local edit | `Char('Z')`, `Ctrl+Shift` | `Redo` | No |
| A character `c` | `Char(c)`, a `KeyMeaning` rather than an entry | `InsertText(c)` | Yes |

- Entries get their numbers when they are written into `kosmo-types`, and other
  entries are added by the same rules.
- `Cancel` is the application's cancel key, apart from the display server's part
  of the stop key. The host keys that produce these meanings are in the display
  server's [host key map](#host-key-map).
- Beside `MINIMAL_KEY_MAP`, `kosmo-ui` provides `FOCUS_NAV_BINDINGS` (six
  conflict-free bindings: `Ctrl+]`/`Ctrl+[` for `FocusNext`/`FocusPrev` and
  `Alt+Up/Down/Left/Right` for four-way spatial navigation) and
  `OVERLAY_BINDINGS` (`Cancel` for `DismissOverlay` inside active overlay
  scopes). `CURSOR_LINE_BINDINGS` is the table of a control whose cursor moves
  up and down: it shadows the scrolling that `HOST_KEY_MAP` and
  `DEVICE_KEY_MAP`, the [key maps of the
  profiles](features/framework/runtime.md#separate-host-and-device-key-maps-and-scroll-commands), give `Up` and
  `Down`, and where the cursor can go no further the command goes on to the
  application.

### Platform interface

The platform interface is in `kosmo-platform` (layer F0). It has ten traits:
the root trait `Platform` has `EventSource`, `Clock`, `SurfacePort`,
`Presenter`, `Capabilities`, `ResourceProvider`, `AccessibilitySink` and
`ClipboardPort` as supertraits and adds only `shutdown`, and
`PlatformTestHooks` has `Platform` as its supertrait. Release 0.2 extended the
0.1 interface compatibly by adding `ClipboardPort`, adding
`Presenter::request_frame`, and extending the `#[non_exhaustive]` enums
`PlatformEvent`, `SurfaceRole` and `FaultPort`. A backend is one value. `run`
is generic over `P: Platform`, and the conformance suite and the script runner
over `P: PlatformTestHooks`. Backends implement the interface and never extend
it; their constructors and inherent methods are only for whoever builds them.

| Trait | Methods (sketch) | Used by |
| --- | --- | --- |
| `Platform` | `shutdown(&mut self) -> Result<(), PlatformError>` | `run` and drivers |
| `EventSource` | `wait(&mut self, deadline: Option<MonoTime>, out: &mut Vec<PlatformEvent>) -> Result<WaitEnd, PlatformError>` | `run` and the single-round entry, once per round |
| `Clock` | `now(&self) -> MonoTime` | `run` and the single-round entry, once per round |
| `SurfacePort` | `create_surface(&mut self, req: SurfaceRequest) -> Result<SurfaceId, PlatformError>`; `destroy_surface(&mut self, s: SurfaceId) -> Result<(), PlatformError>` | The application skeleton, which creates main and auxiliary surfaces and destroys them before `shutdown` |
| `Presenter` | `buffer(&mut self, s: SurfaceId) -> Result<PixelBufferMut<'_>, PlatformError>`; `present(&mut self, s: SurfaceId, damage: &[DamageRect]) -> Result<(), PlatformError>`; `request_frame(&mut self, s: SurfaceId) -> Result<(), PlatformError>` | `run`, for presentation and frame pacing |
| `ClipboardPort` | `set_clipboard(&mut self, surface: SurfaceId, snapshot: ClipboardSnapshot) -> Result<(), PlatformError>`; `get_clipboard(&mut self, surface: SurfaceId, wanted_type: &str) -> Result<Option<ClipboardData>, PlatformError>` | `run` and applications, for eager-snapshot clipboard copy and paste |
| `Capabilities` | `caps(&self) -> PlatformCaps`, which reports only the accepted pixel formats and the output size | The application skeleton, which chooses the buffer format and the initial size |
| `ResourceProvider` | `resource(&self, id: ResourceId) -> Result<&[u8], PlatformError>` | `run`, which obtains the fonts before the first round |
| `AccessibilitySink` | `update(&mut self, surface: SurfaceId, update: TreeUpdate) -> Result<(), PlatformError>` | `run`, after the accessibility pass |
| `PlatformTestHooks` | Test builds only: `inject(&mut self, e: PlatformEvent) -> Result<(), PlatformError>`, `advance_to`, `read_back`, `inject_fault`, `a11y_tree` | The conformance suite, the script runner and accessibility queries |

- `EventSource` returns `Key { surface, stamp, event }`, a
  delivered key event with its focus stamp `Stamp` (the epoch and the focus
  generation); `FocusIn` and `FocusOut` with their stamps;
  `Configure { surface, size }`; `Released { surface }` when a presented
  buffer is given back; and five extended `PlatformEvent` variants (in the
  `#[non_exhaustive]` enum):
  - `Frame { surface, hint: FrameHint }`, where
    `FrameHint { target_time: MonoTime, interval_ns: u64 }` (`Copy, Eq`) paces
    drawing after `Presenter::request_frame` (which validates a live surface
    with `StaleHandle` and coalesces duplicate pending requests per surface);
  - `PresentationFeedback { surface, commit_seq, outcome: PresentationOutcome }`,
    where `#[non_exhaustive] PresentationOutcome` has
    `Presented { time: MonoTime }` and `Discarded` (omitting device-only
    hardware fields on hosts). `commit_seq` counts the successful `present`s of
    that one surface, from 1 and without a gap, whatever numbers the display
    protocol gives them; `Discarded` with `commit_seq` 0 is about no one commit
    and asks for a whole redraw after the backend lost events;
  - `SurfaceClosed { surface: SurfaceId }`, notifying closure or dismissal of a
    surface;
  - `SurfaceLost { surface: SurfaceId, new_epoch: Epoch }`, emitted per
    invalidated surface after a server restart and reconnection so the client
    destroys and recreates its surfaces and repaints a full frame;
  - `CapsChanged { caps: PlatformCaps }`, emitted when logical output
    capabilities change and updating what `caps()` reports.
  Lifecycle, memory pressure and pointer events are not returned in 0.1 or 0.2,
  and events carry no trace number on the platform interface. A wait ends with
  `Events`, `Deadline` or `Idle`; only a backend that never blocks returns
  `Idle`.
- `ClipboardPort` uses immutable value snapshots
  (`ClipboardSnapshot` and `ClipboardData`) matching the display server's
  eager-snapshot clipboard model, gated on the focused surface, with fixed
  bounds `MAX_CLIPBOARD_BYTES = 4_096`, `MAX_CLIPBOARD_TYPES = 8` and
  `MAX_CLIPBOARD_TYPE_LEN = 64`. Requests above those bounds return
  `Exhausted` without changing clipboard state; empty, duplicate or invalid
  MIME type strings return `InvalidArgument`; a destroyed surface returns
  `StaleHandle`; non-focused surfaces are rejected; and an empty clipboard or
  unmatched MIME type returns `Ok(None)`.
- A buffer is `PixelBufferMut { desc: BufferDesc, bytes: &mut [u8] }`, which
  borrows `&mut self`, so the type ensures that nothing writes to it after
  presentation. A presented buffer that has not been released is not handed out
  again; with no free buffer, `buffer` returns `Busy`. [Pixel formats and
  buffers](#pixel-formats-and-buffers) defines `BufferDesc` and the formats.
- `PlatformError` is kosmo's own `#[non_exhaustive]` enum with the kinds
  `Unsupported`, `StaleHandle`, `InvalidArgument`, `Busy`, `Exhausted`,
  `Disconnected`, `NotFound` (a missing resource) and `Backend`; release 0.2
  adds zero new error variants. Applications of the first release do not request
  exit: when `wait` returns `Disconnected`, `run` calls `shutdown` and returns.
- The interface allows several surfaces. The enum of surface roles is
  `#[non_exhaustive]`, and events, `Presenter` and `AccessibilitySink` name a
  surface by its `SurfaceId`. `SurfaceRole` supports `Main`,
  `Popup { parent: SurfaceId, anchor: DamageRect }`,
  `Dialog { parent: Option<SurfaceId>, modal: bool }` (forbidding an `Overlay`
  parent or any ancestor chain containing an `Overlay`) and `Overlay`, validates
  live `parent` handles (`StaleHandle`) and valid anchor rectangles
  (`InvalidArgument`), and caps concurrent surfaces at `MAX_SURFACES = 8` (with
  creation above 8 returning `Exhausted`).
- The number of events returned by one wait, of rectangles in one
  presentation, of surfaces, of clipboard bytes and types, of queued
  injected events and of accessibility nodes per surface is bounded, with the
  values that [bounds](features/framework/platform-interface.md#bounds) lists.
  Events beyond the bound wait for the next wait; any other operation beyond a
  bound returns `Exhausted` and changes nothing.
- Signatures hold only kosmo values such as `MonoTime`, `ResourceId` and
  `PlatformError`. Events, requests and capabilities are plain values that can
  be compared and recorded, without host or krepi types and without callbacks.
  `run` returns an exit status; exit codes exist only at the program's entry.
- `kosmo-platform` depends only on the shared types crate and on AccessKit,
  which it re-exports. It depends neither on other crates of `framework/` nor on
  `kosmo-proto`, `kosmo-client` or any display server crate, and no type of the
  raster or text libraries appears in it.
- Only `run` and drivers hold handles of the platform interface; `update`,
  `view` and the drawing entry cannot reach any of its traits.
- `PlatformTestHooks` and the backends' implementations of it compile only under
  a feature that is off by default and that `kosmo-ui`, the control crates and
  the program never enable in ordinary builds, so applications, the framework
  core and controls cannot inject events, advance the clock or read buffers
  back. A driver that builds the headless backend may use its inherent methods.
  `read_back` returns the last presented buffer with its description, and
  `kosmo-testkit` computes its digest. `inject_fault` injects platform failures
  such as a missing resource—including `FaultPort` variants `RequestFrame`,
  `SetClipboard` and `GetClipboard` on both backends—and `a11y_tree` returns
  the tree that the backend kept. `inject` also accepts `Frame`,
  `PresentationFeedback`, `SurfaceClosed`, `SurfaceLost` and `CapsChanged` so
  headless scripts drive frame pacing, auxiliary roles, output changes and
  surface rebuilds deterministically.
- `kosmo-platform` and both backends read no files and are core libraries; they
  have `#![forbid(unsafe_code)]` and are not pure core. `kosmo-testkit` reads
  script files and is a boundary crate for files.
- `kosmo-backend-headless` and `kosmo-backend-display` both implement all ten
  traits and pass all 26 conformance requirements (`1..=26`) and all 26
  single-defect wrappers (`defect_01`–`26`) via `check_with_support` and
  `run_subset_with_support` — `kosmo-backend-display` under `DISPLAY_SUPPORT`
  (`overlay_role: true`, `request_frame: true`, `clipboard: true`) with zero
  remaining tracked `Unsupported` placeholders. Only on `Session` v1 peers
  that do not advertise v2 globals do `request_frame`,
  `subscribe_output_updates`, and `ClipboardPort` return
  `PlatformError::Unsupported` without mutating state (see
  [protocol v1 compatibility fallbacks](features/framework/display-backend.md#protocol-v1-compatibility-fallbacks)).
  Text input, lifecycle and memory pressure stay out of the 0.1 and 0.2
  platform interface; adding a trait, a method or an event kind is a design
  change.

### Headless backend and scripts

- The framework has exactly two backends, the headless backend
  `kosmo-backend-headless` and the display server backend
  `kosmo-backend-display`. They implement the same traits, `ResourceProvider`
  included, implement `PlatformTestHooks` in test builds and pass the same
  conformance suite. The framework has no host window backend.
- The headless backend has no threads and never blocks. `wait` returns `Events`
  when events are due, otherwise `Deadline` when the deadline has been reached,
  otherwise `Idle`.
- Its clock and input come only from the driver: in tests through `advance_to`
  and `inject`, otherwise through inherent methods with the same meaning. The
  backend never advances its clock.
- Each surface has one buffer. `present` records the buffer and the update
  regions and queues `Released`; the buffer is given back by the next wait
  that returns `Released`, and until then `buffer` returns `Busy`, so a
  driver writes a buffer again only after its release, as with the display
  server backend. The backend keeps the tree that `AccessibilitySink`
  receives, and `ResourceProvider` returns the resource table given at
  construction. Once the main surface exists, the backend queues `Configure`
  and `FocusIn`, so a script of key presses needs no focus line.
- The headless frontend is the script runner of `kosmo-testkit` (layer F0) with
  the headless backend. The runner reads scripts of delivered key events and
  applies them line by line, advancing the framework round by round through the
  single-round entry; the backend receives only the events injected into it. At
  each checkpoint the runner runs the framework until it is idle: the backend
  returns `Idle`, no key is deferred, and every job report that the test's
  release plan has let through has been delivered. It then writes three
  records, the view model record, the display lists and the pixel digests, in a
  fixed order with ordered containers, so two runs of one script write
  byte-identical records.
- The runner is generic over `PlatformTestHooks` and a driver trait.
  `kosmo-testkit` also provides call probes, so it obtains records and display
  lists only through the driver trait and does not depend on `kosmo-render`, and
  `kosmo-platform` has no probes. The same-layer dependency of `kosmo-testkit`
  on `kosmo-platform` is listed in the layout table.
  Tests never sleep or read the wall clock.

Besides key lines, which follow the [event record](#time-decoding-and-scripts),
a script has these lines; [event
scripts](features/framework/platform-interface.md#event-scripts) gives the
text format, which is fixed with the runner:

- a header with the format version and the size and pixel format of the main
  surface;
- time lines, which advance the virtual clock and only increase it, as the time
  of a key line also does;
- focus lines, only in scripts run through the framework alone;
- frame-request (`request-frame`), presentation-feedback (`feedback`), surface
  lifecycle (`surface`), and capability-update (`caps`) lines for framework
  scripts exercising frame pacing, auxiliary roles, surface loss/rebuild and
  output changes;
- checkpoint lines, which run the framework until it is idle and write the three
  records.

Scripts hold input only:

- Platform failures are injected through `inject_fault`, never written in
  scripts.
- The order in which jobs complete is not written in scripts. A test gives the
  controllable job-layer backend a release plan as part of the same test code,
  keyed only on what the client sees: the submission order of jobs, the
  positions of gates and their release conditions, which are another job
  reaching its terminal state or the n-th key event of the event handling record
  being handled, but never virtual time. A script run through both the headless
  framework and the headless display server therefore uses the same plan in both
  runs.
- The key lines of a script run through both are presses and releases only,
  without repeats or long presses; such a script may also hold time and
  checkpoint lines, which the runner on the display server side must interpret
  too.
  A script run through the framework alone may write repeat lines.
- A key line of a script run through the framework alone may state the outer
  focus stamp (`stamp=`) and target surface (`surface=`), both outer fields of
  the framework's script format that do not change `KeyEvent`,
  and `inject` accepts events with any stamp. A test that input of an earlier
  focus generation never reaches a new view thus leaves focus, enters again with
  a new generation and then delivers a key with the old one.

### Display server backend

- `kosmo-backend-display` implements the platform interface through the client
  library `kosmo-client` (layer F0) and the client transport port, and is
  generic over the transport. It is single-threaded: `wait` calls the
  transport's wait with the same deadline, which the
  [client transport port](#client-transport-port) provides.
- In the first release it covers one session with its main surface; submission
  with update regions, writing a buffer again only after its release; key events
  with their focus stamps; events of an earlier epoch, which `kosmo-client`
  drops; and disconnection, after which it returns `Disconnected` without
  panicking. Its `Clock` returns the injected clock, and `ResourceProvider` the
  resource table given at construction.
- In production builds `AccessibilitySink` counts updates and drops them; only
  test builds keep the tree and implement `PlatformTestHooks` through an
  in-process channel.
- It may depend on the provisional protocol crate and on `kosmo-client`, never
  on the server crates of `display/`.
- `DisplayBackend` implements all ten traits of `kosmo-platform`, wiring
  `FrameCredit` pacing, `PresentationFeedback`, `ClipboardPort` over
  `InterfaceId::Clipboard`, `Popup`/`Dialog`/shell-role `Overlay` surfaces,
  `subscribe_output_updates()` delivering `CapsChanged`, and automatic session
  reconnection (`DisplayBackend::reconnect()`, `from_transport_with_reconnect`,
  bounded `<= 400 ms` real-clock backoff in `connect()`, `SurfaceLost` emission
  and 0-wire-frame `destroy_surface` cleanup, with the connector closure kept
  outside the six-method `ClientTransport` trait). Only on `Session` v1 peers
  that do not advertise v2 globals do those v2 extensions return
  `PlatformError::Unsupported` without mutating state. The shell extension's
  events do not pass through this backend: `kosmo-client` hands them to a
  dedicated shell event queue, as [shell extension](#shell-extension)
  describes.

### Accessibility

- Controls produce AccessKit nodes in the accessibility pass, and `kosmo-ui`
  builds one tree per surface, without a schema of its own. The tree has one
  node for each control, whose identifier is derived deterministically from the
  control's identity, one to one, and is never reused. A text input that gives
  its text run has a second node, a text run below its own, whose identifier is
  that of the control with bit 63 set. Bounding boxes, scroll offsets and
  scroll ranges are converted exactly from the [numeric
  representation](#numeric-representation) to floating point.
- `kosmo-platform` is the only crate that depends on AccessKit directly, and it
  re-exports AccessKit; other crates use the same version through the re-export.
- After the accessibility pass and before presentation, `run` pushes one
  AccessKit `TreeUpdate` through `AccessibilitySink` for each surface that
  changed. The first update holds the whole tree, and focus changes come with
  the updates. The framework pushes only updates: it keeps every node of each
  surface's tree as of its latest update, only to work out the next update, and
  queries read the whole tree that the platform side keeps. After a push that
  fails, the next update of the surface holds the whole tree again, and the
  frames of the round wait to be presented.
- The focus of a tree is the control that the view marks as focused, or the
  root without one. Whether the surface holds focus is not part of the tree.
- The number of nodes per surface is bounded; an update beyond it returns
  `Exhausted` and leaves the tree unchanged.
- Every control has a role. By default a text leaf is a label named by its text,
  a scroll container a scroll view, a scroll list a list, and a row, a column, a
  grid, a flex container, a fixed-height container, a band, a frame, a measured
  leaf, a fixed-size leaf or an empty leaf a generic container without a name; a
  control may set its own role, name, value and state. In the first release,
  each kind of control whose mapping the tests of the accessibility pass check
  has a role and a name, while containers may stay unnamed; the tests of an
  application check that every control of its window has a role and a name, as
  those of the one-line calculator `kosmo-calc` do. The tree is built but
  connected to no assistive technology of the system, and there are no action
  requests.
- Test queries are in `kosmo-testkit`. A test reads the tree that the backend
  kept through `a11y_tree(surface)` and queries it by role and name; no match
  and more than one match are distinct failures. Tests thus query the tree that
  the platform received. [Accessibility](features/framework/accessibility.md)
  describes the tree, its updates and the queries as they work.

## Rendering, text and determinism

These rules make the same input give byte-identical display lists and pixels on
every host. Drawing produces display lists; `kosmo-render` rasterizes them on
the CPU, and `kosmo-text` shapes text and lays it out. Both crates are in layer
F0 and are core libraries.

### Renderer interface

- The renderer interface is a trait of `kosmo-render`, provisionally
  `Rasterizer`. The raster library is one implementation of it, and no type of
  the library appears in the shared types crate, the platform interface or
  display lists.
- One call draws one frame from a display list, the update region, read-only
  glyph coverage and images into a target that holds the previous frame, and
  writes only inside the update region. A second entry fills an outline into an
  8-bit coverage mask. `render` returns a deterministic work count, and both
  entries return a distinct error: a limit exceeded, an unsupported command or
  a missing glyph.

```rust
pub trait Rasterizer {
    fn render(&mut self, list: &DisplayList, damage: &Damage,
              glyphs: &dyn GlyphCoverage, images: &ImageStore,
              target: &mut RenderTarget) -> Result<WorkCount, RenderError>;
    fn fill_coverage(&mut self, outline: &Path, out: &mut CoverageMask)
        -> Result<(), RenderError>;
}
```

- The interface's documentation states in one place the pixel semantics of each
  command, the order of clipping and transformation, and how drawing is clipped
  to the update region. The raster library and a per-pixel reference
  implementation implement the trait, and tests are generic over it: with the
  raster library, redrawing only the update region must give the same bytes as
  redrawing the whole frame, and fixed scenes must give the same pixels with
  both implementations. The reference implementation supports only the commands
  that those scenes use and reports the others as unsupported.
- Glyph commands carry only the font, the size, the glyph identifier and a
  position in the [numeric representation](#numeric-representation); display
  lists hold no bitmaps. The glyph cache of `kosmo-text` holds coverage masks,
  filled through `fill_coverage` by the same library that draws shapes and
  prepared before drawing; a glyph missing at drawing time is an error. The
  trait through which the renderer reads coverage, provisionally
  `GlyphCoverage`, is defined in `kosmo-render` and implemented by `kosmo-text`;
  the layout table lists `kosmo-render` in the `same-layer` of `kosmo-text`.
- Rasterization starts no threads and reads no clock and no file.
- These rules assume rasterization on the CPU. If the rendering path on the
  device does not rasterize on the CPU, the renderer interface, the raster
  library and the pixel formats are reconsidered, together with whether display
  lists can be serialized to the display server.

### Raster library

- `kosmo-render` rasterizes with vello_cpu 0.4.0, on one thread, as the
  implementation of the renderer interface. Its default features are off;
  `u8_pipeline` and `libm` are on; `std`, `multithreading`, `png`, `text` and
  `f32_pipeline` stay off.
- Without `text`, vello_cpu reads no fonts. Glyph outlines come from skrifa, and
  vello_cpu fills their coverage through `fill_coverage`, as it draws shapes.
- Partial redraws use the library's default drawing, with which redrawing only
  the update region gives the same bytes as redrawing the whole frame:
  `kosmo-render` records the frame once and rasterizes each rectangle of the
  update region as a cut-out of it. A render context of only the rectangle's
  size would not give the same bytes, because the `u8` pipeline rounds a
  source that is not opaque differently inside a shape and near its edges,
  and which pixels count as near the edges depends on where the context
  starts.
- The SIMD level is given explicitly through vello_cpu's `RenderSettings` as
  Neon, the baseline common to the target platforms, instead of the default,
  which detects the level at run time; on another architecture, which is not
  a target platform, it is the compile-time baseline of the target.
  Conversion between pixel formats does not use library functions that detect
  the level themselves; the shared [conversion
  function](#pixel-formats-and-buffers) converts.
- vello_cpu's sizes are `u16`, so a buffer is at most 65,535 pixels wide and
  high, and the [buffer limit](#pixel-formats-and-buffers) lies within that.
- guillotiere 0.7.0, a dependency of vello_cpu that cannot be turned off, states
  its license as `MIT/Apache-2.0`, which is not a valid SPDX expression, so the
  deps step requires a license exception for it: the allowlist of the framework
  lists one that reads it as `MIT OR Apache-2.0`, with its reason.

### Glyphs

- Outlines are read only with skrifa. Coverage is 8-bit grayscale by area, with
  the nonzero winding rule. There is no LCD subpixel rendering, because product
  screens may rotate, their subpixel order is unknown and it would break
  determinism; there is no gamma correction and no emboldening.
- Glyphs are not hinted, and the hinting instructions of fonts never run.
  Advances do not depend on outlines, and the layout of text never reads
  outlines. [Math typesetting](#layout-interface) alone reads the ink bounds of
  glyphs, in the same fixed-point type.
- Vertically a glyph has one position: the baseline is rounded to a whole pixel.
  Horizontally it has four offset steps, 0, $1/4$, $1/2$ and $3/4$ of a pixel.
  The origin `x` of a glyph, an integer in the numeric representation, is
  rounded to the nearest quarter pixel as `q = (x + 8) >> 4` with an arithmetic
  shift; the whole pixel is `q >> 2` and the step `q & 3`.
- The coverage cache is the glyph cache of `kosmo-text`, keyed by the
  `GlyphKey` of `kosmo-render`: the font, the glyph identifier, the size in the
  numeric representation and the horizontal step. The font stands for the
  digest of the font asset. It is a `FontId` of the font set that holds the
  cache, which is built with the set and dropped with it, and a font set built
  from other bytes starts with an empty cache of its own, so within one cache a
  `FontId` names the bytes of one font. `kosmo-text` takes no digests at run
  time: the asset manifest and the tests of whoever builds a font set keep its
  bytes those of the bundled files.
- The cache holds at most 4,096 entries, each step of a glyph an entry of its
  own, and 4 MiB of coverage values, the widths times the heights of its masks
  added together, which it counts itself. `FontSet::prepare` fills the masks
  of a display list before it is drawn, as one frame: it marks the keys of the
  list as used in the frame, and when a new mask would exceed a limit, it
  evicts the entries that the frame does not use, in ascending order of the
  frame that last used them and then of their key, until the mask fits. A
  frame whose own masks exceed a limit is refused with a distinct error
  before any of them is allocated: a frame with more keys than entries before
  any outline is read, and otherwise one whose masks exceed the bytes,
  counting those of its keys that the cache already holds and measuring the
  others from the bounds of their outlines. Sizes are from 1 to 256 pixels per
  em, so that one mask stays small beside the limits.
- A mask is the unhinted outline that skrifa reads at the glyph's size, moved
  right by the step and filled through `fill_coverage`, so dropping masks and
  filling them again gives the same pixels.
- The size reaches skrifa in the numeric representation, so the pixels per em,
  the size divided by 64, is an exact binary fraction. skrifa gives the points
  of an unhinted outline, TrueType or CFF, as multiples of $1/64$ pixel, so
  both enter the numeric representation without loss. The interface fonts are
  TrueType; the [math font](#math-font) is CFF.

### Text stack

- `kosmo-text` uses parley 0.13.0 for shaping, through harfrust, and for line
  breaking and paragraph layout, through parley_engine, by the Unicode line
  breaking algorithm with the data of icu_segmenter compiled in. fontique
  registers only the bytes of the fonts obtained through `ResourceProvider`.
  parley also provides hit testing and caret geometry, of which `kosmo-text`
  offers the horizontal place of a caret in a single line, `FontSet::caret_x`,
  and will offer the rest with the controls that use it.
- `FontSet::layout` lays out a paragraph in one of the two interface fonts at a
  size from 1 to 256 pixels per em, at a width of at most $2^{18}$ pixels or
  without one, and gives its lines, each with the bytes of the text that it
  holds, its baseline and its glyphs; `Paragraph::run` makes a glyph command of
  a display list of them. A word longer than the width stays whole on a line of
  its own.
- parley's default features are off, so its system font back end `system` is not
  built; `libm` is on; `std` and `complex-scripts` stay off. With `std`,
  fontique would bring in memmap2, which uses `libc` on Unix, and code that
  opens font files by path. Without it, the library's floating-point functions
  come from core_maths and the same `libm` as kosmo's [wrapper
  module](#transcendental-functions).
- `kosmo-text` reads outlines through skrifa 0.49.0, the version that
  parley_engine uses, as a direct dependency.
- parley lays text out in `f32`. Sizes and widths reach it as exact `f32`
  values, and at the exit of `kosmo-text` every position and length is
  multiplied by 64 and rounded once into the numeric representation, which is
  the only one used afterwards; parley's `quantize` option is off.
- Paragraphs have no font fallback and no bidirectional text; the paragraph
  direction is left to right, and a character that the font of a paragraph
  lacks becomes the font's `.notdef` glyph. The characters of formulas are not
  laid out as paragraphs and have a fallback of their own, in a [fixed
  order](#math-font).
- The tests of `kosmo-text` pin the glyphs of strings of both interface
  fonts, with mathematical symbols, combining characters, the four steps and
  three sizes, as the text of their display lists, and the lines of cases of
  line breaking as text. Each string also has a pixel golden, drawn through
  the glyph cache, and so have the characters of formulas together. Every run
  of the tests compares its drawings with the goldens, and one test lays the
  strings out again in a process of its own, so separate processes are
  compared, which covers the hash containers inside the text stack as the
  [hash containers](#determinism-rules) rule states.

### Fonts

- kosmo bundles unmodified OFL-1.1 fonts, without subsetting, in the asset
  directory of `kosmo-text`, `framework/text/assets/fonts/`, each in a
  directory of its own with its original license file: two interface fonts,
  Fira Sans, the proportional font for labels, results and the status area, and
  Fira Mono, the monospaced font for a formula that is too large to be edited in
  two dimensions and for aligned columns of numbers, and the [math
  font](#math-font), Fira Math. There is no CJK font.
- The files of the interface fonts are the static Regular styles
  `FiraSans-Regular.ttf`, version 4.203, and `FiraMono-Regular.ttf`, version
  3.206, from the google/fonts repository at commit `29b4ec6`; that of the math
  font is `FiraMath-Regular.otf`, version 0.3.4, from the release `v0.3.4` of
  the firamath/firamath repository. The asset manifest of `kosmo-text`,
  `MANIFEST.toml` in the asset directory, records the size, the SHA-256 digest,
  the source and the license of each font, the SHA-256 digest and the source of
  its license file and the font names that its copyright notice reserves, and
  the goldens step of `cargo xtask check` compares the directory with
  it, as [the font assets](../CONTRIBUTING.md#the-font-assets) describes.
  Variable fonts are not used, because taking an instance rewrites the file.
- Without fallback, each interface font covers every character of its role: the
  characters of the interface strings that
  `framework/text/tests/data/interface-strings.txt` lists for it, which a test
  of `kosmo-text` checks against that font. Fira Sans has no `□` (U+25A1), so
  no interface string contains `□`; the formula editing control draws its own
  mark for each hole, never the glyph of U+25A1, both where it sets a formula in
  the math font and where it draws one as text in Fira Mono. Fira Mono has no
  `∆` (U+2206) and no `⋅` (U+22C5), and monospaced interface strings do not use
  them. The math font covers alone the 162 characters that formulas can
  contain, a fixed list that a test of `kosmo-text` checks against it.

Fonts are loaded through the platform interface:

- `ResourceProvider::resource` returns the bytes of a resource. `ResourceId` is
  a kosmo value type that names a font by its file name in the asset manifest,
  which `kosmo-text` exports for every font, such as `SANS_FILE` and
  `MATH_FILE`.
- Before the first round, `run` and the single-round entry obtain the fonts of
  the manifest in a fixed order, Fira Sans, Fira Mono and Fira Math, and hand
  them to the font set constructor of `kosmo-text`,
  `FontSet::new`, which registers only them with fontique, with system fonts
  off. `kosmo-text` accepts only bytes, does not depend on `kosmo-platform`
  other than indirectly (with the feature `call-probes` only, through
  `kosmo-testkit`), holds no platform handle and stays a core library. Bytes
  that `FontSet::new` refuses, those that are not one whole font with the
  outlines that it takes, two fonts of one family, or a math font without the
  [tables that typesetting reads](#math-font), stop the shell with a distinct
  error before the first round; the shell does not check which fonts they are.
- The shell keeps the font set. Before it rasterizes a frame, it prepares the
  coverage masks of the frame's glyph runs in the glyph cache of the set and
  hands the cache to the rasterizer as the frame's glyph coverage.
- Each backend gets its resource table, from identifiers to bytes, from whoever
  builds it, and reads no files. The builder, a driver or the application's
  assembly, takes the bytes from the asset directory, with `include_bytes!`
  inside its workspace or by reading the files in a boundary crate; the expected
  digests are those of the asset manifest. The tests that run the shell on the
  headless backend embed the three files with `include_bytes!`, and a builder
  outside `framework/` takes the bytes that `kosmo-text` embeds and exports as
  `SANS_BYTES`, `MONO_BYTES` and `MATH_BYTES`.
- A resource missing from the table, or injected as missing through
  `inject_fault`, gives `NotFound` and changes nothing. If `run` meets one at
  start-up, it calls `shutdown` and returns a distinct exit status. The
  conformance suite checks that `ResourceProvider` returns the bytes given at
  construction.
- Mapping fonts from a read-only system image on the device later does not
  change this interface.

### Math font

Formulas use Fira Math 0.3.4, which is bundled unmodified under the OFL-1.1
with its license file. A character of a formula is taken from Fira
Math, then from the bundled Fira Sans, and is otherwise drawn as the `.notdef`
glyph of Fira Math. System fonts are never consulted and the order does not
depend on loading. Stretched glyphs, constants and spacing come from the math
font alone, and the two interface fonts take no part in this. Text keeps having
no fallback.

```rust
// kosmo-text
impl FontSet {
    pub fn new(sans: &[u8], mono: &[u8], math: &[u8]) -> Result<FontSet, FontSetError>;
    pub fn math(&mut self) -> MathFont<'_>;
}
pub enum FontSetError { UnsupportedOutlines(FontId), NoMathTable(FontId), SameFamily }

/// The math font, with the fallback to the sans font. Values are in design units except where `Fx` is written.
impl MathFont<'_> {
    pub fn constants(&self) -> &MathConstants;                       // all 56 values of the MATH table
    pub fn x_height(&self) -> i32;                                   // `sxHeight` of the OS/2 table
    pub fn glyph(&self, c: char, level: u8) -> FontGlyph;            // the font, the glyph and whether it is missing
    pub fn units_per_em(&self, font: FontId) -> u16;
    pub fn advance(&self, glyph: FontGlyph) -> i32;
    pub fn italics_correction(&self, glyph: FontGlyph) -> i32;
    pub fn kern(&self, glyph: FontGlyph, corner: Corner, height: i32) -> i32;
    pub fn variants(&self, glyph: FontGlyph) -> &[GlyphVariant];
    pub fn assembly(&self, glyph: FontGlyph) -> &[GlyphPart];
    pub fn min_connector_overlap(&self) -> i32;
    pub fn ink(&mut self, glyph: FontGlyph, size: Fx) -> Rect;       // the bounds of the outline, may be cached
    pub fn assembly_path(&mut self, pieces: &[GlyphPiece], size: Fx) -> Path; // each piece cut at its two heights
}
```

- The font set takes fonts with TrueType outlines (`glyf` and `loca`) and with
  CFF outlines (`CFF `). CFF2, fonts with bitmaps only and font collections are
  refused with `UnsupportedOutlines`, "the bytes of font {} are not one font
  with TrueType or CFF outlines", and so are bytes that are not exactly one
  font and a font without advance widths or whole character maps. A math font
  without a readable MATH table or without `sxHeight` is refused with
  `NoMathTable`, and so is one whose table states more entries than the limit
  that [text](features/framework/text.md#the-math-font) gives.
- Without hinting, the locked font library gives the points of both kinds of
  outline as multiples of $1/64$ pixel at every size, so they enter `Fx`
  unchanged. For CFF it scales to 26.6 integers first and widens them to 16.16
  afterwards.
- `level` is the script level, from 0 to 2; the rule `script_glyph_alternates`
  is applied here.
- `kern` looks the height up in the glyph's table for the corner, with heights
  $h_0$ to $h_{n-1}$ and values $k_0$ to $k_n$: a height below $h_0$ gives
  $k_0$, one from $h_i$ up to $h_{i+1}$ gives $k_{i+1}$, and one from $h_{n-1}$
  on gives $k_n$. Without a table it is 0.
- A missing glyph carries its mark; whoever draws the formula counts the marks.
  The font set keeps no count, which would change with every new layout.

### Pixel formats and buffers

`PixelFormat` and `BufferDesc` are in the shared types crate `kosmo-types`
(layer D0), which the display server's compositing and the framework's rendering
share. Both are fixed-size `Copy` types that never allocate. `PixelFormat` has
exactly four variants and is `#[non_exhaustive]`; adding or removing a variant
is a design change.

| Format | Layout |
| --- | --- |
| `Rgba8Premul` | Bytes R, G, B, A in memory order, with color premultiplied by alpha (wire code 1, DRM `ABGR8888`); the format that the raster library draws, and the canonical 0.2 alpha-capable format across translucent client surfaces, `kosmo-render` and `kosmo-compositor` |
| `Xrgb8888` | A little-endian 32-bit word with X, R, G and B from the high bits to the low bits, so bytes B, G, R, X in memory (wire code 2); X is always `0xFF` |
| `Argb8888Premul` | A little-endian 32-bit word with A, R, G and B from the high bits to the low bits, so bytes B, G, R, A in memory (wire code 4, DRM `ARGB8888`), with color premultiplied by alpha; kept for ARGB hardware planes and scan-out conversion |
| `Rgb565` | A little-endian 16-bit word with R in bits 15 to 11, G in bits 10 to 5 and B in bits 4 to 0 (wire code 3) |

- Packed formats are named as DRM fourcc codes are, by their components from the
  high bits to the low bits of a little-endian word; formats whose names end in
  `8` are named in memory byte order. The layout does not depend on the host's
  byte order. Colors are sRGB-encoded values.
- `BufferDesc { width: u32, height: u32, stride: u32, format: PixelFormat }`
  gives `stride` in bytes. The first byte of pixel $(x, y)$ is at
  `y * stride + x * bpp`, and row 0 is at the top. Construction checks that the
  width and the height are at least 1, that `stride` is at least `width * bpp`,
  and that `stride * height` neither overflows `u32` nor exceeds the buffer
  limit. Rotation is not part of the description.
- The buffer limit is two constants of `kosmo-types`: the width and the height
  are at most `MAX_BUFFER_SIDE`, 8,192 pixels, and `stride * height` is at most
  `MAX_BUFFER_BYTES`, $2^{26}$ bytes (64 MiB). `kosmo-types` checks them when a
  description is built, and the previous frame of `kosmo-render` stays within
  the same constants.
- `kosmo-render` keeps the previous frame as a tightly packed `Rgba8Premul`
  buffer and, before presentation, converts each damage rectangle into the
  target buffer. Repainting by buffer age for double buffering is done on the
  presenting side, which can convert any rectangle again.

`kosmo-types` provides one conversion function, from a source description, its
bytes and a source rectangle into a target, that never allocates. The display
server and `kosmo-render` share it and its test vectors. It covers the 12
ordered pairs of different formats, copies rows within one format, never dithers
and uses integer arithmetic only:

- between the two premultiplied formats it only reorders bytes;
- from a premultiplied to an opaque format it takes the premultiplied components
  as they are;
- from an opaque to a premultiplied format it sets alpha to 255;
- an 8-bit component `c` becomes 5 bits as `(c * 31 + 127) / 255` and 6 bits as
  `(c * 63 + 127) / 255`;
- a 5-bit or 6-bit component `v` becomes 8 bits as `(v * 255 + m / 2) / m`,
  where `m` is 31 or 63.

Release 0.2 enables `Rgba8Premul` (wire code 1, keeping `PixelFormat` at four
variants with zero new enum values) as the canonical alpha-capable format for
translucent client buffers, `kosmo-render` CPU rasterization (`u8_pipeline`)
and `kosmo-compositor` private copies and framebuffers, while keeping
`Argb8888Premul` for scan-out and hardware-plane conversion:

- **Compositing blend.** Inside each damage rectangle, `kosmo-compositor` blends
  premultiplied `Rgba8Premul` surfaces bottom to top with exact integer
  Porter-Duff Source-Over (`blend_source_over`): `src[3] == 255` takes `src`,
  `src[3] == 0` takes `dst`, and intermediate alpha computes
  `src[c].saturating_add(((dst[c] as u16 * (255 - src[3]) as u16 + 127) / 255) as u8)`.
- **Alpha goldens and 0.1 stability.** Five alpha/conversion goldens in
  `kosmo-render` and three translucent/multi-role/round-trip goldens in
  `kosmo-compositor` are generated exclusively by `cargo xtask golden` under the
  CPU rasterizer (16-byte little-endian `BufferDesc` header followed by raw
  pixel bytes, without image encoding) and verified with zero-tolerance SHA-256
  comparison via `cargo xtask golden --verify` (matching byte-for-byte between
  local runs and CI). Every 0.1 opaque-path golden remains byte-for-byte
  unchanged.

### Numeric representation

- Layout coordinates, layout, text positions and sizes and the geometry of
  display lists use one fixed-point type, provisionally `Fx`: an `i32` in units
  of $1/64$ pixel, the 26.6 format. It is in the shared types crate, written in
  kosmo without dependencies, and the layout queries of the editing structure
  use it too.
- Multiplication and division go through `i64` intermediate values. Rounding
  goes only through one function of the shared types crate: to the nearest
  value, with ties toward positive infinity, that is $\lfloor v + 1/2 \rfloor$;
  to whole pixels it is `(x + 32) >> 6`. From an `f32`, the function first takes
  the floor and then compares the exact fraction with $1/2$, using only
  operations that the [transcendental functions](#transcendental-functions)
  rules allow. A value that is computed exactly with another divisor, such as a
  point at which an outline is cut, in `i128`, or a reduced font size, is
  rounded once by the same rule where it is computed.
- Layout inputs (constraints, content sizes and scroll offsets) have absolute
  values of at most $2^{18}$ pixels, that is $2^{24}$ units, and larger ones
  are rejected at entry, except the size of a [measured
  leaf](#measured-leaves), which is cut to the bound. Fixed-point arithmetic
  checks overflow; a value out of range makes the whole layout or drawing
  return a distinct error and never panics.
- Fixed-point values meet external libraries only at these points. Into the
  raster library, `v as f32 / 64.0` is exact up to $2^{24}$ units, and
  conversion to `f64`, the type of vello_cpu's coordinates, is always exact; the
  buffer limit stays within that range. Glyph outlines enter
  as [glyphs](#glyphs) describes. parley's `f32` positions are multiplied by 64,
  which is exact, and rounded once by the rule above; widths passed to parley
  are converted to `f32` exactly. Accessibility bounding boxes, scroll
  offsets and scroll ranges are converted exactly.
- Floating point inside dependencies is examined when a library is chosen,
  because a check of kosmo's code cannot reach it.
- Layout trees and display lists are written out as integers of this
  representation, so golden display lists record exactly the numbers handed to
  the rasterizer.

### Transcendental functions

- The deterministic path is kosmo code that writes layout coordinates, layout
  trees, display lists, glyph positions, coverage or pixels. In the first
  release it is every target (`src/`, tests and examples) of `kosmo-types`,
  `kosmo-ui`, `kosmo-render`, `kosmo-text`, `kosmo-controls` and
  `kosmo-math-controls`; a later crate, such as `kosmo-math-layout`, is judged
  by the same definition, and the layout table marks each crate of the path
  `deterministic`. In
  `display/`, `kosmo-compositor` and later server modules that write pixels
  belong to it. `display/` needs no transcendental functions in the first
  release; if it needs them later, their source is a design change.
- On the deterministic path, transcendental functions are called only through
  one wrapper module, provisionally `det_math` in `kosmo-render`, which calls
  `libm` 0.2.16, pinned exactly. Its functions have only `f32` and `f64`
  signatures, each forwards to `libm` without an approximation of its own, and
  each has a unit test. A table may instead be generated offline as constants,
  with the command that generates it written beside it.
- `libm`'s `arch` feature, which dependencies enable through its default
  features, replaces only `fma`, `fmaf`, `rint`, `rintf`, `sqrt` and `sqrtf`
  with hardware instructions on AArch64. All six are correctly rounded, so the
  results are the same with and without it.
- Other code on the deterministic path uses only the basic floating-point
  operations `+`, `-`, `*`, `/` and `%`, `sqrt`, `mul_add`, and operations whose
  result is fully determined: `floor`, `ceil`, `round`, `round_ties_even`,
  `trunc`, `abs`, `signum`, `copysign`, comparisons, `div_euclid`, `rem_euclid`
  and `as` conversions. Minimum, maximum and clamping are written with explicit
  comparisons or on integers.

Clippy enforces these rules with the lists of the root `clippy.toml`, as
[the determinism lints](../CONTRIBUTING.md#the-determinism-lints) describes.
It rejects:

- a direct call to `libm` outside the wrapper module; only `kosmo-render`
  depends on `libm` directly, and `core_maths` or a similar crate is kept out
  by the allow entries of the layout table, since adding a package is a design
  change;
- an `f32` or `f64` method whose documentation has an "Unspecified precision"
  section. In toolchain 1.99.0 these are the 29 stable methods `powi`, `powf`,
  `exp`, `exp2`, `ln`, `log`, `log2`, `log10`, `abs_sub`, `cbrt`, `hypot`,
  `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `sin_cos`, `exp_m1`,
  `ln_1p`, `sinh`, `cosh`, `tanh`, `asinh`, `acosh` and `atanh` of `std` and
  `to_degrees` and `to_radians` of `core`, and the unstable `gamma`, `ln_gamma`,
  `erf` and `erfc`. `sqrt` and `mul_add` are correctly rounded and not listed;
- `algebraic_add`, `algebraic_sub`, `algebraic_mul`, `algebraic_div` and
  `algebraic_rem`, whose results are not deterministic;
- floating-point `min`, `max` and `clamp`, which may return either of two inputs
  that compare equal, such as `+0.0` and `-0.0`, while the sign of zero reaches
  the byte-exact output.

The check reports method calls, path calls and function pointers by the resolved
receiver type, so a method of the same name on a kosmo type is not reported.
Expected values in tests are written as constants. The check cannot be turned
off at a single place in the source, except in the wrapper module: the layout
step rejects the attributes that would, within the limits that [the layout
step](../CONTRIBUTING.md#the-layout-step) states for macros, which review
covers. Its list of
methods is generated from the toolchain's documentation and generated again when
the toolchain is upgraded. `no_std` does not replace the check: `core` already
has `to_degrees`, the `algebraic_*` methods, `min` and `max`, and its
floating-point math will become inherent methods.

The raster library and the text stack are built without `std` and with `libm`,
so the transcendental functions inside them come from the same `libm` 0.2.16 as
kosmo's wrapper module, in one version. With `std` they would call the host's
math library, which differs between macOS, glibc and newlib, the C library on
krepi, and reaches the pixels: kurbo, for example, computes round stroke joins
with `atan2`. When both `std` and `libm` are enabled, `std` takes precedence, so
one package of the workspace that enables `std` for these libraries switches
them back. The feature table of the allowed dependencies and a check of the
resolved features reject that. A library that cannot be built without `std` is a
design change and is listed with the external dependencies.

### Determinism rules

Besides the rules above:

- **SIMD and code generation.** The SIMD level of the pixel and text paths
  depends only on the compilation target, never on detection at run time; the
  raster library gets the level explicitly. Paths in dependencies that branch on
  target features other than `neon` are listed for each library when it is
  chosen. Builds add neither `-C target-cpu` nor `-C target-feature`. rustc by
  default neither contracts a multiplication and an addition into a fused
  multiply-add nor reorders additions.
- **Hash containers.** kosmo code on the deterministic path uses ordered
  containers, never `std::collections::HashMap`, `HashSet` or
  `std::hash::RandomState`, also through re-exports. Hash containers inside
  dependencies, whose seeds change from run to run, are covered by comparing
  golden digests across separate processes.
- **Threads.** The deterministic path starts no threads, and the libraries'
  threading features stay off; no package of the rayon or crossbeam families is
  allowed. Multithreaded rasterization is added only after showing that merging
  tiles does not depend on the number of threads.
- **Color.** Colors are 8-bit sRGB-encoded constants without color management.
  Compositing works on sRGB-encoded premultiplied values with the raster
  library's `u8_pipeline`. RGB565 is produced only when a buffer is submitted,
  by the conversion function, without dithering.
- **Font sources.** Fonts come only from the asset directory of `kosmo-text`
  through `ResourceProvider`, and system font discovery is off; the feature
  table rejects it.
- **Environment.** Output depends only on input. Nothing reads the locale or
  environment variables, line-breaking data is compiled in, options are
  constants, and records contain no wall-clock time.
- **Caches.** Each cache counts its own entries and bytes, each entry knowing
  its size, without the global allocator's statistics, and is bounded. Dropping
  a cache that can be rebuilt and rebuilding it gives byte-identical pixels.
  [The readings](features/framework/runtime.md#what-is-kept-between-rounds) are
  of four classes of what is kept between rounds, and a table names every place
  in the source that keeps something of one of them.
- **Finite values.** Layout trees, display lists and their serialization contain
  no NaN and no infinity, which are rejected at entry; the sign of a NaN is not
  deterministic.
- **Digests.** Pixel goldens come only from the CPU rasterizer. Pixels are
  compared by the SHA-256 of the buffer description and the raw bytes, without
  image encoding. The description takes 16 bytes: the width, the height, the
  stride and a format code, each a little-endian `u32`; the codes are 1 for
  `Rgba8Premul`, 2 for `Xrgb8888`, 3 for `Rgb565` and 4 for `Argb8888Premul`.
  `kosmo-testkit` computes the digests of presented buffers in this encoding
  with the `sha2` package, so the digest of a frame equals the digest that a
  golden's manifest lists for the same frame. Layout tree goldens are
  compared by the SHA-256 of their text as `LayoutTree::text` writes it, and
  work-count goldens by the SHA-256 of their deterministic text counts.
- **Pinning.** The toolchain and the chosen libraries are pinned exactly. Each
  upgrade is a pull request of its own, which updates the goldens by category,
  and the list of forbidden methods is generated again with a toolchain upgrade.
- **Authority.** Pixel, layout tree and work-count goldens have zero tolerance,
  and the check on GitHub-hosted runners is authoritative. The digests of a
  local run are compared with those of CI one by one, and a difference between
  hosts is a failure.

### External dependencies

The libraries chosen above enter as these direct external dependencies, which
the layout table lists for their crates. The enabled features and those kept
off are those of the declaration, which the `features` of the crate's allow
entry lists. The features after resolution, which its `resolved-features`
lists, can be more:
they include the features that a package turns on when Cargo lists it only
because a weak dependency feature names it, although the build compiles no such
package, as [the limits of the fetch and deps
steps](../CONTRIBUTING.md#limits-of-the-fetch-and-deps-steps) state. So
skrifa's resolved features are `autohint_shaping` and `libm`: glifo, an
optional dependency of vello_cpu that only its `text` feature turns on, depends
on skrifa with `autohint_shaping`, and Cargo lists it because the `libm`
feature of vello_cpu names `glifo?/libm`. Since the resolved features already
list it, the deps step would not see a build that turns on `autohint_shaping`.
The manifests of the framework turn it on in no build: the layout step lets no
feature of a member name a feature of an external dependency, so only the
declarations, which the allow entries compare, choose the features of skrifa.
`cargo tree -e features --all-features --workspace -i skrifa` for both targets
confirms it as a cross-check.

| Package | Version | Default features | Enabled features | Kept off | Crate |
| --- | --- | --- | --- | --- | --- |
| `vello_cpu` | `=0.4.0` | Off | `u8_pipeline`, `libm` | `std`, `multithreading`, `png`, `text`, `f32_pipeline` | `kosmo-render` |
| `icu_segmenter` | `=2.3.0` | Off | `compiled_data` | `std` and other optional features | `kosmo-text` |
| `parley` | `=0.13.0` | Off | `libm` | `std`, `system`, `complex-scripts` | `kosmo-text` |
| `skrifa` | `=0.49.0` | Off | `libm` | `std`, `autohint_shaping` | `kosmo-text` |
| `accesskit` | `=0.25.2` | Off; it has none | None | `serde`, `schemars`, `pyo3`, `enumn` | `kosmo-platform` |
| `num-bigint` | `=0.4.8` | On: `std` | None besides | `arbitrary`, `quickcheck`, `rand`, `serde` | `kosmo-math-model` |
| `libm` | `=0.2.16` | Off | None; `arch` and `default` after resolution, because other packages use `libm` with its default features | None | `kosmo-render` |
| `sha2` | `=0.11.1` | Off | None | `alloc`, `oid`, `zeroize` | `kosmo-testkit` |
| `sha2` | `=0.11.1` | Off | None | `alloc`, `oid`, `zeroize` | `kosmo-calc` (dev) |

`num-bigint` is a package that kalyx depends on too, in the same version. With
it `kosmo-math-model` writes [numbers in another
notation](#a-number-in-another-notation): the integers of an output line can
have a thousand digits, and long division, rounding and carrying on them would
otherwise need code and tests of kosmo's own. Rounding there is to nearest with
ties to even; coordinates keep the [rounding rule](#units-and-rounding).

- Each row is one direct dependency of one crate; a package that two crates
  depend on takes two rows.
- Changing the version or the features of a listed package is a pull request of
  its own, checked by the deps step, which compares the declarations with the
  allow entries, and with the goldens updated by category. The layout step
  keeps the features of members from changing the features of a listed
  package outside its declaration. Adding or replacing a package is a design
  change.

## Display stack

The display stack is kosmo's display protocol, its display server and the ports
through which the server reaches devices, clients and krepi's supervisor. Its
crates are in `display/`: the protocol `kosmo-proto` and the shared types
`kosmo-types` in layer D0; the pure cores `kosmo-scene`, `kosmo-focus`,
`kosmo-surface`, `kosmo-clipboard`, `kosmo-indicator` and `kosmo-capture` in
layer D1; the compositor `kosmo-compositor` and the window
policy module `kosmo-wm` in layer D2; the server `kosmo-server` with its
headless backend `kosmo-server-headless` and its nested backend
`kosmo-server-host` in layer D3; and the protocol's conformance tests
`kosmo-proto-conformance` in layer D4. In the first release the input pipeline
and the key maps are a module of `kosmo-server`, not a server library of their
own in layer D2. Clients reach the server through the client library
`kosmo-client` in layer F0 of `framework/`, which the framework's [display
server backend](#display-server-backend) uses.

What is provisional:

- Protocol v0 is provisional: its object model, wire format, version
  negotiation, errors and transport rules, the rules of the shell extension
  included, and the client transport port that carries its frames. v0 is
  provisional until it is frozen at the first pre-release of the kosmo version
  paired with krepi 0.2. Until then, only a revision that a review of this
  design makes necessary, approved as a design change, may be incompatible;
  every other revision only adds compatibly, as [version
  negotiation](#version-negotiation) states. A review is due when krepi's side
  of the display path changes, that is its development display path, the form of
  its drivers, the hardware side of rendering, or the formats of events or
  scan-out, and at the freeze, when the constants and queue capacities are
  checked against krepi's transport. `kosmo-proto` is the only crate of the
  display stack that the layout table marks provisional. `kosmo-server` and
  `kosmo-client` are not marked; their provisional parts are the ports listed
  here.
- The device port details that krepi still decides are provisional: the
  operations, events, errors and description fields of the display and input
  device ports, the profile of the minimal frame-buffer subset, the holder
  handover, and that the ports have no mode list, mode switching, brightness or
  backlight. They are compared with krepi's device service interface when krepi
  fixes it for krepi 0.2: what the ports can map stays, and krepi's integration
  adapts to it.
- These port details are settled, because krepi has chosen the form of its
  display and input drivers: there is one display device instance for each
  display engine, which may drive several outputs; there is one input device
  instance for each input device service, so a stop key on a button driver of
  its own is an instance of its own; output enumeration states the transforms
  that the scan-out hardware can do; the display server performs rotations that
  the hardware cannot do while it composes; each output scans out one plane; and
  vblank events come from the display device service, which generates them with
  a timer on QEMU.
- The route of the protocol is not provisional: a session is a capability, its
  identity comes from the authenticated endpoint, roles are granted one by one,
  and every protocol object has a row in the [Wayland table](#wayland-table).
  Neither are the stop key's path and the boundary between krepi's drivers and
  the display server.
- Everything else in this section is not provisional: the structure of the ports
  and the stop-request port, the trusted core and the execution model, the key
  map engine and the stop key, and the host form, except that the counts and
  framing of the [host transport](#host-transport) follow the transport rules of
  protocol v0 and change with them.

### Protocol v0

Applications and the shell talk to the display server through sessions of
protocol v0. A session is a capability: its identity comes from the
authenticated endpoint that the transport reports, and the server grants its
roles; no message names an application or asks for a role. `kosmo-proto` holds
the protocol's types, constants and codec, the shell extension's included.

#### Objects and identifiers

In the first release (0.1), v0 has six active core objects. Each kind of object
is an interface with a `u16` number:

| Number | Object | What it is |
| --- | --- | --- |
| 1 | Session | The session itself, which exists with the connection |
| 2 | Buffer | A client buffer: pixels in a memory object of the client |
| 3 | Surface | Content that the client commits |
| 4 | AppView | The application role of a surface (extended in v2 with `Dialog` and `AckConfigure`) |
| 5 | Seat | The logical seat (extended in v2 with `Capabilities`) |
| 6 | Keyboard | The key events of the seat (extended in v2 with `trace` and scroll `NamedKey` entries) |

Release 0.2 adds six core interfaces compatibly in `kosmo-proto` (assigned once
from 12 in order, with zero incompatible revisions to 0.1's `1..=6` wire format;
wire codec, session validator, fuzz coverage, 36-requirement conformance
checks, and live `kosmo-server` and `kosmo-client` runtime support are
implemented for `Session.Lost` reconnection, `Popup`, `Clipboard`, `Output`,
`FrameCredit`, `PresentationFeedback`, and v2 `trace`, while reserved
interfaces `7..=11` and `17` and live `Seat` v2 `Capabilities` runtime remain
planned):

| Number | Object | Status (0.2) | What it is |
| --- | --- | --- | --- |
| 12 | Popup | v0 (provisional) | Anchored transient pop-up role bound to a parent surface |
| 13 | Clipboard | v0 (provisional) | Single-object eager immutable snapshot clipboard (no delayed-pull `DataSource`/`DataOffer` pair) |
| 14 | Output | v0 (provisional) | Logical output geometry and mode notifications (exposes no hardware DRM/HVS details) |
| 15 | FrameCredit | v0 (provisional) | Per-surface frame pacing credit object |
| 16 | PresentationFeedback | v0 (provisional) | Per-commit one-shot presentation outcome object |
| 17 | Capture | reserved | Reserved capture slot: never listed in `Welcome` in 0.2, `Session.Bind(17)` always replies `Unsupported` while keeping the session alive, and release builds keep zero grantable capture roles and zero real capture entrypoints (real capture comes in 0.8) |

- Numbers 7 to 11 are reserved for `EmbeddedView`, `Pointer`, `Touch`,
  `TextInput` and `ImeSession`. `kosmo-proto` defines their 28 reserved wire
  skeleton messages (with codec and deterministic fuzz coverage) and
  [the protocol specification](features/display/proto.md) lists their
  `"reserved"` rows in the 19-row [Wayland table](#wayland-table)
  (`InterfaceId::ALL_V0`, keeping `InterfaceId::ALL` at 6 baseline core
  interfaces and `InterfaceId::ALL_DEFINED` at 8 baseline v1 interfaces), while
  keeping them out of `Welcome` and returning `Unsupported` on `Bind` without
  closing the session. Seat gains `Capabilities` in v2 (setting only the
  keyboard bit in 0.2; pointer and touch activate in 0.8, text input and IME in
  0.5).
- Application dialogs (`Dialog`, with optional parent and modality) live on
  `AppView` v2 (interface 4) rather than occupying a separate interface number.
  Objects added after 0.2 take numbers from 18 in the order they are added.
- Interface numbers: 0 is unused; `0x0001` to `0x00FF` are the core objects;
  `0x0100` to `0x01FF` the privileged [shell extension](#shell-extension);
  `0x0200` to `0xFEFF` later extensions, 256 numbers each, assigned by the
  revision that adds the extension; `0xFF00` to `0xFFFF` are reserved. A range
  states which part of the protocol an interface belongs to, not who may use it:
  permission always comes from the session's roles.
- Opcodes are `u16`, numbered from 0 within each interface, separately for
  requests and for events. They only grow and are never reused.
- Object identifiers are `u32`. 0 means none and is never a target or a
  reference; 1 is the session itself. A client creates objects with identifiers
  in $[2, 2^{31})$, each greater than every identifier it has used in the
  session, so identifiers are never reused and destroying an object needs no
  acknowledgement. $[2^{31}, 2^{32} - 1)$ is for objects that the server
  creates, of which v0 has none, and $2^{32} - 1$ is reserved. A client that
  runs out of identifiers can only end the session. A stale handle is thus
  always an unknown object on the wire. Extension objects use the same space and
  the same rule.

#### Messages

A call is a synchronous request with a reply; every other message goes through
the session's bounded queues, as [transport rules](#transport-rules) describe.
The body of every call starts with `queued_before: u64`, and every call that
creates an object carries the new object's `version`. An event marked reserved
may use the reserved part of the event queue.

| Object | Message | Direction | Path | Arguments |
| --- | --- | --- | --- | --- |
| Session | `Hello` | Client to server | Call | `major: u16`; `session_version: u32`, the highest Session version that the client supports |
| Session | `Welcome` | Server to client | Reply to `Hello` | `epoch: u64`; `formats: u32`, the set of accepted pixel format codes as bits; `output_width: u32`, `output_height: u32`, the logical size of the only output; `session_version: u32`; the interface table, a segment of at most `MAX_INTERFACES` entries of `interface: u16` and `version: u32` |
| Session | `Reply` | Server to client | Reply to the other calls | `status: u16`, 0 for success or a code of class A; `detail: u32` (`assigned_output_id` on `Ok` for `ShellManager.AddLogicalOutput`, 0 otherwise on `Ok`) |
| Session | `Bind` | Client to server | Call | `interface: u16`, `version: u32`, `new_id: u32` |
| Session | `CreateBuffer` | Client to server | Call | `new_id: u32`, `version: u32`; `width`, `height`, `stride: u32`; `format: u16`; one memory object attached to the call |
| Session | `CreateSurface` | Client to server | Call | `new_id: u32`, `version: u32` |
| Session | `CreateAppView` | Client to server | Call | `new_id: u32`, `version: u32`, `surface: u32` |
| Session | `Ping` | Server to client | Event | `serial: u32` |
| Session | `Pong` | Client to server | Queued | `serial: u32` |
| Session | `Violation` | Server to client | Event, reserved | `reason: u16`, a code of class B; `opcode: u16`; `object: u32` |
| Buffer | `Released` | Server to client | Event, reserved | `commit_seq: u64` |
| Buffer | `Destroy` | Client to server | Queued | None |
| Surface | `Commit` | Client to server | Queued | `seq: u64`; `buffer: u32`; `damage`, a segment of at most `MAX_DAMAGE` rectangles of `x`, `y`, `width` and `height`, each `u32`, in buffer coordinates |
| Surface | `Destroy` | Client to server | Queued | None |
| AppView | `Configure` | Server to client | Event | `width: u32`, `height: u32` |
| AppView | `Destroy` | Client to server | Queued | None |
| Seat | `GetKeyboard` | Client to server | Call | `new_id: u32`, `version: u32` |
| Seat | `Destroy` | Client to server | Queued | None |
| Keyboard | `Enter` | Server to client | Event | `surface: u32`, `epoch: u64`, `focus_gen: u64` |
| Keyboard | `Leave` | Server to client | Event | `surface`, `epoch` and `focus_gen` as they were before leaving |
| Keyboard | `Key` | Server to client | Event | `surface`, `epoch`, `focus_gen`; `usage_page: u16`, `usage_id: u16`; `meaning_kind: u16`, `meaning_value: u32`; `mods: u16`; `action: u8`; `synthetic: u8`; `time: u64` |
| Keyboard | `Overflow` | Server to client | Event, reserved | None |
| Keyboard | `Destroy` | Client to server | Queued | None |

Compatible 0.2 wire additions (implemented in `kosmo-proto` and verified by the
36-requirement conformance suite in `kosmo-proto-conformance`, with live
server/client runtime wired for `Session.Lost`, `Popup`, `Clipboard`, `Output`,
`CreateDialog`/`AppView` v2, `FrameCredit`, `PresentationFeedback`, and v2
`trace`, while live `Seat` v2 `Capabilities` and reserved `7..=11`/`17` runtime
remain planned; zero incompatible revisions: `PROTOCOL_MAJOR` stays 0, every v1 message above, all
15 wire error codes, `Session` v1 `MAX_FRAME = 512` and `Keyboard` v1
`MAX_KEYBOARD_V1_NAMED_KEY = 9` stay byte-for-byte unchanged so a 0.1 peer
negotiates the 0.1 session shape; `kosmo-proto` stays provisional with zero
external dependencies, unchanged bounded-decoding and fuzz limits, and bounded
inline message sizes `Request <= 5_120` bytes and `Event <= 4_352` bytes):

| Object | Version / status | Message | Direction | Path | Arguments / wire behavior |
| --- | --- | --- | --- | --- | --- |
| Session | v2 | `CreatePopup` | Client to server | Call | `new_id`, `version`, `surface`, `parent`, anchor rect and size |
| Session | v2 | `CreateDialog` | Client to server | Call | Creates `AppView` v2 (`version >= 2`) with `Dialog` role parameters (`parent`, `modal`) |
| Session | v2 | `Lost` | Server to client | Event, reserved | `epoch: u64` (`!= 0`, matching the session's `Welcome.epoch`); enqueued at most once per open `Session` v2+ session to signal session loss before reconnecting to a strictly newer server epoch (the server compares `epoch` by equality only, never `+1`); `Session` v2 also raises `MAX_FRAME_V2 = 8_192` bytes |
| Surface | v2 | `Commit` v2 | Client to server | Queued | Appends `trace: u64` to v1 arguments (`Surface` v1 omits `trace`) |
| Surface | v2 | `RequestFrame` / `RequestFeedback` | Client to server | Call | Creates `FrameCredit` (`15`) or one-shot `PresentationFeedback` (`16`) on a roled `Surface` v2 |
| AppView | v2 | `Configure` v2 | Server to client | Event | Appends `serial` to `width`, `height` (20-byte frame) |
| AppView | v2 | `AckConfigure` | Client to server | Queued | `serial` |
| Seat | v2 | `Capabilities` | Server to client | Event | `caps: u32` (`KEYBOARD = 1`, `POINTER = 2`, `TOUCH = 4`; 0.2 sets only `KEYBOARD`) |
| Keyboard | v2 | `Key` v2 | Server to client | Event | Appends `trace: u64` to v1 arguments (`Keyboard` v1 omits `trace`, 64 B vs 72 B); `NamedKey` adds `UP = 10`, `DOWN = 11`, `PAGE_UP = 12`, `PAGE_DOWN = 13` (`MAX_KEYBOARD_V2_NAMED_KEY = 13`, degraded to `Char('\0')` preserving `HidUsage` for v1 peers) |
| Popup (12) | v1 | `Reposition` / `Destroy` / `Configure` / `Dismissed` | Both | Call / Queued / Event | `Reposition` (Call), `Destroy` (Queued); events `Configure { x, y, width, height }` and `Dismissed` |
| Clipboard (13) | v1 | `SetSnapshot` / `ReadSnapshot` / `Clear` / `Destroy` / `OfferAvailable` / `SnapshotData` | Both | Call / Queued / Event | Bound via `Session.Bind(13)`; `SetSnapshot` (Call: `focus_surface`, `input_serial`, at most 8 MIME types of at most 64 bytes each, inline bounded payload segment up to `4_096` bytes), `ReadSnapshot` (Call: `focus_surface`, `input_serial`, `expected_version`, `wanted_type`; server enqueues reserved `SnapshotData` before `Reply(Ok)`), `Clear` (Call), `Destroy` (Queued); event `OfferAvailable` (version and MIME-type list) |
| Output (14) | v1 | `Destroy` / `Geometry` / `ModeChanged` / `Removed` / `Done` | Both | Queued / Event | Bound via `Session.Bind(14)`; logical output updates only, no hardware DRM/HVS fields |
| FrameCredit (15) | v1 | `Destroy` / `Credit` | Both | Queued / Event | Event `Credit { target_time, interval_ns }`; v1 peers receive no frame events |
| PresentationFeedback (16) | v1 | `Destroy` / `Presented` / `Discarded` | Both | Queued / Event | One-shot per commit; events `Presented { commit_seq, time, trace }` and `Discarded { commit_seq, trace }` (no device-only hardware fields on hosts) |
| Capture (17) | reserved | None (slot only) | — | — | Omitted from `Welcome`; `Session.Bind(17)` replies `CallError::Unsupported(2)` and keeps the session open |
| EmbeddedView (7) | reserved | `AttachSlot` / `SetBounds` / `Destroy` / `SlotRevoked` | Both | Skeleton | Codec and fuzz coverage only; omitted from `Welcome`; `Bind(7)` returns `Unsupported` |
| Pointer (8) | reserved | `Enter` / `Leave` / `Motion` / `Button` / `Axis` / `Destroy` | Both | Skeleton | Codec and fuzz coverage only; omitted from `Welcome`; `Bind(8)` returns `Unsupported` |
| Touch (9) | reserved | `Down` / `Up` / `Motion` / `Frame` / `Cancel` / `Destroy` | Both | Skeleton | Codec and fuzz coverage only; omitted from `Welcome`; `Bind(9)` returns `Unsupported` |
| TextInput (10) | reserved | `Enable` / `Disable` / `SetSurroundingText` / `CommitState` / `Preedit` / `CommitString` / `Destroy` | Both | Skeleton | Codec and fuzz coverage only; omitted from `Welcome`; `Bind(10)` returns `Unsupported` |
| ImeSession (11) | reserved | `Activate` / `Commit` / `Preedit` / `Deactivate` / `Destroy` | Both | Skeleton | Codec and fuzz coverage only; omitted from `Welcome`; `Bind(11)` returns `Unsupported` |

Session:

- A connection starts without a session. A `Hello` that the server accepts,
  answered by `Welcome`, establishes the session, and the session closes when
  the client disconnects, when it violates the protocol or when the server ends.
  A `Hello` with another major version gets only the rejection, and the
  connection ends without a session. Any message other than `Hello` before the
  session is established, and a second `Hello`, are state violations. Closing
  releases every child object, and the duty to return committed buffers lapses.
- `Hello` is the first message, and its `queued_before` is 0. It carries no
  application identity, nothing that could request a role and no interface
  table.
- `Welcome` lists the interfaces that the server offers the session, those it
  supports and the session's roles allow, each with its highest version; Session
  is always among them. `formats` and the output size are what the framework's
  `Capabilities` of the [platform interface](#platform-interface) reports, and
  `epoch` is the server's epoch. It carries no session number, roles or quotas.
- `Reply.detail` is the server's major version for `VersionMismatch`, the
  interface number for `Unsupported` and `PermissionDenied`, the kind of quota
  or capacity limit for `QuotaExceeded` (1 surfaces, 2 views, 3 buffers, 4
  buffer bytes, 13 `Clipboard` provider byte quota or global pending-read cap,
  14 `Output` logical output capacity `MAX_OUTPUTS = 4`), 13 for clipboard
  `InvalidArgument` and clipboard snapshot-version-exhaustion `OutOfMemory`,
  `assigned_output_id` on `Ok` for `ShellManager.AddLogicalOutput`, and 0
  otherwise.
- `Bind` creates the root object of an interface. In 0.1 (v1) only Seat can be
  bound among core objects; `Session` v2 (`kosmo-proto`, `kosmo-server`, and
  `kosmo-client`) adds `Clipboard` (13), `Output` (14) and `FrameCredit` (15),
  while reserved interfaces (`7..=11` and `17`) always reply
  `Unsupported`. The root objects of extensions are bound the same way. Binding
  an offered interface that has no root object, such as Buffer, gives
  `InvalidArgument`.
- `Ping` serials strictly increase within a session, and a `Pong` must answer a
  serial that was sent and not yet answered, or it is a state violation. The
  protocol gives only this mechanism: when the server probes, how long it waits
  and how the shell learns that an application does not respond are defined with
  the shell extension.
- `Violation` is the last message of a session; the server then ends the
  connection.

Buffer:

- `CreateBuffer` carries the four fields of a
  [`BufferDesc`](#pixel-formats-and-buffers) and exactly one memory object,
  which the transport attaches to the call; frames never contain memory objects.
  The server checks the description by the rules of `BufferDesc`, checks that
  the format is in `Welcome.formats` and that the memory object holds at least
  `stride × height` bytes, and otherwise replies `InvalidArgument` and changes
  nothing. A buffer counts toward the session's quotas of buffers and of buffer
  bytes. v0 has no pool offsets and no usage flags.
- Pixel format codes are `u16`: 0 is unused, 1 is `Rgba8Premul`, 2 `Xrgb8888`, 3
  `Rgb565` and 4 `Argb8888Premul`, the four [pixel
  formats](#pixel-formats-and-buffers); other values are out of range.
- A buffer is writable, becomes committed when a `Commit` references it, and
  becomes writable again with `Released`, which comes once the server has read
  it or a newer commit of the same surface has superseded it. The server treats
  it as writable only after the client has taken that `Released` from its event
  queue, so each buffer has at most one `Released` that the client has not
  taken. Until then, a commit that references the buffer, or destroying it, is a
  state violation.
- `Released` comes exactly once for each commit, or lapses when the session
  closes; afterwards the server never accesses the buffer. A buffer is
  referenced by at most one commit that has not been released, and `Destroy` is
  allowed only while it is writable.
- Writing a buffer before its `Released` affects only the client's own picture,
  as [buffer sealing](#buffer-sealing-and-private-copies) explains.

Surface:

- `Commit { seq, buffer, damage }` is the whole pending state, so a commit is
  atomic by construction. Pending properties added later, such as an input
  region or a transform, will be separate requests that take effect with the
  next `Commit`.
- `seq` strictly increases on each surface; a `Commit` whose `seq` does not is a
  state violation. `buffer` is a writable Buffer of the session; 0 is out of
  range, since v0 cannot detach content. Rectangles decode into the damage
  rectangle type of `kosmo-types`; those with a width or height of 0 are dropped
  and the parts beyond the buffer are clipped.
- A new commit supersedes the previous one when the server has not read that
  yet: the superseded buffer is released unread, and its damage is merged into
  the new commit.
- Only a surface with a role can commit; a `Commit` on a surface without a role,
  or whose role has expired, is a state violation. A surface starts without a
  role and gets the application role with `CreateAppView`; once its AppView is
  destroyed its role has expired, and it can only be destroyed. A surface has at
  most one role in its lifetime.
- `Destroy` is allowed in any state and destroys the surface's AppView too; each
  committed buffer that has not been released gets one `Released` once the
  server has stopped accessing it. Surface has no events in v0.

AppView:

- `CreateAppView` gives `PermissionDenied` when the session has no application
  role, and is a state violation when the surface already has a role or its role
  has expired. Views count toward the session's quota of views.
- v0 has no requests for placement, layers or stacking order: the window policy
  decides placement, and the trusted core enforces the placement constraints.
- `Configure` gives the view's logical size, with the server's rotation already
  applied. It is queued before the reply to `CreateAppView` and again whenever
  the size changes. The size is a hint that the client commits to; a buffer of
  another size is composed as [private
  copies](#buffer-sealing-and-private-copies) describe and is no protocol error.
  There is no acknowledgement in `AppView` v1; `AppView` v2 (wire format and
  live server/client runtime implemented) adds `Configure` v2
  `serial` and `AckConfigure { serial }` together with `Dialog` support. In the
  first release, whose policy shows applications full screen, the size changes
  only with the output.
- When a view is destroyed, focus falls back as the window policy decides.

Seat and Keyboard:

- A session has at most one Seat, bound through `Bind` with interface 5; a
  second is a state violation. The Seat is a logical seat that merges every
  keyboard-like input device service that the server holds; the protocol shows
  no devices and no device identities. A Seat has at most one Keyboard, and a
  second `GetKeyboard` is a state violation; destroying the Seat destroys its
  Keyboard. `Seat` v1 has no capability events; `Seat` v2 (`kosmo-proto` wire
  format implemented, live runtime handling planned) adds
  `Capabilities { caps: u32 }`.
- A Keyboard sends no events after its `Destroy` or the destruction of its Seat.
  If focus is on one of the session's views when the Keyboard is created, the
  server sends `Enter` at once.
- `Enter`, `Leave` and `Key` carry an outer stamp of the surface, the epoch and
  the focus generation `focus_gen`. The epoch and the generation are `u64` newtypes of
  `kosmo-types`, whose values come from the trusted core, as [epoch and focus
  generation](#epoch-and-focus-generation) state.
- `Key` encodes the fields of the [delivered key event](#delivered-key-event)
  one by one, adding and dropping none:
  - `usage` as two `u16`;
  - `meaning_kind` 1 for `Char`, with a Unicode scalar value in `meaning_value`,
    or 2 for `Named`, with the `NamedKey` number in the low 16 bits of
    `meaning_value` and 0 in its high 16 bits;
  - `mods` unchanged: the low 8 bits as the event record defines them, and in
    the high 8 bits 0 for every bit that the Keyboard's version does not define;
  - `action` 0 for Press, 1 for Release, 2 for Repeat and 3 for LongPress;
  - `synthetic` 0 or 1, and 1 only with Release;
  - `time`, the `MonoTime` in nanoseconds, passed on unchanged.
- Every argument takes whole words, so `Key` is 64 bytes, and `Enter` and
  `Leave` are 28 bytes.
- The server sends a Keyboard only the `NamedKey` numbers and actions of its
  version; new `NamedKey` entries, one or several, come with a new Keyboard
  version.
- Version 1 of Keyboard has the nine `NamedKey` entries of the first release:
  the five of [commands and key bindings](#commands-and-key-bindings) and the
  four PC modifier entries of the [key maps](#key-maps).
- When focus moves, the leaving side first gets a synthetic Release with the old
  stamp for each key it has pressed, then `Leave`, and then the new focus gets
  `Enter`. `Enter` lists no pressed keys and no modifiers, since the framework
  keeps no key state.
- The stop key's short press and the other reserved keys are never delivered as
  `Key`. The core protocol has no messages for global keys; the shell learns of
  them through the shell extension. No object reads another client's input or
  forges input for another client.
- The server resolves key meanings, so the protocol has no key map object and no
  text fields. Key maps for Linux programs are a task of the compatibility
  service.
- `Keyboard` v1 and `Surface` v1 have no trace number in `Key` or `Commit`.
  `kosmo-proto`, `kosmo-server`, and `kosmo-client` compatibly append
  `trace: u64` to `Keyboard.Key` v2 and `Surface.Commit` v2, pairing with
  `PresentationFeedback` (16).
- A client drops events whose epoch differs from `Welcome.epoch` and events of
  objects or surfaces that it has destroyed. After `Overflow` it treats every
  key as released and focus as left until the next `Enter`, and it draws each
  of its surfaces whole once, since the feedback of a discarded frame or a
  `Configure` may be among the dropped events.

#### Protocol errors

Errors have two classes:

- **Class A, results of calls: the session stays.** They come only in the
  `Reply.status` of a call, and the state does not change. The one exception is
  `VersionMismatch`, which comes before there is a session: the server ends the
  connection after replying.
- **Class B, protocol violations: the session closes.** The server sends
  `Violation { reason, opcode, object }` through the reserved part of the event
  queue and ends the connection.

Queued requests, `Commit`, `Pong` and every `Destroy`, never give a class A
result: they either take effect or are a violation. Class A results thus come
only from calls, and a client always learns them synchronously.

| Code | Name | Class | When |
| --- | --- | --- | --- |
| 1 | `VersionMismatch` | A | `Hello` has another major version; `detail` is the server's major version, and the connection ends |
| 2 | `Unsupported` | A | `Bind` names an interface that the server does not support, reserved and unassigned numbers included; a requested `version` is above the one that `Welcome` lists; a creating call needs an interface that `Welcome` does not list |
| 3 | `PermissionDenied` | A | The server supports the interface but the session's roles do not allow it, as for the shell extension, which is then not listed in its `Welcome`; `CreateAppView`/`CreateDialog` without the application role; a request of the shell extension that would break the core's placement constraints |
| 4 | `QuotaExceeded` | A | A session quota or capacity limit would be exceeded; `detail` is the kind of quota or limit (1 surfaces, 2 views, 3 buffers, 4 buffer bytes, 13 `Clipboard` provider byte quota or global pending-read cap, 14 `Output` `MAX_OUTPUTS = 4`) |
| 5 | `InvalidArgument` | A | Well formed but invalid: a buffer description that fails its checks, a format not in `formats`, a memory object that is too small or not exactly one, a memory object that does not meet the transport's requirements, a zero-area popup or placement rect, `CreateDialog` with `version < 2`, an unbindable interface, or a rejected clipboard snapshot/type/version argument (`detail = 13` for `Clipboard`) |
| 6 | `OutOfMemory` | A | The server could not allocate its own state for the call (including clipboard snapshot version exhaustion with `detail = 13`) |
| 64 | `Truncated` | B | The frame is shorter than its header or than its stated length; the arguments of the target's version run past the end of the frame, a segment's content included |
| 65 | `TooLong` | B | The frame is longer than the session's frame limit (`MAX_FRAME` on `Session` v1, `MAX_FRAME_V2` on `Session` v2+); bytes remain after the arguments; a segment's count is above its bound |
| 66 | `OutOfRange` | B | An unknown enum code; a reserved or undefined bit, `mods` included, that is set; nonzero high bits of a narrow value or nonzero padding of a segment; a frame length that is not a multiple of 4; an invalid scalar value or string; an identifier or a version of 0 where it must not be 0 |
| 67 | `UnknownOperation` | B | The opcode is not defined in the target's version |
| 68 | `UnknownObject` | B | The target or a referenced identifier is not a live object of the session, destroyed objects included |
| 69 | `WrongKind` | B | The identifier is a live object of another kind than the one required |
| 70 | `BadNewId` | B | A new identifier is outside the client's range or not greater than every identifier used |
| 71 | `StateViolation` | B | The object's current state does not allow the request, as the rules of each object state; `queued_before` does not match the queue; more unprocessed request frames than `C_R` |
| 72 | `BufferFault` | B | The server could not read a client buffer while copying it |

- Codes 1 to 63 are class A, 64 to 127 class B, and the rest are reserved.
- The calls give these class A results: `Hello` 1; `Bind` 2, 3 and 5;
  `CreateBuffer` 2, 4, 5 and 6; `CreateSurface` 2, 4 and 6; `CreateAppView` 2,
  3, 4 and 6; `GetKeyboard` 2 and 6.
- `BufferFault` follows no message: it comes when copying at a latch fails, with
  the buffer as `object` and the opcode of the `Commit` that referenced it.
- A call that causes a violation gets no `Reply`: the server sends `Violation`
  and closes the session, and the call ends with `Disconnected`.
- The client transport port adds three results that are not on the wire:
  `QueueFull` when the request queue is full, which is backpressure and keeps
  the session; `Timeout` when a call has no reply by its deadline; and
  `Disconnected` when the session has ended or the server is gone, with the
  reason: a `Violation` from the server, a server message that the client could
  not decode, or a lost connection.
- An unknown operation, a missing permission, a stale handle, an invalid
  argument, missing memory, a full queue and a timeout are thus all distinct.
  Cancelling belongs to the job layer and a failed application ends its session,
  so v0 has no codes for them.
- A client that cannot decode a server message ends the session and reports
  `Disconnected` with the reason, without panicking. After a call times out its
  result is unknown, so the client ends the session and does not retry.

#### Wire format

1. **Frame header.** 8 bytes: `object: u32`, the target of a request or the
   source of an event; `opcode: u16`; and `length: u16`, the length of the whole
   frame in bytes, header included. Everything is little endian. `length` is a
   multiple of 4, at least 8 and at most `MAX_FRAME` on `Session` v1
   (`MAX_FRAME_V2 = 8_192` on `Session` v2+).
2. **Arguments and words.** The body holds the message's arguments in the order
   of its definition, which gives the kinds and the order of the arguments and
   the bound of each segment and comes from the target's interface and version.
   Each argument takes whole 4-byte words: a `u32` one word; a `u64` two words,
   the low word first; a `u16`, a `u8` or an enum code one word with its high
   bits 0. There is no other alignment and no padding between arguments.
3. **Segments.** A variable-length argument is a segment: a word with the count,
   then the content, padded with zeros to a multiple of 4 bytes. A segment is a
   byte string, counted in bytes; a string, counted in bytes, in UTF-8 without
   U+0000 and without a terminating NUL; or an array of fixed-size elements made
   of words, counted in elements. A message may have several segments anywhere
   among its arguments, but no segment contains another, so nesting is one
   level. Each count has a bound in the message definition, and the decoder
   compares the count with it before it computes the length, so the length
   cannot overflow. In 0.1 (v1), v0 has two segments, the damage of `Commit` and
   the interface table of `Welcome`, and no byte strings or strings;
   `kosmo-proto` adds bounded UTF-8 string and byte-string segments for
   `Clipboard` (13) and for the reserved text-input/IME wire skeletons (live
   server/client runtime handling for the reserved skeletons remains planned).
4. **One encoding.** Reading every argument of the definition from the start
   must end exactly at the end of the frame: ending early is `Truncated`, bytes
   left over are `TooLong`, and so is a count above its bound. Padding and the
   high bits of narrow values are 0, strings are valid UTF-8, and enum codes,
   reserved bits and scalar values are checked (`OutOfRange`). Decoding an
   accepted frame and encoding it again therefore gives the same bytes, and
   encoding a message and decoding it gives the same values.
5. **A private copy, no allocation.** The transport copies a frame into
   private memory before the decoder reads it. Decoding never allocates on the
   heap: a segment decodes into a view that borrows the copy, a byte slice, a
   `&str` once checked or a read-only view of checked elements, or is held
   inline up to its bound. The definition, not the frame, gives the number of
   segments, so the work is proportional to the frame's length.
6. **Capabilities outside frames.** Memory objects never enter frames; the
   transport attaches them to calls.
7. **Constants.** `kosmo-proto` has `MAX_FRAME = 512`, `MAX_DAMAGE = 16`,
   `MAX_INTERFACES = 32`, and `MAX_SESSION_OBJECTS = 128` for `Session` v1;
   changing one is a revision of the protocol. The longest v0 v1 messages are a
   full `Welcome`, 292 bytes, and a full `Commit`, 280 bytes. `MAX_FRAME` grows
   only with a new Session version, and a session uses the value of its Session
   object's version. `Session` v2 introduces `MAX_FRAME_V2 = 8_192` bytes while
   keeping `Session` v1 strictly at `MAX_FRAME = 512` bytes, allowing
   `Clipboard` (13) to carry eager immutable snapshots inline as bounded
   segments up to `MAX_CLIPBOARD_BYTES = 4_096` bytes (plus at most
   `MAX_CLIPBOARD_TYPES = 8` MIME type tags of at most
   `MAX_CLIPBOARD_TYPE_LEN = 64` bytes each, and `MAX_TEXT_INPUT_BYTES = 256`
   for reserved text-input/IME skeletons) with zero heap allocation, bounded
   inline message sizes (`Request <= 5_120` bytes and `Event <= 4_352` bytes),
   and no shared-memory clipboard path.

- The decoder's input is one frame and the session's object table, which maps
  identifiers to an interface and a version. It looks up the header's `object`,
  which gives `UnknownObject` if it is not a live object of the session; then
  the opcode in that interface and version, `UnknownOperation` if it is
  undefined; and then it reads and checks the arguments by rules 1 to 4. `Hello`
  arrives before the Session object has a version; its arguments are the same in
  every version and every major version. Identifiers that the body references
  are checked for `UnknownObject` and `WrongKind`, and new identifiers for
  `BadNewId`, while decoding or dispatching, with the same result.
- The server closes the session on any decoding failure, and a client ends the
  session on any decoding failure. Extension messages decode by the same rules.
- `kosmo-proto` depends only on `kosmo-types`, has no external dependency, is
  `no_std` with `alloc` and `#![forbid(unsafe_code)]`, and is fuzz tested. The
  bounds of its contract are the frame length (`MAX_FRAME` on `Session` v1 and
  `MAX_FRAME_V2` on `Session` v2+), the bound of each segment's count and one
  level of nesting.

#### Version negotiation

1. The protocol has one major version, 0 for v0. Every interface, those of
   extensions included, has a `u32` version from 1; 0 is unused. A version
   counts compatible revisions of its interface: each one increases it by 1.
2. `Hello` carries the client's major version and the highest Session version
   that it supports, but no interface table. Another major version gets
   `VersionMismatch`, and the connection ends. Otherwise the Session object's
   version is the lower of the client's and the server's highest, written in
   `Welcome.session_version`, and `Welcome` lists every interface offered to the
   session with its highest version.
3. An object gets its version when it is created. A root object from `Bind`, and
   an object from `CreateBuffer`, `CreateSurface`, `CreateAppView`,
   `Seat.GetKeyboard` or a later creating request, has the version that the
   request names, for life. Objects of one interface may have different
   versions, so the session's object table keeps a version for each object. The
   client names the lower of its own highest version and the one that `Welcome`
   lists. The server only checks it: a version of 0 is `OutOfRange`; an
   interface missing from `Welcome` gives `PermissionDenied` when the server
   supports it but the session's roles do not allow it, and `Unsupported`
   otherwise; a version above the one listed gives `Unsupported`. A new object's
   version does not depend on the version of the object that created it.
4. A new version only adds compatibly: opcodes of new requests and events, enum
   values, `NamedKey` entries and `mods` bits, or arguments, segments included,
   appended to an existing message. Both sides take the arguments of each
   message from the object's version, and neither sends an object a message, a
   value or an entry that its version lacks.
5. The frame header, `Hello` and `Reply` keep their layout in every major
   version, and `Welcome` within one major version; new Session versions only
   add messages.
6. Until v0 is frozen, a revision that a review of this design makes necessary,
   approved as a design change, may be incompatible. It keeps major version 0
   and the interface versions, and is identified by its commit: before the
   freeze krepi builds the device from one pinned kosmo commit, so no
   negotiation spans such a revision. Other revisions only add compatibly.
   Version 1 of the protocol comes with kosmo 1.0.

So the version that both sides support is fixed for each object when it is
created: no higher than the client supports, because the client names it, and no
higher than `Welcome` lists, because the server checks it.

#### Transport rules

1. **Two paths.** Each session has a call path, for a synchronous call and its
   reply, and two bounded queues of frames: the request queue from the client to
   the server and the event queue from the server to the client.
2. **Which path.** Operations that need a result are calls: `Hello`, `Bind`,
   `CreateBuffer`, `CreateSurface`, `CreateAppView`, `Seat.GetKeyboard`, and
   later the calls of extensions. Operations without a class A result go through
   the request queue: `Commit`, `Pong` and every `Destroy`, so a destruction
   stays in order with earlier commits. Every event goes through the event
   queue.
3. **Order.** A session has at most one call without a reply. `queued_before` is
   the number of frames that the client has put into the request queue before
   the call; the server first processes the request queue up to that number,
   frames that are already in it, and then the call, and fewer frames is a state
   violation. All requests of a session are thus processed in the order the
   client sent them.
4. **Replies.** Each session has one reply slot. Events that a call causes, such
   as `Configure`, go into the event queue before the reply. The server handles
   the call as soon as it has processed the queue up to `queued_before`, without
   waiting for the client.
5. **The server never waits for clients.** Writing a reply or an event never
   blocks the server. Synchronous waits go only from client to server and from
   server to device service.
6. **Event queue.** The event queue is a first-in, first-out ring of `C_E + R`
   frames. Ordinary events, such as `Enter`, `Leave`, `Key`, `Configure`,
   `Ping` and presentation feedback, are put only while fewer than `C_E` are
   queued; events that must arrive (`Released`, `Overflow`, `Violation`, plus
   `Session.Lost` and `Clipboard.SnapshotData` on `Session` v2+) may use all
   `C_E + R`. `R` is `B_max + 2` in every session (`B_max` is the session's
   quota of buffers, each with at most one untaken `Released`, and 2 counts one
   `Overflow` and one `Violation`): neither the two events of `Session` v2 nor
   those of the shell extension add a slot. The host transport holds 98 frames
   in every session, as for the default quota of 32 buffers, and so do the
   in-process implementations by default. A frame that finds the queue full
   stays in the server's own memory until the server puts it again or drops it. On
   privileged shell sessions, the 9 shell-extension events go through the same
   queue, isolated from ordinary `C_E = 64` overflow, and the server keeps at
   most 64 of them that wait for a free slot
   (`MAX_RESERVED_SHELL_EVENTS = 64`): when it holds 64, newly
   arriving non-`Configure` notifications are dropped directly while an
   incoming `ShellSurface.Configure` evicts the oldest non-`Configure` entry
   (or is dropped if all 64 entries hold `Configure`), recording overflow
   until `ShellManager` rebinds. This needs the server to see the event
   queue's read position, and a request that the client sends after taking an
   event must show that taking when the server reads the request.
7. **Full request queue.** The request queue holds `C_R` frames. When it is
   full, the client's put returns `QueueFull` and sends nothing; the session
   stays, and the client tries again later. The framework's `Presenter` may then
   return `Busy`.
8. **Deadlines.** A client's calls carry a deadline, and its waits may; a wait
   has none only when the framework waits without one. A call that times out
   ends the session. The server sets no timeout for clients and learns that an
   application does not respond through `Ping`.
9. **Private copies.** Frames are copied out of shared memory into private
   memory before decoding.
10. **Fairness.** How many request frames of a session the server processes in a
    round, and the rotation between sessions, belong to the [execution
    model](#execution-model); processing never blocks across sessions.
11. **Constants.** `C_E` and `C_R` are 64 frames in the first release. A
    transport takes a frame of at most `MAX_FRAME_V2 = 8_192` bytes in every
    session. The in-process channel, the [host transport](#host-transport) and
    krepi's endpoints and shared queues follow the same rules.

When an ordinary event finds no ordinary slot:

1. The session enters overflow: an `Overflow` goes into the reserved part, and
   that event and every later ordinary event are dropped, neither kept nor sent
   again.
2. During overflow, events that must arrive still go into the reserved part.
3. Overflow ends when the server sees that the client has taken the `Overflow`.
   The server then sends the current `Configure` to every view that lost one,
   and the current `Enter` if focus is on one of the session's views; state
   events are sent again with their current values, while `Key`, `Leave`,
   `Ping` and presentation feedback are not. When the `Overflow` is taken every
   earlier event has been taken, so there is room for these events. A new
   overflow starts only after the previous `Overflow` has been taken, so at
   most one is untaken at any time.
4. The client handles `Overflow` as the Keyboard rules state, so the `Leave`,
   the synthetic releases and the presentation feedback dropped during overflow
   need not arrive.
5. For this the server keeps three things per session: whether it is in
   overflow, the position of its `Overflow` in the queue, and which views lost a
   `Configure`.

A full event queue is backpressure, not an error. Only a protocol violation
closes a session, so a client that stops reading for a while keeps its session;
disconnecting a client that stops reading is left to a later release. Release
0.2 explicitly retains this overflow rule unchanged (dropping ordinary events
when `C_E = 64` is full, writing a single `Keyboard.Overflow` into the reserved
part `R` (`B_max + 2`), keeping the session alive, adding zero new wire error
codes and making zero protocol changes), alongside per-client bounded queues
and round-robin server scheduling (`REQ_PER_ROUND = 8`) in the execution loop.

#### Shell extension

The privileged shell extension is the part of the protocol that only the shell's
session gets.

1. **Only for the shell role.** Its interfaces appear in `Welcome` only for a
   session with the shell role. Another session that binds one gets
   `PermissionDenied` and keeps its session. The trusted core grants the role,
   as [sessions, roles and placement](#sessions-roles-and-placement) describe,
   and no client can request it.
2. **Numbers.** Its interface numbers are `0x0100` to `0x01FF`, assigned from
   `0x0100` in order; each interface has its own opcodes. Its objects share the
   session's identifier space and rule, and its root objects are bound through
   `Session.Bind`.
3. **Versions.** Each of its interfaces has its own version under the protocol's
   major version, from 1 in the first release, with the rules of the core:
   `Welcome` lists them with the server's highest versions only for the shell's
   session, and its objects get their versions when they are bound or created.
   It is revised by the rules of the core, and frozen with v0.
4. **Wayland table.** Each of its objects has a row, with the status "shell
   extension v0 (provisional)".
5. **The same rules.** Its messages use the same frame header, encoding, bounded
   decoding, errors and transport rules as the core, and are split into calls
   and queued requests the same way, so a placement request that may be refused
   is a call. A request that would break the core's placement constraints gets
   `PermissionDenied`, and the session stays.
6. **Its events.** They go through the shell session's own event queue and add
   no slots to it; the server keeps at most 64 of them that wait for a free
   slot (`MAX_RESERVED_SHELL_EVENTS = 64`), isolated from ordinary `C_E = 64`
   overflow, as the [transport rules](#transport-rules) describe.
   `kosmo-client` sorts the events of a session by the interface of the object
   in the frame header: those of core interfaces go to the
   [display server backend](#display-server-backend), which returns them from
   the platform interface's `wait`; those of extension interfaces go to a
   receiver that the shell registers when it sets up the session, never through
   the platform interface. The transport does not tell them apart. The
   receiver's interface, and how the shell takes the extension's events in the
   same round, are defined with the shell.
7. **Its crates.** Its wire definition, with interface numbers, message types
   and codec, is a module of `kosmo-proto`, under the same provisional mark and
   fuzz tests as the core. Its role checks and dispatch are in `kosmo-server`,
   its policy in `kosmo-wm`, and its client interface in `kosmo-client`; the
   shell uses it through `kosmo-sdk`.
8. Its objects and messages are not counted among the core objects of v0.
   `kosmo-proto`, `kosmo-proto-conformance`, `kosmo-server`, `kosmo-wm`,
   `kosmo-client`, and `kosmo-shell` extend the existing two
   shell-extension interfaces to v2 without adding new interface numbers (v1
   remains byte-for-byte unchanged, and shell-extension messages remain
   restricted to the singleton shell session):
   - `ShellSurface` (`0x0101`) v2 adds `SetVisible` and `SetLayer`/`SetPlacement`
     v2; v1 `SetPlacement` permits `Shell` only, while v2 `SetLayer` and
     `SetPlacement` v2 permit `Background`, `Shell`, and `Overlay` and reject
     `Application` and `Trusted` with `PermissionDenied` (`detail = 0x0101`);
   - `ShellManager` (`0x0100`) v2 adds `FocusView`, logical output requests
     (`AddLogicalOutput`, `RemoveLogicalOutput`) and reserved lifecycle/dialog
     events (`ViewReady`, `ViewUnresponsive`, `ViewRecovered`,
     `AppDialogRequested`).

#### Wayland table

Every protocol object has a row in a table that maps it to its nearest Wayland
counterpart:

- One row per object, ordered by interface number, with six columns: the kosmo
  object, its interface number, its status, the Wayland counterpart (interface
  and protocol, or none), the difference in meaning in one sentence, and the
  difficulty of translation (low, medium or high, as a judgement).
- The status is "v0 (provisional)", "shell extension v0 (provisional)" or
  "reserved". The table is written in English.
- In the first release it has the six core rows and the rows of the shell
  extension; the rows of the reserved objects are added with those objects.
- The table and the interface table of `kosmo-proto` are kept in the same
  commit, and a check fails when their rows, numbers and statuses do not match
  one to one.
- The Buffer row maps each pixel format to its DRM fourcc code, which, like the
  names of the [pixel formats](#pixel-formats-and-buffers), names components
  from the high bits of a little-endian word: `Xrgb8888`, `Rgb565` and
  `Argb8888Premul` have codes of the same names, `Rgba8Premul` has the code that
  names A, B, G and R, and the row notes that the two premultiplied formats are
  premultiplied.

The six core rows (status "v0 (provisional)") and the two privileged
shell-extension rows (status "shell extension v0 (provisional)") are:

| Object | Number | Wayland | Difference | Difficulty |
| --- | --- | --- | --- | --- |
| Session | 1 | `wl_display` and `wl_registry`, with security-context | Identity comes from the authenticated endpoint, which core Wayland lacks; only protocol violations close a session, while every Wayland protocol error ends the connection; the protocol has a major version, and objects take their versions when they are bound or created, as in Wayland | Low |
| Buffer | 2 | `wl_buffer`, through `wl_shm` or dma-buf | Exactly one `Released` for each commit, while a Wayland compositor may read the pixels at any time after a commit until it releases the buffer; formats map to DRM fourcc codes | Medium |
| Surface | 3 | `wl_surface` | Content and damage arrive in one `Commit` with a sequence number (plus optional `trace` in v2, `RequestFrame`, and `RequestFeedback`), whereas Wayland uses separate attach, damage, and commit requests | Low |
| AppView | 4 | `xdg_toplevel` | Position and size come only from the window policy; v1 has no configure acknowledgement, while v2 adds dialogs (`CreateDialog`), `Configure` `serial`, and `AckConfigure` | Low |
| Seat | 5 | `wl_seat` | One logical seat per session; `Seat` v1 reports no capabilities while `Seat` v2 adds `Capabilities` (setting only the `KEYBOARD` bit in 0.2; live server/client runtime planned) | Medium |
| Keyboard | 6 | `wl_keyboard` | The server delivers physical usage and resolved key meaning without sending a key map and produces repeats itself (`Keyboard` v2 adds `trace` and scroll `NamedKey 10..=13` with v1 degradation); a compatibility service generates XKB key maps for Linux programs | Medium |
| ShellManager | 0x0100 (256) | `zwlr_layer_shell_v1` and `ext-foreign-toplevel-list-v1` | Offered only to the singleton privileged shell session; combines shell-surface creation, view-lifecycle and dialog notifications, focus/activation requests, logical output control, and foreground stop forwarding over reserved event slots without exposing raw peer credentials | Medium |
| ShellSurface | 0x0101 (257) | `zwlr_layer_surface_v1` | v1 `SetPlacement` permits `Shell` only, while v2 `SetLayer` and `SetPlacement` v2 permit `Background`, `Shell`, or `Overlay` and reject `Application` and `Trusted` with `PermissionDenied` without closing the session, alongside `SetVisible` and reserved `Configure` events | Low |

Protocol v0 also defines the 11 additional rows (5 reserved interfaces
`7..=11`, 5 active provisional core interfaces `12..=16`, and 1 reserved core
interface `17`), bringing the complete table in `kosmo-proto`
(`InterfaceId::ALL_V0`) and
[the protocol specification](features/display/proto.md) to 19 rows verified
one-to-one by `kosmo-proto-conformance`:

| Object | Number | Status (0.2) | Wayland | Difference | Difficulty |
| --- | --- | --- | --- | --- | --- |
| EmbeddedView | 7 | reserved | None | Server-controlled embedded slot bounds and revocation for nested views; omitted from `Welcome` and `Bind` returns `Unsupported` in 0.2 | High |
| Pointer | 8 | reserved | `wl_pointer` | Reserved message skeleton only in 0.2; omitted from `Welcome` and `Bind` returns `Unsupported` | Medium |
| Touch | 9 | reserved | `wl_touch` | Reserved message skeleton only in 0.2; omitted from `Welcome` and `Bind` returns `Unsupported` | Medium |
| TextInput | 10 | reserved | `zwp_text_input_v3` | Reserved message skeleton only in 0.2; omitted from `Welcome` and `Bind` returns `Unsupported` | Medium |
| ImeSession | 11 | reserved | `zwp_input_method_v2` | Reserved message skeleton only in 0.2; omitted from `Welcome` and `Bind` returns `Unsupported` | Medium |
| Popup | 12 | v0 (provisional) | `xdg_popup` | Anchored to a live parent surface with server-enforced placement bounds and dismissal notifications | Low |
| Clipboard | 13 | v0 (provisional) | `wl_data_device` and `wl_data_offer` | Single object using eager immutable snapshots sealed inline on copy (up to `4_096` bytes) under focus and fresh-serial gating, without delayed pull or cross-client data sources | Medium |
| Output | 14 | v0 (provisional) | `wl_output` | Logical output geometry and mode events only, hiding hardware DRM and plane details | Low |
| FrameCredit | 15 | v0 (provisional) | `wl_callback` | Dedicated paced frame-credit object carrying target time and interval hints | Low |
| PresentationFeedback | 16 | v0 (provisional) | `wp_presentation_feedback` | One-shot per-commit outcome (`Presented` or `Discarded`) carrying `commit_seq` and `trace`, omitting device-only hardware fields on hosts | Low |
| Capture | 17 | reserved | `ext_image_copy_capture_manager_v1` | Reserved slot only in 0.2: omitted from `Welcome`, `Bind` always returns `Unsupported` while keeping the session open, and release builds keep zero capture roles and zero real entrypoints | High |

### Trusted core and execution

See [the GUI security model](security.md) for the full threat catalog,
cross-project trust boundaries with `krepi`, and detailed boundaries of the
0.2 tier A pure cores.

#### Tiers and trusted modules

The display server's modules fall into three tiers. Tier A decides who gets
input and what on the screen can be trusted; it is the trusted base of the GUI.
Tier B affects usability and whether pictures are right, but decides no
permission. Tier C is policy and appearance. The GUI trusted base holds for GUI
properties only and does not enter `krepi`'s EL0 TCB; see
[the GUI security model](security.md#trusted-base-and-02-trusted-modules).

In the first release (0.1), the trusted core consists of three tier A pure
cores (`kosmo-scene`, `kosmo-focus`, and `kosmo-surface`) plus the tier A outer
modules of `kosmo-server` (sessions and roles, the part of request dispatch
that drives core transitions, global-key wiring, and the copy entry for client
buffers). Release 0.2 expands this trusted base to nine modules by adding three
layer D1 pure cores (`kosmo-clipboard`, `kosmo-indicator`, and `kosmo-capture`)
and listing `Trusted presentation` separately as a tier A outer module of
`kosmo-server`. The trusted base holds only these.

| Module | Tier | Crate |
| --- | --- | --- |
| Sessions and roles: identity, the set of roles, and quotas granted and checked | A, outer layer | A module of `kosmo-server` |
| The part of request dispatch that carries out transitions of the cores | A, outer layer | `kosmo-server` |
| Lifecycle of buffers and surfaces, quota counts | A, pure core | `kosmo-surface` |
| View tree, stacking order, occlusion and placement constraints | A, pure core | `kosmo-scene` |
| Focus routing, focus generation, the foreground session, the reserved key table and the server's part of global keys | A, pure core | `kosmo-focus` |
| Wiring of global keys: stop requests through the stop-request port, switch reports through the shell extension | A, outer layer | `kosmo-server` |
| Copy entry for client buffers: shared memory is read only through the copy function that it calls | A, outer layer | `kosmo-server`, calling the transport's copy function |
| Clipboard mediation: eager immutable snapshot sealing, focus and fresh-serial gating, quota accounting, and restricted-mode clearing | A, pure core + outer mediator | `kosmo-clipboard` (layer D1 pure core) and `kosmo-server` (outer mediator) |
| Trusted indicator: pure logical state and deterministic draw plans for the reserved area | A, pure core | `kosmo-indicator` (layer D1) |
| Screenshot authorization: role and expiry checks, uncapturable substitution, capture-indicator coupling, and release-build zero roles (`test-capture` test-build outer harness) | A, pure core + test-build outer harness | `kosmo-capture` (layer D1) and `kosmo-server` (`capture_gate`, default-off `test-capture`) |
| Trusted presentation: last-pass software blitting of pre-generated checked-in bitmaps into the reserved area | A, outer layer | `kosmo-server` (`trusted_presentation`) |
| Input pipeline: device records to key meanings, layers, and the timing of repeat and long press | B | A module of `kosmo-server` |
| Software compositing, damage, format conversion, private copies and rotation | B | `kosmo-compositor` |
| Wiring of the device ports, the headless and nested backends | B | `kosmo-server`, `kosmo-server-headless`, `kosmo-server-host` |
| Window and layout policy | C | `kosmo-wm` |
| Protocol decoding | Entry, in no tier | `kosmo-proto` |

- **Narrow interface.** Tiers B and C reach the core in two ways only: read-only
  queries of the pure cores (`&self`), and messages to the outer layer, which
  turns them into inputs of the cores. They never hold a mutable reference to
  the state of a core. `kosmo-compositor` depends on the pure cores, and they do
  not depend on it.
- **The entry.** `kosmo-proto` parses untrusted bytes. A defect in it can at
  most misjudge the requests of one session and cannot get past the rules of the
  cores; it has `#![forbid(unsafe_code)]`, bounded decoding and fuzz tests. It
  is held to level A1 but is not part of the trusted base, although the layout
  table marks it pure core.
- **Sessions and roles** are a tier A module of `kosmo-server`, written as a
  pure core is, only through inputs and outputs, without input and output of its
  own and without reading a clock, but it is no crate of its own and not subject
  to the layout step's pure-core checks. Quota counts are kept in the pure core
  that holds the objects: surfaces, buffers and buffer bytes in `kosmo-surface`,
  views in `kosmo-scene`.
- Release 0.2 adds three layer D1 tier A pure cores (`kosmo-clipboard`,
  `kosmo-indicator`, and `kosmo-capture`) and the separately listed
  `kosmo-server` tier A outer `Trusted presentation` module, expanding the
  trusted module list from 0.1's five modules to nine; tier B adds frame
  scheduling, presentation feedback, output management, and reconnection.

The first release (0.1) has five trusted modules, which remain unchanged in 0.2:

| Module | Where | Holds | Takes | Gives | Never |
| --- | --- | --- | --- | --- | --- |
| Sessions and roles | `kosmo-server`, tier A outer layer | For each session its identity, from the authenticated endpoint and simulated on a host, its set of roles and its quota limits | Connections with their identities, the grant table, session closes | Results of role checks, the interfaces offered in `Welcome`, the release of child objects at close | Trusts an identity that a message states; accepts a client's request for a role |
| Lifecycle of buffers and surfaces | `kosmo-surface` | The buffer table with owners, states and commit sequences, the role state of surfaces, and each session's counts of surfaces, buffers and buffer bytes, private copies included | Creation, commits, superseding, latches, finished copies, destruction, session closes | Exactly one `Released` for each commit, quota rejections, violations | Holds pointers or reads pixels |
| View tree | `kosmo-scene` | Outputs, layers (background, application, shell, overlay and trusted), views, stacking order and placement | View creation, the window policy's placement decisions, destruction | A read-only scene for compositing, hit tests, rejected placements | Decides placement: the policy decides, and it enforces the constraints |
| Focus and input routing | `kosmo-focus` | The holder of focus, the focus generation, the epoch, the pressed keys and the foreground session | Delivered key events, device records only to look up the reserved key table, the policy's focus decisions, the holder's disappearance, requests that carry an input generation | `Enter`, `Leave`, synthetic releases, keys for the holder, rejected requests | Resolves key meanings, which tier B has done; reads a clock |
| The server's part of global keys | State in `kosmo-focus`, the reserved key table; wiring in `kosmo-server` | The reserved key table and what judging a short press needs | Device records that hit a reserved key | A stop decision for the foreground session; switch reports for the shell | Recognizes the long press of a reserved key, which belongs to krepi's input driver |

The four parts of the 0.1 outer layer belong to those five modules: sessions
and roles is the first module; the wiring of global keys is the outer layer of
the server's part of global keys; the copy entry, which decides when to copy
which buffer and judges a failed copy a violation, is the outer layer of the
lifecycle of buffers and surfaces; and dispatch belongs to the module whose
core it drives. In 0.2, the clipboard mediator outer wiring, the test-build-only
capture harness, and the separately listed `Trusted presentation` module join
the tier A outer layer; the complete nine-module 0.2 table is in
[the GUI security model](security.md#02-trusted-module-list-nine-modules). On a
host, the code that really reads mapped memory is the server end of the client
transport port, in the tier B backend crate `kosmo-server-headless`, and on the
device in krepi's integration; it is outside the trusted modules.

#### Sessions, roles and placement

Roles:

1. Roles are granted once, when a session is set up: the outer layer looks up
   the authenticated identity in a grant table and grants what the table says.
   On a host the table is given when the server starts, in tests it is a table
   of simulated identities, and on the device it will come from krepi's
   application registration. Afterwards only the shell's policy and
   notifications of krepi's policy service may change roles; the first release
   has neither, so a session's roles never change.
2. The first release has two roles: application, which `CreateAppView` needs,
   and shell, which the shell extension needs. In 0.2, `kosmo-proto` reserves a
   `Capture` protocol object slot whose `Bind` returns `Unsupported` while
   keeping the session alive; release builds still have zero grantable capture
   roles and zero real capture entrypoints, and screenshot authorization is
   exercised only in test builds through `kosmo-capture` (real capture
   requests, consent dialogs, and portals come in 0.8). Input method and
   accessibility roles come later. Injected input is no role: scripted input on
   host and headless backends enters through the device ports and has nothing to
   do with client sessions.
3. At most one live session holds the shell role at a time. While one does, a
   new session of another identity entitled to it gets only the other roles that
   the table grants; the shell role can be granted again once the earlier shell
   session has closed.
4. A session can never raise its own roles, and closing a session releases all
   its child objects.

Placement constraints, enforced by the trusted core:

- Application views (including application dialogs) go only in the application
  layer. `Popup` views go only in the overlay layer. Shell views are created
  only through the shell extension: v1 places them only in the shell layer,
  while `ShellSurface` v2 via `SetLayer`/`SetPlacement` v2 permits the
  background, shell, or overlay layer. In the first release the overlay layer
  had no views. The trusted layer holds only the server's own trusted content.
- Once a reserved screen area is configured, which comes with the trusted
  indicator area, no layer other than the trusted layer intersects it.
- A decision that breaks a constraint is rejected and counted, and nothing
  changes.

When the holder's view is destroyed or its session closes, the focus core first
makes the holder none, increasing the focus generation, and then reports the
holder's disappearance to the window policy. If the policy names a new holder,
focus changes again by the same rules; otherwise it stays with none.

Global keys are recognized by their physical usage, before the key maps:

1. The reserved key table, the stop key and later system keys such as switch and
   home, is state of `kosmo-focus`, keyed by HID usage. On the device it comes
   from the physical keys registered in the configuration of krepi's input
   device services, on a host from the server's configuration. Neither the shell
   nor applications can change it; the shell can only configure shell actions
   through its extension.
2. The focus core looks up the usage of each device record in the reserved key
   table before the key map engine. A record that hits goes to the server's part
   of the [stop key](#stop-key): it never reaches the key map engine or routing,
   is never delivered as `Key` and cannot be grabbed. Only records that miss go
   on to the engine, so reserved keys need no entries in key maps.
3. The usage of a delivered key event is the physical usage of its device
   record.

The key maps are in tier B, so recognizing the stop key must not depend on them.

The compositor converts pixel formats only with the one conversion function of
`kosmo-types` that [pixel formats and buffers](#pixel-formats-and-buffers)
describe, both from client buffers into private copies and from the composed
buffer into a device's scan-out format, and never dithers. Its conversion
goldens use the same test vectors as the framework's. Ordered dithering, if ever
wanted, would first change the conversion function's rules.

#### Epoch and focus generation

The epoch identifies an instance of the display server:

1. The server does not produce its epoch: whoever starts it gives it. On the
   device it is the epoch that krepi's supervisor gives this service instance
   through krepi's start and recovery interface; on a host it is a start
   argument; in headless tests an injected constant. It is a constructor
   argument of `kosmo-focus`, never changes while the server runs, and is the
   same for every session, as `Welcome.epoch`.
2. It is at least 1; 0 is no epoch. The giver ensures that different instances
   have different epochs and that later ones are larger. The server only
   compares epochs for equality and never increases one, so it never runs out.
3. It is not the epoch of a device service, which changes when the device's
   holder changes; the server keeps its own epoch when a device service instance
   changes.
4. Reconnection across a server restart pairs `Session.Lost(Welcome.epoch)` (at
   most once per open `Session` v2+ session) or transport closure with
   `kosmo-client`'s `ReconnectLoop` (outside the six-method `ClientTransport`
   trait): clients require `new_epoch > prev_epoch`, reset session object and
   sequence state while carrying forward a non-regressing `next_id` so
   old-epoch handles fail locally with `InvalidState` (and `UnknownObject` on
   the wire), drop stale-epoch keyboard events, and emit
   `PlatformEvent::SurfaceLost` so applications and the shell rebuild surfaces
   and redraw full frames on the new epoch. On restart, the server's reserved
   trusted strip restores before any client connects or commits.

The focus generation:

1. The first release has one seat with one counter in `kosmo-focus`,
   `FocusGen(u64)`, a newtype of `kosmo-types`. At start the holder is none and
   the generation 0.
2. Each change of holder, to none included, increases the generation by 1; a
   request that leaves the holder unchanged leaves the generation unchanged.
   Every `Enter`, `Leave` and `Key` carries the epoch and the generation at the
   time it is sent.
3. Focus changes for four reasons only: user input, which the server reports to
   the shell as a global key and the window policy decides on; a decision of the
   window policy; the holder's disappearance, since a destroyed view cannot keep
   focus; and a request that carries a recent input generation. The application
   protocol has no such request in the first release; if the shell extension has
   one, it is defined with the extension and still goes through the focus core,
   which applies the rules of generations and releases to the shell's requests
   too.
4. A change first sends a synthetic release with the old stamp for each key
   pressed on the leaving side, then `Leave`, then `Enter` to the new holder,
   and empties the set of pressed keys.
5. Running out: like the [version types](#three-version-types), the generation
   only increases and never wraps. A change to none because the holder has
   disappeared always takes place and increases the generation; any other change
   takes place only if the increased generation is below `u64::MAX`, and is
   otherwise rejected and counted, with holder and generation unchanged. So the
   generation reaches `u64::MAX` only with the holder none, and focus then never
   changes until the server restarts with a new epoch. The pure core's
   constructor can set the starting generation, so tests start from
   `u64::MAX - 2`.
6. The foreground session, the target of the stop key's short press, is a
   separate item of `kosmo-focus`: the window policy decides it, the core
   records it, and it becomes none when its session closes. The first policy
   makes it the session of the full-screen application view. It does not change
   when the shell's switcher takes focus.
7. The stop key cancels the jobs of the foreground session. This is the session
   in focus while focus is on an application view, and differs only while focus
   is on one of the shell's views, where cancelling the shell's own jobs would
   make no sense.

#### Pure-core rules

These rules hold for `kosmo-scene`, `kosmo-focus` and `kosmo-surface`, and for
the three 0.2 layer D1 trusted pure cores (`kosmo-clipboard`,
`kosmo-indicator`, and `kosmo-capture`), as well as any later trusted pure
cores of the same layer. Detailed states, inputs, outputs, invariants, and
outer-layer boundaries for the three 0.2 pure cores (eager snapshot sealing on
copy for `kosmo-clipboard`, pure logical draw plans separate from outer-layer
bitmap blitting for `kosmo-indicator`, and test-build-only capture authorization
with a reserved `Capture` slot returning `Unsupported` on `Bind` for
`kosmo-capture`) are specified in
[Boundaries of the new tier A pure cores](security.md#boundaries-of-the-new-tier-a-pure-cores):

1. **Dependencies.** They depend only on `kosmo-types`, not on each other, not
   on `kosmo-proto`, which is provisional, and on no external package; they have
   no build script and no procedural macro. Facts that concern several cores
   come from the outer layer as inputs to each, such as "surface destroyed" to
   both `kosmo-scene` and `kosmo-focus`.
2. **Attributes.** `#![no_std]`, with `alloc` allowed;
   `#![forbid(unsafe_code)]`; no interior mutability, so no `Cell`, `RefCell`,
   atomics, `OnceCell` and the like. State changes only through step functions
   that take `&mut self`.
3. **Bounded.** The capacity of every collection is a constructor argument, such
   as the number of clients and objects per session from the quotas. Beyond it a
   step returns a distinct rejection and nothing changes.
4. **Deterministic.** No clock, since times are `MonoTime` inputs; no random
   numbers; no floating point; no hash containers, only ordered ones such as
   `BTreeMap`, or arrays. The same input sequence gives the same output
   sequence, and frozen vectors replay it.
5. **Total.** No input sequence makes them panic: arithmetic is checked, values
   from inputs are never unwrapped and indices never go out of bounds; errors
   are return values.
6. **Interface.** Each core has one step function,
   `step(&mut self, input) -> Outputs`, whose outputs are a bounded list of
   values, with no callbacks and no trait objects of the outer layer. Queries
   are read-only functions of `&self`; the compositor reads the scene through
   them.
7. **Keys.** The keys of objects in a core are newtypes of `u64` of that core,
   which the outer layer allocates and never reuses within an epoch, by the rule
   of protocol identifiers. The outer layer maps protocol identifiers to the
   keys of each core; keys shared by several cores are not added to
   `kosmo-types`.
8. **Checks.** The layout step checks rules 1 and 2 by the layout table's
   definition of pure core. That the cores depend only on `kosmo-types` and not
   on each other follows from the layers and the table: below layer D1 only
   `kosmo-types` and `kosmo-proto` exist, and pure-core crates never depend on a
   provisional crate; the cores list no same-layer crates. Review and contract
   tests, with numbered requirements, bounded exhaustive enumeration and frozen
   vectors, check rules 3 to 7.

#### Window policy module

1. **Tier and place.** `kosmo-wm` is in tier C and layer D2, outside the trusted
   base. It depends only on `kosmo-types`, neither on `kosmo-server` nor on the
   pure cores, and sees state only through the messages below, in which views
   and sessions carry the policy's own identifiers that the outer layer maps.
2. **Interface.** The policy trait, provisionally `WindowPolicy`, and its
   message types are in `kosmo-wm`. `kosmo-server` depends on `kosmo-wm` and is
   generic over the trait; the first policy and the stand-in policy of tests
   implement it.
3. **Messages.** The server tells the policy that a view appeared, with its
   session and the session's roles; that a view disappeared; that a session
   closed; that the holder of focus disappeared; the global keys reported to it,
   switch and the like but never the stop key; the requests that the shell
   extension forwards; and the output size. The policy decides placements (view,
   layer and rectangle), focus (a view or none), the foreground session (a
   session or none) and the stacking order. All of these are plain values.
4. **The core enforces.** The outer layer turns each decision into an input of
   the cores, which reject and count a decision that breaks the placement
   constraints or the focus rules, and nothing changes. The policy cannot give
   input to a view without focus or bypass the rules of generations and
   releases.
5. **No pixels, no input.** The policy never sees client buffers or key events,
   only the messages above.
6. **Execution.** The server calls it synchronously in its event loop, at the
   priority of requests, and each call does bounded work. It does no input or
   output, reads no clock, since times come in messages, and starts no threads.
   A panic in it ends the server.
7. **Later.** When the policy moves into the shell's process, these messages
   become part of the shell extension. Release 0.2 keeps `kosmo-wm` in-process
   with `kosmo-server` behind the splittable `WindowPolicy` value-message
   boundary, deferring process separation to a later review (such as 0.4
   shell-recovery work).
8. **Current implementation.** `WindowPolicy`, its message types, `NoopPolicy`,
   and `FullscreenPolicy` live in `kosmo-wm` (depending solely on
   `kosmo-types`). `kosmo-server` depends on `kosmo-wm` and is generic over
   `WindowPolicy`; replacing `FullscreenPolicy` with an independent stand-in
   policy without changing server core behavior is verified in
   `display/server-headless/tests/d2_wm_substitution.rs`.

The first policy shows applications full screen, one region per page.

#### Trusted presentation

The trusted indicator area and the stop and switch entries are drawn by the
server itself from pre-rendered bitmaps. The implementation and its test-build
capture harness live in `kosmo-server` and are documented in
[trusted presentation](features/display/trusted-presentation.md).

1. **Layer and area.** The trusted layer is above every other layer. Once a
   reserved area is configured, every other layer is clipped to leave it out.
2. **Who writes the pixels.** Logical trusted-indicator state and deterministic
   draw-plan selection live in the layer D1 pure core `kosmo-indicator`
   (zero pixels or bitmaps). The separately listed `Trusted presentation`
   module, a tier A module of the outer layer of `kosmo-server`, executes that
   plan and writes the trusted layer into the composed buffer last in each
   frame. The compositor, in tier B, composes the other layers and never writes
   the reserved area. The reserved area's pixels are a function of trusted
   state only, and a defect of the compositor cannot change them.
3. **Bitmaps only.** Trusted presentation only copies bitmaps of a fixed asset
   table to fixed positions: it parses no fonts or images, lays nothing out and
   depends neither on `kosmo-text` nor on `kosmo-render`. Both asset categories
   (custom-drawn glyphs and fixed interface labels/icons) are pre-generated and
   checked in as raw `Rgba8Premul` `.px` files alongside a `MANIFEST.toml`
   (listing filenames and SHA-256 digests) under `display/server/assets/trusted/`,
   embedded into `kosmo-server` via workspace-local `include_bytes!`; nothing is
   generated at run time, and the repository keeps zero `build.rs` scripts. The
   repository task `cargo xtask trusted-assets` (`--verify` for read-only
   verification) regenerates the fixed label bitmaps outside the product
   workspaces using `kosmo-text` (`--features trusted-asset-gen`) and
   `kosmo-render` over the unmodified fonts in `framework/text/assets/fonts/`
   and refreshes `MANIFEST.toml`, and `cargo xtask check` verifies every asset
   against `MANIFEST.toml` with zero-tolerance SHA-256 comparison. This keeps `display/` with zero cross-workspace
   dependencies (`uses = []`), avoids cross-workspace `include_bytes!`, and
   keeps `kosmo-server` under the MIT license. The bitmaps live in the server's
   own memory.
4. **Software compositing.** Trusted content is written while composing in
   software, never through a hardware plane.
5. **Failing closed.** While the trusted state is unknown, the indicator never
   shows normal.
6. **Variable content and font licensing.** Digits (`0`–`9`), short hexadecimal
   codes (`A`–`F`), timers and status symbols, such as the short code and timer
   of a restricted mode, use a fixed glyph set of the asset table: one bitmap
   per glyph at a fixed advance, without shaping. kosmo draws these glyphs
   itself, under its MIT license, and never extracts reusable glyph sheets from
   an OFL-1.1 font (doing so would create an OFL Modified Version). An
   application's display name comes from a name bitmap that a trusted party
   renders in advance and keeps with the application's registration, which kosmo
   asks krepi to provide; on a host a stand-in registration gives it. Fixed
   interface text, such as `"Stop"`, `"Switch"`, `"Unknown"` and `"Restricted"`,
   and icons are complete static pre-rendered images generated by
   `cargo xtask trusted-assets` from the two unmodified SIL OFL-1.1 interface
   fonts (`FiraMono-Regular.ttf` and `FiraSans-Regular.ttf`, neither carrying a
   Reserved Font Name) in `framework/text/assets/fonts/`: under SIL OFL-1.1
   (Preamble and Condition 5), complete static images created using the Font
   Software are not font files or Modified Versions, are not covered by the
   OFL-1.1 license, and ship under kosmo's MIT license while the original `.ttf`
   files stay untouched in `framework/text/assets/fonts/`.

#### Buffer sealing and private copies

The server seals a committed buffer by copying it:

1. **Meaning.** The content of a client buffer is taken when the server copies
   it. The server sends `Released` when the copy is done and never reads the
   buffer again. Compositing reads only the server's private copies, never
   client buffers. A client that writes its buffer before the copy tears only
   its own picture.
2. **When.** Handling a `Commit`, at the priority of requests, only marks the
   buffer committed; a newer commit of the same surface releases an earlier one
   that has not been copied, unread, and merges its damage. The copy happens at
   the output's next latch: the latch takes each surface's newest commit and
   copies its merged damage from the client buffer into the private copy in
   slices; each buffer copied is released at once, and then composing starts. So
   a private copy never changes during a frame, and of several commits within
   one frame only the newest is copied.
3. **One reading point.** Shared memory is read only in one copy function, which
   takes a buffer, a source rectangle and a target, and which the transport
   provides: the in-process channel's in safe Rust; the host transport's in
   `kosmo-server-headless`, the only unsafe code of kosmo that reads mapped
   memory, in a module of its own with a review of its own; on the device
   krepi's integration's. It reads word by word and never forms a `&[u8]` of the
   shared bytes. `kosmo-server`, `kosmo-compositor` and the six pure cores
   have `#![forbid(unsafe_code)]`. The function is `copy_rows` of the server end
   of the [client transport port](#client-transport-port). The client end of the
   host transport has its own code that creates memory objects and writes its
   own mapping, and never reads the server's memory.
4. **A failed read.** When the copy function reports that it cannot read, after
   a revocation on krepi or a mapping fault on a host, the server does not
   crash: it judges the session a violator and closes it with `BufferFault`. The
   transport must make such a failure a return value, never a signal: on a Linux
   host a buffer must carry the `F_SEAL_SHRINK` seal, and on a macOS host its
   descriptor must be a POSIX shared memory object.
5. **What krepi provides.** A client can grant a shared memory object to the
   server read-only, and while the server copies a committed buffer, a
   revocation by the client or its death causes no fatal fault in the server, at
   most a failed copy. How is krepi's decision.

Writing a buffer after the server has copied it, even before the client takes
`Released`, leaves the composed picture unchanged.

Private copies:

1. Each application view has one private copy in `kosmo-compositor`, always in
   `Rgba8Premul` and of the size of the view's `Configure`, which in the first
   release is the output's logical size. It is the source of the view's content
   in compositing, and it is allocated again when the view's size changes.
2. **Copy, then convert.** The conversion function reads a byte slice, and
   shared memory never becomes one, so conversion never reads a client buffer
   directly. For an `Rgba8Premul` client buffer, the copy function writes the
   damaged rows straight into the private copy. For the other formats, it copies
   each row into a row buffer of the outer layer, private memory of one
   `stride`, and the conversion function then writes it into the private copy.
3. **Other sizes.** A buffer is aligned with the view's top left corner, and
   what lies beyond the view is clipped. Parts of the view that the buffer does
   not cover keep the private copy's previous pixels; an uncommitted `Main` or
   `AppView` private copy initializes to opaque black, `Rgba8Premul`
   `(0, 0, 0, 255)`, whereas translucent roles initialize to fully transparent
   `(0, 0, 0, 0)` until their first commit so unpainted transparent margins
   never appear as black blocks (`kosmo-server` calls
   `PrivateCopies::allocate_transparent` for `Popup`, `Dialog`, and
   `ShellSurface` v2 (`version >= 2`), while v1 `ShellSurface` keeps opaque
   black; `PrivateCopies::allocate_for_kind` is used in compositor tests).
   This is no protocol error.
4. **Quota.** The bytes of a private copy count toward the session's quota of
   buffer bytes from `CreateAppView`, which otherwise fails with `QuotaExceeded`
   for buffer bytes, until the view is destroyed; `kosmo-surface` counts them.

#### Execution model

1. **One thread.** The server has one thread and one event loop, and every
   module, the window policy and compositing included, runs on it; it starts no
   threads.
2. **Four priorities,** the lower number first:
   - 0, control: the server's part of the stop key and the other reserved keys,
     sending stop requests and taking their reports;
   - 1, input: the other device records through the key maps and layers to the
     focus core and into the clients' event queues; the timers of repeat and
     long press; the display events of the device ports, such as completions,
     released buffers and epochs;
   - 2, requests: request frames and calls of clients, calls of the window
     policy, requests of the shell extension;
   - 3, compositing: latches, copies, slices of compositing and device commits.
3. **A round.** Each round (a) does all work of priorities 0 and 1 that has
   arrived, from the bounded queues of the device ports; (b) serves priority 2,
   rotating over the sessions; and (c) does one slice of priority 3. After each
   slice of (b) it checks the sources of priorities 0 and 1 and, when there is
   new work, does it as in (a) before continuing (b) where it stopped. After (c)
   the round ends, and the next starts with (a). New input thus waits at most
   one slice, a request at most one slice of compositing, compositing advances
   at least one slice per round, and every session gets its turn in every round.
   With no work, the server waits for any source until the nearest timer of
   repeat, long press or a frame's deadline; ports never block, and the only
   wait is the root port's `wait`.
4. **Control never queues.** When a device record hits the stop key, its
   handling runs at the step that reads it, and the request goes out at once,
   without waiting for the other records of the batch to be routed; the port to
   krepi's supervisor reserves room for these requests. Records are handled in
   the order they arrive and never reordered, which would change the order of
   key states.
5. **Never blocking.** The server never waits for a client. Calls to the
   stop-request port and the device ports do not block the loop; their reports
   arrive as events of priority 0 or 1.

Slices, rotation and the frame budget:

1. **Slices.** A slice of priority 2 is one request frame, with the window
   policy calls it causes. A slice of priority 3 is the copy after a latch or
   compositing of at most `SLICE_PX` pixels; copying and compositing have the
   same granularity, divided by damage rectangle and by row segments from top to
   bottom within it, in a fixed order, copying first. `SLICE_PX` is 16,384 in
   the first release, so a whole frame of 800 by 480 pixels takes about 24
   slices.
2. **Rotation.** Each round, priority 2 starts with the session after the one
   where the previous round started, in the order of session keys, and serves at
   most `REQ_PER_ROUND`, 8, slices of each session, in the order that the
   session sent them. Window policy calls caused by events of priority 0 or 1,
   such as the holder's disappearance, are made while handling that event, with
   the same bounded work.
3. **Flooding.** However much client A submits, client B's input is routed at
   priority 1 at the next check, at most one slice after it arrives; B's `q`
   queued request frames are processed within $\lceil q / 8 \rceil$ rounds. A's
   extra submissions wait in A's own request queue, and A gets `QueueFull` when
   it is full.
4. **Frame budget.** Each output has a budget `T` in nanoseconds, its refresh
   interval: $10^{12}$ divided by the refresh rate in millihertz from the device
   port's output description, rounded to whole nanoseconds. On the device the
   refresh rate is that of the mode that the display device service reports, and
   on QEMU the interval of its timer-generated vblank. The headless and nested
   backends take the mode of their simulated output from their start
   configuration, by default 60,000 mHz, which gives 16,666,667 ns, and tests
   inject it; the nested backend never takes the host window's refresh interval.
5. **Clock.** The server reads one monotonic clock, the same source as the
   timing of repeat and long press, in `MonoTime`. The clock is injected, and
   backend crates build the real clock. The server reads it at the start of each
   round and after each slice. Headless tests use a virtual clock that only the
   driver advances, and may inject a duration per slice, so that compositing
   becomes slow in virtual time.
6. The constants `SLICE_PX`, `REQ_PER_ROUND` and the default `T` are not based
   on measurements. Changing their values after measuring on the device does not
   change these rules.

When compositing is slow, frames are dropped, never input or the stop key:

1. **One frame at a time.** Each output has at most one frame in progress and at
   most one device commit that has not completed.
2. **Latch.** When an output has damage to compose, no frame in progress and its
   previous device commit completed, priority 3 starts a frame for it: it takes
   each surface's newest committed buffer, and the frame's damage is the union
   of the surfaces' damage since the previous frame, the changes of the view
   tree and the changes of trusted content. It records the latch time `L`, and
   the frame's deadline is `L + T`.
3. **Finish, then commit.** When the last slice of a frame is done, the frame
   goes out as one device commit of its update regions. A frame past its
   deadline is not given up: it is finished slice by slice and committed. The
   deadlines it misses are the dropped frames.
4. **No queue, only the newest.** Commits that arrive after a latch wait for the
   next latch, which takes only each surface's newest commit and releases older
   ones unread, merging their damage. When compositing is slow, fewer frames go
   out, and clients get `Released` later, so single-buffered clients slow down
   too; the server builds up no backlog.
5. **Input and stop are unaffected.** Priorities 0 and 1 come first in each
   round and are always done completely, slices are bounded, compositing never
   waits and frames never queue. So the number of records handled and of
   routings in a period depends only on the records that arrive, not on the
   speed of compositing, as long as the queues of the input device ports do not
   overflow; an overflow there is reported by the device service as `Dropped`
   and is never caused by compositing. A stop request goes out at priority 0
   whatever frame is in progress. When an injected duration per slice makes a
   frame longer than `T`, fewer frames go out in a period than deadlines pass,
   while the records handled and the routings at priorities 0 and 1 are the same
   as without it. The frame state of rules 1 to 4 is in `kosmo-compositor`, with
   times and the copy function given by the caller, so it does not depend on
   `kosmo-server`, whose loop calls the same code; a test driver can run the
   same check without the server's loop, routing each round's records through
   `kosmo-focus` and then letting compositing do one slice.
6. **Trusted content does not wait.** Once there is trusted content, the
   reserved area, which no other layer intersects, does not wait for the frame
   in progress: at the next moment without an uncompleted device commit, trusted
   presentation writes the reserved area and commits it alone, and the frame in
   progress goes out afterwards without it. The feedback of the stop key thus
   does not slow down with compositing.

Input routing and compositing may become two execution contexts once krepi
offers threads to the display server; the window thread of the nested backend
stays as it is.

#### Fault scope

The trusted core, the compositor and the window policy share the server's
process:

- A defect of the compositor can garble the picture, but cannot give input to
  the wrong client, because tiers A and B meet only through the narrow
  interface.
- A defect of the window policy can bring the server down.
- A panic of any module ends the server's process. The first release has no
  reconnection, so its clients get `Disconnected` and end; release 0.2 adds
  client reconnection against a new server epoch while keeping the same-process
  fault boundary for `kosmo-wm` and `kosmo-compositor`.

### Device ports

The display server reaches devices, clients and krepi's supervisor only through
ports that kosmo defines. What kosmo needs from krepi behind these ports is
listed in [requirements on krepi: display and
devices](requirements/display-and-devices.md).

#### Port structure

1. **Two layers.** kosmo's side is Rust traits and plain values, whose
   signatures contain no krepi, IPC or host types. krepi defines and versions
   the interfaces of its device services and of its supervisor's control
   endpoint, and krepi's integration holds the glue between the two layers.
   kosmo's traits change only by a design change of kosmo; a new version of
   krepi's interfaces is adapted in the integration.
2. **Place.** The traits of the device ports for display and input, of the
   session transport, which is the server end of the client transport port, and
   of the stop-request port are in a port module of `kosmo-server`. The client
   end of the client transport port is in `kosmo-client`. The ports' own value
   types, such as identifiers of instances and outputs, the epoch of a device
   service, events, errors and the peer's identity, are defined in the same
   module, not in `kosmo-types`; the ports use only types that `kosmo-types`
   already has, such as `InputRecord`, `HidUsage`, `MonoTime` and `PixelFormat`,
   and change neither the [event record](#event-record) nor the [pixel
   formats](#pixel-formats-and-buffers).
3. **The root port.** The server is generic over one root trait, provisionally
   `ServerHost`. Through associated types and accessors it gives every display
   device instance, every input device instance, the session transport and the
   stop-request port, and it has two methods: `now(&self) -> MonoTime`, the
   server's monotonic clock, and
   `wait(&mut self, deadline: Option<MonoTime>) -> ServerWaitEnd`, which ends
   with `Ready`, `Deadline` or `Idle`. No method of any port blocks; `wait` is
   the only call of the server that blocks, and it returns `Ready` as soon as
   any source, a device event, an input record, a frame or connection of a
   session, or a stop report, has work. The headless backend never blocks:
   without work it returns `Deadline` or `Idle`, as the deadline has passed or
   not, and only its driver advances its clock. The headless backend, the nested
   backend, whose window events and host transport share one wait through a
   wake-up handle, and later krepi's integration implement it.
4. **Clock domain.** The time of input records, the times of device events and
   `now()` are in one monotonic clock domain. The port's implementation converts
   interrupt timestamps into it.
5. **Instances.** The display and input instances are given when the root value
   is built and do not grow in the first release; their epoch changes and
   removal are part of the ports, and hot plugging comes later as a compatible
   revision.
6. **No external memory in the server.** `kosmo-server` has
   `#![forbid(unsafe_code)]`. It reads and writes external memory, scan-out
   buffers and client buffers, only through methods of the ports, and the unsafe
   code that these methods need is in the backend crates or in krepi's
   integration.
7. **Inbound values are checked.** The server checks the handles, identifiers,
   counts and array lengths that ports hand it against the bounds of this
   section; unknown handles and values out of range are port errors and never
   cause a panic. Sequences of device events are fuzz tested.
8. **Size.** The root port has 2 methods besides its accessors, the display
   device port 6 operations and 5 events, and the input device port 4 operations
   and 2 events; the client transport and stop-request ports state their own
   sizes.

A single-threaded server cannot block on several ports, so all sources share one
wait, as the framework's backend does with its platform interface's one `wait`.

#### Display device port

The trait is provisionally `DisplayDevice`, and one value is one instance of
krepi's display device service.

1. **Instances and outputs.** An instance has its own epoch, a `DeviceEpoch`
   newtype of `u64` compared only for equality, and from 1 to `MAX_OUTPUTS`
   outputs, 4 in the first release. On the Raspberry Pi 5 one instance drives
   both HDMI outputs, and each DSI display and QEMU's virtio-gpu is an instance
   of its own.
2. **Output enumeration.** `info()` gives the instance's epoch; its
   capabilities, which state the items that the [minimal frame-buffer
   subset](#minimal-frame-buffer-subset) may lack: whether it sends `Vblank` and
   `Released`, how many scan-out buffers each output can allocate
   (`max_scanouts`) and whether it has panel power; and for each output its
   identifier, its current mode (width, height and refresh rate in millihertz),
   the formats it can scan out, a subset of the four pixel formats, and the
   transforms that its scan-out hardware can do, a subset of the eight
   symmetries of the plane that always contains the identity. v0 has only the
   current mode, without a mode list or mode switching.
3. **Scan-out buffers.**
   `alloc_scanout(output, format) -> Result<Scanout, DeviceError>` returns a
   handle and the stride of a buffer of the current mode's size, which the
   device service allocates; the server provides no pages. The server never maps
   scan-out buffers:
   `write_scanout(scanout, rect, src, src_stride) -> Result<(), DeviceError>`
   copies a rectangle of the server's private composed result, already in the
   scan-out format, into the scan-out buffer. How scan-out buffers are mapped is
   krepi's detail behind this method.
4. **Atomic commit.**
   `commit(output, scanout, damage) -> Result<CommitId, DeviceError>` takes a
   list of at most `MAX_COMMIT_RECTS` update regions, 16 in the first release
   like `MAX_DAMAGE`, and the server merges more before committing. An output
   has at most one commit that has not completed; another commit returns `Busy`,
   which is backpressure, not an error. A commit takes effect atomically per
   output: its scan-out buffer and update regions take effect together with
   `Completed`, and when it commits another scan-out buffer, the device shows
   nothing of it before `Completed`. With a single scan-out buffer,
   `write_scanout` writes the buffer that is being scanned out and may be seen
   before the commit, so the port does not prevent tearing then. Commits across
   outputs are not atomic in v0. A commit has no plane argument: each output
   scans out one plane.
5. **Panel power.** `set_power(output, PanelPower)` turns a panel on, to standby
   or off, and returns `Unsupported` when the instance has no panel power. In
   the first release only the conformance suite calls it; the brightness and
   screen-off policy comes later.
6. **Events.** `take_events(out) -> usize` never blocks and gives at most
   `out`'s length events: `Completed { commit, time }`,
   `Vblank { output, time }`, `Released { scanout }`, `HolderLost` and
   `EpochChanged { epoch }`. The enum and each variant are `#[non_exhaustive]`,
   so hot plugging, time sources and mode events can be added as compatible
   revisions. `time` is in the ports' clock domain. Whether a completion states
   its time source is krepi's decision, and v0 has no such field. The vblank
   events that the device service generates with a timer on QEMU are the same
   events as those of hardware vblank.
7. **Errors.** `DeviceError`, `#[non_exhaustive]`, has `Busy`, `Unsupported`,
   `NotHolder`, `StaleHandle` for a handle of an earlier epoch,
   `InvalidArgument`, `Exhausted` for more scan-out buffers than `max_scanouts`,
   and `Failed`.
8. **Modes and rotation.** The server holds the policy: it chooses the mode, the
   orientation and the brightness; krepi's driver carries out clocks, scan-out
   and mode switching. v0 has no mode list, no mode switching, no brightness and
   no backlight operation, and the server uses the current mode that `info()`
   gives. When the chosen orientation is in an output's transforms, it will be
   requested from the hardware through the port; otherwise the server rotates
   while it composes, and the scan-out buffer it commits is already in the
   panel's native orientation. In the first release the orientation is always
   the identity and compositing does not rotate. Runtime mode switching,
   rotation and hot plugging will add a mode list and a request for hardware
   transforms as compatible revisions. The brightness and screen-off policy
   belongs to kosmo and the backlight mechanism to krepi.

#### Minimal frame-buffer subset

krepi implements a minimal frame-buffer subset of the display device service
first: one plane, a fixed mode, update regions, completion events and a single
holder. Its profile states for each item of the display device port whether the
subset has it; an item that it may lack is reported by the instance's
capabilities, and the server chooses its fallback from them, never by waiting
for an event that does not come.

| Item | In the subset | When it is missing, the server |
| --- | --- | --- |
| Output enumeration: current mode, formats, transforms, capabilities | Always | — |
| Allocation of scan-out buffers, at least one per output | Always | — |
| `write_scanout` | Always | — |
| Commits with update regions | Always | — |
| `Completed` | Always | — |
| `HolderLost` and `EpochChanged`, which in the subset come only when the device service restarts | Always | — |
| `Vblank` | May be missing | Computes the frame deadline from the current mode's refresh rate, without waiting for a vblank, and commits the next frame once the previous commit has completed |
| `Released` | May be missing | Treats the `Completed` of a commit on an output as the release of the scan-out buffer of the previous commit there; with a single scan-out buffer, it writes again after `Completed` |
| A second scan-out buffer per output | May be missing | Uses one buffer: writes the damage into it only while no commit is pending and then commits, without protection from tearing |
| Panel power | May be missing | Never calls `set_power`; the panel stays on |
| Hardware transforms other than the identity | May be missing | Performs every orientation while composing in software; the first release always uses the identity |

- The subset has no second holder; the [holder handover](#holder-handover) is
  written for the full device service and checked with a configuration of the
  headless backend.
- One plane and a fixed mode are not items of the profile, since the v0 port has
  only the current mode and one plane per output.
- In its subset configuration, the headless backend lacks the last five items
  and has the first six.
- The epoch events are always present because after the device service restarts,
  old handles are no longer valid and the server must allocate its scan-out
  buffers again.

#### Holder handover

The display server holds the display device service, and krepi's minimal
recovery client is the only other holder that may take over scan-out; when it
does is krepi's rule.

1. **While the server is gone,** the display device service keeps the last
   frame, and the server does nothing for that: it neither clears the screen nor
   withdraws its last commit when it exits. The headless backend keeps the last
   committed frame after the server stops, for tests to read back.
2. **`HolderLost`:** a second holder has taken over scan-out, or the device
   service no longer serves this server. The instance's scan-out buffers and
   commit handles are no longer valid. A commit that has not completed counts as
   ended, and the server stops waiting for its `Completed`, stops writing
   scan-out buffers and committing, and stops composing for these outputs.
   Clients, input and the server's part of the stop key carry on: the recovery
   client takes no input, and the server still holds the input device services.
   A write or a commit while the server does not hold the instance returns
   `NotHolder`, and the server does not retry.
3. **`EpochChanged { epoch }`:** the device service hands scan-out back with a
   new epoch, or gives it to the server after restarting. Handles of the old
   epoch are no longer valid, and the port delivers no events of the old epoch
   after `EpochChanged`. The server reads `info()` again, allocates its scan-out
   buffers again, composes each output whole and commits it once with the whole
   output as its update region; it assumes nothing about what the screen shows.
   If an output's size or format has changed, it follows the new enumeration;
   the first release has a fixed mode, and the headless backend does not
   simulate such a change.
4. **Two epochs.** The epoch of a device service and the [server's
   epoch](#epoch-and-focus-generation) are separate: a handover changes neither
   the server's epoch nor the focus generation, and v0 sends clients nothing
   about it.
5. **Never both.** The server writes and commits only while it holds the
   instance; who holds it and when it is handed back are krepi's rules. kosmo
   neither implements nor calls the minimal recovery client and prepares no
   bitmaps for it; its bitmaps are prepared in the panel's native orientation.
6. The holder of the input device services does not change during a handover.
   Display-server restarts and client reconnection are separate from device
   handover and advance the server epoch via `Session.Lost` and
   [`ReconnectLoop`](features/display/client.md#reconnection).

#### Input device port

The trait is provisionally `InputDevice`, and one value is one instance of
krepi's input device service.

1. **One queue per instance.** Each input device service is an instance with its
   own epoch, description, queue of records and state query, and the port never
   merges instances into one queue. [Device records](#device-record) therefore
   carry no device identity; the server tells instances apart by their port
   values.
2. **Records.** `take_records(out) -> usize` never blocks and gives
   `InputRecord` values in the order they arrived, at most `out`'s length per
   call; a packet may span two calls. Their times are already converted into the
   ports' clock domain.
3. **Description.** `info()` gives the epoch; the class, `Keyboard`, or
   `Buttons` for an instance with keys only, such as a driver of buttons on
   general-purpose pins; a layout hint, which chooses the key map and tells
   apart keyboards that send the same usages; and the reserved keys registered
   in the instance's configuration, with usage and kind, which in the first
   release is only the stop key. The seat's reserved key table is the union of
   the usages that its instances register. Debouncing and keyboard lights are
   not in v0.
4. **State query.** `query_state(out) -> Result<(), DeviceError>` gives the
   usages that the instance currently reports pressed, at most `MAX_PRESSED`, 32
   in the first release.
5. **After a loss.** When the server reads `Dropped`, it drops the instance's
   records up to the next `PacketEnd`, queries the state, and synthesizes a
   release, marked `synthetic`, for each key that it believes pressed but the
   instance reports released. It never adds a press for a key that the instance
   reports pressed but the server never saw pressed, and never sends a stop
   request because of a query.
6. **Epoch changes and removal.** `take_events(out)` gives
   `EpochChanged { epoch }` and `Removed`, `#[non_exhaustive]`. After either,
   the server synthesizes releases for the keys pressed on that instance,
   empties its set of pressed keys and its unfinished packets, and drops every
   record of the old epoch; layer keys held on that instance count as released.
   Adding instances, hot plugging, is not in v0.
7. **Order across instances.** Each round the server first takes the instances
   that registered reserved keys and then the others in the order of
   construction, each up to what has arrived. Packets never interleave: an
   instance's packet reaches the key maps only after its `PacketEnd`, while
   complete packets of other instances may go first; records that hit a reserved
   key are still handled when they are read.
8. **One seat.** The first release has one seat, to which every `Keyboard` and
   `Buttons` instance belongs. When several instances press the same usage, only
   the first press is delivered, and the release is delivered with the last
   release.

#### Stop-request port

The trait is provisionally `StopPort`, in the port module of `kosmo-server`. It
carries the stop key's short press to whoever cancels the jobs of the foreground
session.

1. **Request.**
   `request(&mut self, req: StopRequest) -> Result<StopId, StopError>` never
   blocks. `StopRequest { peer: PeerId, scope: StopScope }`: `PeerId` is the
   peer identity that the session transport gave when it accepted the session's
   connection, from the authenticated endpoint on the device and simulated on a
   host, and the port's implementation finds the session's restricted stop
   capability on the device, or the stand-in's target on a host, from it.
   `StopScope` has only `FocusedJobs` in v0 and is `#[non_exhaustive]`. v0 has
   no trace number.
2. **Reports.** `take_reports(out) -> usize` never blocks and gives
   `StopReport { id, progress }`, where `StopProgress` is `Accepted` or
   `Rejected(StopRejected)` in v0 and is `#[non_exhaustive]`; the stages that
   krepi's supervisor reports will be added as a compatible revision.
3. **Room.** The port reserves room for requests. When it is full, `request`
   returns `StopError::Full`; the server counts it and reports it to the shell,
   and neither retries nor blocks.
4. **Wiring.** `kosmo-focus` gives the decision to stop the foreground session
   as a plain value, and the outer layer of `kosmo-server` takes that session's
   `PeerId` and calls `request`.
5. **On the device** the request goes to the control endpoint of krepi's
   supervisor, with the session's restricted stop capability, which can stop
   only that session. The supervisor first asks the job service to cancel
   cooperatively and, past a grace period, ends the session's isolated worker
   processes, reporting each stage. Who carries this out, how long the grace
   period is and how the server gets the capability are krepi's rules.
6. **On a host** a stand-in implements the port: it calls
   [`cancel_session`](#cancelling-a-session) of the job layer of the foreground
   session's client and reports `Accepted`. Tests of the server alone use a
   stand-in that records requests.
7. **Not the application's cancel key.** The `Cancel` key goes through the
   framework's `CancelJob` to the application's own job layer, and has nothing
   to do with the stop key.
8. Registering the foreground session with krepi is not in the v0 port; it will
   be a method with a default implementation, added as a compatible revision.
9. The port has 2 methods and 2 kinds of report.

#### Client transport port

The client transport port is provisional with protocol v0, whose frames it
carries.

1. **Two ends.** It is a pair of traits, implemented independently: the client
   end `ClientTransport` in `kosmo-client`, and the server end
   `SessionTransport` in the port module of `kosmo-server`. By the direction
   rules of the [source layout](#source-layout), no crate depends on both
   `kosmo-client` and a server crate, so each end's in-process implementation is
   tested against stand-ins, and a real client and a real server connect only
   through the [host transport](#host-transport), in two processes.
2. **Frames and capabilities.** Both ends carry byte frames without decoding
   them. A transport keeps message boundaries: one message is one frame of at
   most `MAX_FRAME_V2 = 8_192` bytes. This bound is a constant, the same for
   every session, since a transport is not told the version of the session; the
   decoder applies the bound of that version, which is `MAX_FRAME = 512` bytes
   on `Session` v1. A received frame is copied into the caller's private buffer
   before it is handed over. Memory objects never enter frames; they are
   attached to calls, as the associated type `Memory` of both ends. The
   signatures thus do not depend on the types of `kosmo-proto`, and changes of
   the protocol's object model do not change the port.
3. **Client end.** A value is the connection of one session; connecting is
   construction, not a method of the trait. Release 0.2 keeps
   `ClientTransport` and its 6 methods unchanged (alongside `DisplayDevice`,
   `InputDevice` and `StopPort`): client reconnection constructs a fresh
   transport connection through a reconnect factory closure outside the trait
   (such as `FnMut() -> Result<T, TransportError>`, with in-process tests
   supplying a new loopback channel from the factory) and completes the
   `Session` v2 reconnect handshake.

   | Method (sketch) | What it does |
   | --- | --- |
   | `call(frame, mem: Option<&Self::Memory>, reply, deadline: Option<MonoTime>) -> Result<usize, TransportError>` | A synchronous call: sends one frame with at most one memory object and waits for its reply until the optional deadline, returning the reply length; at most one call at a time |
   | `send(frame) -> Result<(), TransportError>` | Puts a frame into the request queue of `C_R` frames; when it is full, returns `QueueFull` and sends nothing |
   | `take_event(out) -> Result<Option<usize>, TransportError>` | Takes one event without blocking, returning `Some(len)` or `None`; taking it advances the read position that the server sees |
   | `wait(deadline: Option<MonoTime>) -> Result<WaitEnd, TransportError>` | Waits for an event, the deadline or a disconnection; `WaitEnd` is `Events`, `Deadline` or `Idle`, as for the platform interface's `wait` |
   | `create_memory(len) -> Result<Self::Memory, TransportError>`; `memory_mut(&mut m) -> Result<&mut [u8], TransportError>` | Creates a memory object that can be attached to a call, and gives a writable view of it, into which the client writes a buffer's pixels |

   Deadlines are `MonoTime` in the clock domain of the framework's `Clock`, and
   both `call`'s and `wait`'s deadlines may be `None` when the caller waits
   without one. `TransportError`, `#[non_exhaustive]`, has `QueueFull`,
   `Timeout`, `Closed`, `TooLarge`, `Exhausted` and `InvalidMemory`. After a
   call times out the connection is closed, and a late reply is never
   delivered. `kosmo-client` turns these errors, its own decoding failures and
   a `Violation` from the server into the three transport results of [protocol
   errors](#protocol-errors). The client end has 6 methods.
4. **Server end.** No method blocks; the server waits in the root port's `wait`.

   | Method (sketch) | What it does |
   | --- | --- |
   | `accept() -> Option<Accepted>` | A new connection with its peer identity `PeerId`, from the authenticated endpoint on the device and simulated on a host |
   | `take_call(conn, out) -> Option<Call<Self::Memory>>` | Takes the session's call without a reply: its frame and its memory object |
   | `take_queued(conn, out) -> Option<usize>` | Takes the next frame of the request queue, in order |
   | `reply(conn, frame) -> Result<(), TransportError>` | Replies through the session's one reply slot |
   | `post(conn, frame) -> Result<(), TransportError>` | Puts an event into the ring of `C_E + R` frames; the server counts ordinary and reserved events by the [transport rules](#transport-rules) |
   | `events_taken(conn) -> u64` | The number of events that the client has taken, its read position |
   | `close(conn)`; `ended() -> Option<ConnId>` | Closes a session; gives a connection whose peer has gone |
   | `copy_rows(mem, src, dst, dst_stride) -> Result<(), CopyFault>`; `drop_memory(mem)` | The only place that reads shared memory: copies a rectangle, by the source's offset, stride and bytes per pixel, into the server's private bytes; out of bounds or unreadable gives `CopyFault`, and the server judges the session a violator |

   The server end's `TransportError` (in `kosmo-server`, distinct from the
   client end's) is `#[non_exhaustive]` with `UnknownConn`, `TooLarge`,
   `QueueFull` and `Closed`. The server end has 10 methods.
5. **What both ends guarantee.** One message is one frame. Frames put into the
   request queue before a call can be taken when the server takes that call.
   When the client takes an event and then sends a request or a call,
   `events_taken` has counted that event when the server reads it. Each session
   has one reply slot, `C_R` request slots and `C_E + R` event slots, whose
   numbers the in-process implementations take as constructor arguments and the
   host transport has as constants. The in-process implementations, the host
   transport and a later transport on krepi all guarantee the same.
6. **In-process implementations.** The client end's is in `kosmo-client`:
   deterministic, with injectable time and in safe Rust only. Its peer is a
   stand-in that the test gives; `call` gets its reply on the same thread
   through an advance function given at construction, and returns `Timeout` if
   the stand-in becomes idle without replying, never looking at the wall clock;
   `wait` never blocks, as in the headless backend. The server end's is in
   `kosmo-server-headless`, and its peer is a stand-in client that encodes with
   `kosmo-proto`.
7. The events of the shell extension take the path that [shell
   extension](#shell-extension) describes.

### Key map engine and the stop key

#### Key maps

1. **Place.** The key map engine is the input pipeline module of `kosmo-server`,
   in tier B and tested at level A0. Its judgements of time use only `now()` and
   the time of records, never a real clock.
2. **Pipeline.** An instance's records go to the reserved key table of
   `kosmo-focus`, which sends those that hit to the server's part of the [stop
   key](#stop-key); the others go to the engine, which keeps the pressed keys,
   the PC modifiers and the layer state, resolves meanings and times repeat and
   long press; it delivers `KeyEvent` values, as the [delivered key
   event](#delivered-key-event) defines, to the focus core.
3. **Data model.** A key map is constant data with an identifier and a set of
   key definitions, keyed by HID usage, the physical key. Each key is exactly
   one of:
   - a **layer key**, Shift, Alpha or Fn, which only changes the layer state;
   - a **PC modifier**, usages `0xE0` to `0xE7` of the keyboard page `0x07`,
     which changes the low 8 bits of `ModSet` and is delivered on press and
     release;
   - an **ordinary key**, with one entry for each set of layers that the map can
     produce, a subset of Shift, Alpha and Fn. An entry is one key meaning, two
     key meanings told apart by the PC's second level, which any PC Shift
     selects, or explicitly empty. The key also has a kind of timing: no repeat,
     repeating, or long press.

   Caps Lock, Num Lock and a third level such as AltGr are not in the first
   release; the United States host key map needs none of them. Combinations,
   sequences, dead keys and sticky keys are not in the first release's engine
   and are added by a design change. The source form of the data, Rust constants
   or a text table of kosmo that generates them, is chosen with the
   implementation, but it expresses exactly this model.
4. **Resolution and delivery.**
   - When an ordinary key is pressed, the engine takes its entry for the current
     set of layers, those whose state is not off, and then the meaning for the
     PC's level. A key without an entry or with an empty one is not delivered,
     since `KeyMeaning` has no "none", and neither is its release. Pressing any
     ordinary key, with or without a meaning, consumes latched layers.
   - The meaning is fixed at the press: the release, the repeats and the long
     press of one press carry it, whatever happens to layers and modifiers
     afterwards.
   - Layer keys are not delivered in v0; they show only in the meanings of later
     keys and in the high 8 bits of `ModSet`. When a client needs them, such as
     a compatibility service that wants raw key codes, they will get `NamedKey`
     entries and be delivered, with a new Keyboard version.
   - PC modifiers are delivered on press and release, synthetic releases
     included. Their meaning is one of four `NamedKey` entries, provisionally
     `ModShift`, `ModCtrl`, `ModAlt` and `ModGui`, the same for the left and the
     right key, which the usage tells apart; they neither repeat nor long-press.
     Scripts run through both the framework and the server need them: such a
     script can press Shift only with a modifier line, whose device record gives
     the next character its shifted meaning, and the test compares the server's
     meanings and modifiers with the script's.
   - When several instances press the same usage, only the first press is
     delivered, and the release with the last release.
   - Each delivered press records the focus generation. When focus changes, the
     press's repeat and long-press timing is cancelled and it produces no
     further events: its physical release does not reach the new focus. The
     focus core sends the synthetic release and `Leave`.
5. **Choosing a map.** Each input instance gets a key map by the layout hint of
   its description, from the maps in the server's configuration: start arguments
   on a host, injected in tests. The first release has only the [host key
   map](#host-key-map), which is also used for a hint that the server does not
   know. The layer state belongs to the seat and is shared by all instances.
6. **Checks.** A unit test checks each key map: every ordinary key has exactly
   one entry, possibly empty, for every set of layers that the map can produce;
   a key has one kind only; no key both repeats and long-presses; and the usages
   of reserved keys are not in the map. The last check covers only the default
   reserved keys; a reserved key given by a device description or a start
   argument that has an entry in the chosen map is caught first by the reserved
   key table, so its entry is never reached.
7. **Settings.** The server is the authority for input settings. In the first
   release the parameters and maps are given when the server is built, and never
   change at run time or persist. Changes of the layer state are not reported to
   the shell.

An entry is looked up for exactly the current set of layers, never falling back
to fewer layers, so the check of rule 6 can enumerate every cell.

#### Layer keys and layer state

1. There are three layer keys: Shift and Alpha, the calculator's shift or 2nd
   and alpha keys, and Fn. Each is off, held, latched or locked, and the current
   set of layers is the layer keys that are not off.
2. **Shift and Alpha latch and lock.** Pressed while off, one becomes latched.
   While it is latched, pressing an ordinary key resolves that key with a set of
   layers that includes it and then turns it off, and pressing it again locks
   it. Pressed while locked, it turns off. Releasing a layer key changes
   nothing.
3. **Fn is held.** Pressing Fn makes it held and releasing it turns it off;
   every ordinary key pressed meanwhile is resolved with Fn, and ordinary keys
   never clear it. Fn's press and release do not change Shift and Alpha, and a
   latched Shift or Alpha is consumed by the next ordinary key while Fn is held.
4. **Focus changes** clear latched layers, keep locked ones, and leave held ones
   as the physical keys are.
5. **An instance's epoch change or removal** releases the layer keys held on it,
   so Fn turns off; latched and locked layers stay. A restart of the server
   resets the layer state.
6. The engine has these two actions only, latch and lock for Shift and Alpha and
   hold for Fn; latch only, lock only and sticky keys are added by a design
   change.
7. The first release's host key map has no layer keys, so key maps in tests
   check the layer states.

The high 8 bits of `ModSet` carry the layer state:

1. Bits 8 and 9 are Shift, bits 10 and 11 Alpha and bits 12 and 13 Fn, each pair
   0 for off, 1 held, 2 latched and 3 locked. Bits 14 and 15 are reserved and
   always 0 in v0. Shift and Alpha take only 0, 2 and 3, and Fn only 0 and 1.
2. The low 8 bits follow the [event record](#delivered-key-event): bit `i` means
   that usage `0x07:0xE0 + i` is pressed on the seat, on any instance. The press
   of a PC modifier has its own bit set, and its release no longer has it.
3. `mods` is the seat's state when the event is delivered, after the record or
   the timer that produced it has been handled. A latched layer that a press
   consumes is therefore already 0 in that press's `mods`; a repeat or a long
   press takes the state when it is produced, and a synthetic release when it is
   synthesized.
4. Three layer keys of two bits each leave 2 bits free; more layer keys would
   widen `ModSet` by a change of the event record.

#### Repeat and long press

1. **Data.** Each ordinary key has one kind of timing: no repeat, repeating or
   long press. Layer keys, PC modifiers and reserved keys never repeat or
   long-press.
2. **Parameters,** for the seat, with provisional names:
   `RepeatParams { delay: u64, interval: u64 }` and
   `LongPressParams { threshold: u64 }`, in nanoseconds and each above 0, in
   `InputSettings { repeat: Option<RepeatParams>, long_press: LongPressParams }`,
   where a `repeat` of `None` turns repeat off. An interval rather than a rate
   keeps every planned time a whole number of nanoseconds without division or
   rounding; a settings screen can show it as a rate.
3. **Repeat.** For a repeating key pressed at $t_0$, repeat $k \ge 1$ is planned
   at $t_0 + \mathit{delay} + (k - 1) \cdot \mathit{interval}$, and its `time`
   is the planned time. Only the repeating key pressed last repeats: pressing
   another ordinary key stops the earlier key's repeats, and so do its release,
   a focus change, its instance's epoch change or removal, and a
   resynchronization after a loss that shows it released. If the server is late,
   with several planned times already past at the start of a round, it delivers
   one repeat with the last planned time that has passed, drops the others and
   counts them, so it never sends a burst of repeats after a load. Repeats are
   ordinary events and are dropped during an overflow.
4. **Long press.** A long-press key held until $t_0 + \mathit{threshold}$, that
   instant included, gives one `LongPress` with that planned time. Released
   earlier, it gives only its press and release; released later, its release
   too. A focus change cancels it. Only time decides, not the order of handling:
   when the server reads a release, a long press planned no later than the
   release's time and not yet delivered is delivered first, and likewise one
   repeat by rule 3. A release exactly at the threshold therefore gives a
   `LongPress`, and one a nanosecond earlier gives none.
5. **Timing.** The engine gives its nearest planned time, which is one of the
   deadlines of the server's `wait`, and the timing runs at the priority of
   input.
6. **Host defaults** of the host key map and the headless backend, which tests
   can override: a repeat delay of 500 ms, an interval of 33 ms, about 30
   repeats a second, and a long-press threshold of 600 ms. They are examples,
   not measurements; the device's defaults are set after measuring on the
   device.
7. **Host repeats.** The nested backend drops the repeats of the host's window
   library and uses only the server's.

#### Host key map

The host key map, provisionally `HOST_US`, is a PC keyboard with the United
States ANSI layout, on the keyboard page `0x07`. It has no layer keys, so its
set of layers is always empty.

| Host keys | Usages | Key meaning | Timing |
| --- | --- | --- | --- |
| Letters a to z | `0x04` to `0x1D` | `Char`: lower case at the first level, upper case at the second | Repeating |
| Digits 1 to 0 | `0x1E` to `0x27` | `Char`: the digit at the first level, the symbol of the same key of the United States layout at the second | Repeating |
| Space | `0x2C` | `Char(' ')` | Repeating |
| Punctuation of the main block | `0x2D` to `0x31`, `0x33` to `0x38` | `Char`, both levels as in the United States layout | Repeating |
| Keypad `/`, `*`, `-`, `+`, digits and decimal point | `0x54` to `0x57`, `0x59` to `0x63` | `Char`, whatever Num Lock says | Repeating |
| Left and right arrows | `0x50`, `0x4F` | `Named(Left)`, `Named(Right)` | Repeating |
| Up and down arrows | `0x52`, `0x51` | `Named(Up)` (10), `Named(Down)` (11) | Repeating |
| Page Up and Page Down | `0x4B`, `0x4E` | `Named(PageUp)` (12), `Named(PageDown)` (13) | Repeating |
| Backspace | `0x2A` | `Named(Delete)` | Repeating |
| Return and keypad Enter | `0x28`, `0x58` | `Named(Execute)` | No repeat |
| Escape | `0x29` | `Named(Cancel)` | No repeat |
| Left and right Ctrl, Shift, Alt and GUI | `0xE0` to `0xE7` | PC modifiers: `Named(ModCtrl)`, `Named(ModShift)`, `Named(ModAlt)`, `Named(ModGui)`, the same for left and right | No repeat |

- In 0.1, other keys such as Tab, the up and down arrows, Page Up, Page Down,
  forward delete, the function keys and the lock keys have no entries and are
  not delivered. Release 0.2 compatibly adds the four repeating scroll
  and navigation entries above (`Up = 10`, `Down = 11`, `PageUp = 12`,
  `PageDown = 13`) to `HOST_US`, delivering them only to `Keyboard` v2+ objects
  (and degrading them for `Keyboard` v1 peers). The stop key's short-press
  judgement, the `LayerKey`/`ModSet` layer engine and the long-press
  pass-through to krepi remain unchanged; the trusted check key routes through
  `kosmo-focus`'s reserved-key path directly to `kosmo-indicator` rather than
  entering the key map.
- Escape gives `Cancel`, the application's cancel key, which the framework binds
  to `CancelJob`; Escape is not a reserved key and has nothing to do with the
  stop key.
- The reserved stop key on a host is F12, usage `0x07:0x45`, by default, and a
  start argument can change it. It is not in the host key map; if it is changed
  to a key that has an entry, the entry is never reached.
- The map uses the five `NamedKey` entries of the framework's [commands and key
  bindings](#commands-and-key-bindings) and adds the four PC modifier entries,
  numbered when they are written into `kosmo-types`, only growing. The
  framework's minimal key map has no bindings for the four, so they match no
  command; names start with `Mod` to keep them apart from later entries of
  calculator layer keys. Other entries are proposed by the same rules when a key
  map needs them.
- The keys that repeat agree with the commands that repeat: `Left`, `Right`,
  `Delete` and characters repeat, `Execute` and `Cancel` do not, so behavior
  does not depend on the framework ignoring repeats.
- The nested backend maps host key codes to usages by physical position, not by
  the character that the host's layout gives. A host keyboard with another
  layout therefore types the characters of the United States layout; this is a
  limit of the first release.

#### Stop key

A short press of the reserved stop key goes through the display server and
cancels the jobs of the foreground session; its long press belongs to krepi's
input driver and reaches krepi's supervisor even when the display server does
not respond.

1. **When a short press is judged.** As soon as the server reads a `Press`
   record of the reserved stop key, which the reserved key table recognizes
   before the key maps, it judges one short press and, at that same step at
   priority 0, sends a stop request for the foreground session through the
   [stop-request port](#stop-request-port). The judgement ignores how long the
   key is held: the server's part needs no long-press duration, reads no clock
   and sets no timer.
2. **No duplicates from the server.**
   - One press gives at most one request; reserved keys neither repeat nor
     long-press.
   - A `Release` record sends nothing and withdraws nothing.
   - During a long press, and after krepi's driver has recognized one, the
     server's part does nothing. Whether the driver still sends this key's
     presses and releases afterwards is krepi's decision: a release is ignored
     as above, and a further `Press` without a release in between is a new press
     and sends a request by rule 1.
   - After a loss, a state query that shows the stop key pressed without a
     `Press` that the server read sends no request.
   - Two short presses in a row send two requests; the server's part does not
     merge them.
   - With no foreground session, no request is sent and the press is only
     counted; whether the shell then gets feedback, and through which message of
     the shell extension, is defined with the extension.
3. **The receiver merges the two paths.** When a short-press request and the
   emergency path of a long press both arrive, the receiver publishes one final
   state: on the device krepi's supervisor, which both paths reach and which
   kosmo asks to merge concurrent stops of one session, to treat an emergency
   stop as a superset of cancelling and to publish one final state for each job;
   on a host the stand-in's cancelling of a session, which is idempotent.
4. **What krepi's input driver does.** It passes the reserved key's `Press` on
   at once and never holds it back to judge a long press; otherwise rule 1 could
   not react at once.
5. **Feedback.** The first release had no trusted presentation; the server
   forwarded stop-request reports to the shell through the shell extension,
   which showed them. In 0.2, while the shell is healthy, stop-request reports
   still go to the shell through the shell extension; when the shell becomes
   unresponsive, tier A [trusted presentation](#trusted-presentation) draws
   `DegradedStop` inside the reserved area while Priority-0 `StopPort` cancels
   the foreground application directly. Drawing dedicated immediate stop-key
   feedback in trusted presentation at the exact step that sends the request on
   a healthy shell remains planned.

A long press therefore first sends one short-press cancel, which the receiver
merges with the emergency path.

### Host form

On a host, kosmo runs the display server with two backends, simulates the
device's display, and connects clients and servers in separate processes through
a host transport.

#### Host backends and device model

1. **One root port.** The headless backend `kosmo-server-headless` and the
   nested backend `kosmo-server-host` each implement the [root
   port](#port-structure) and the display, input, session transport and
   stop-request ports it gives. `kosmo-server`, `kosmo-compositor` and the six
   pure cores are the same code with both backends, which differ only in the
   ports, so nested runs and headless tests never diverge.
2. **The host's device model.** Both backends simulate a display device service
   with the settled shape of krepi's:
   - **Instance and outputs.** One simulated display engine is one instance.
     Each window of the nested backend is one of its outputs, up to
     `MAX_OUTPUTS`, but the first release's server uses one, because `Welcome`
     has the size of one output; one output is the default.
   - **Mode.** The start configuration gives each output's current mode, its
     width, height and refresh rate in millihertz, by default 60,000 mHz.
   - **Format.** The scan-out format is one of the four pixel formats:
     `Xrgb8888` by default, or `Rgb565` to simulate a product screen.
   - **Transforms.** The configuration gives the transforms that scan-out can
     do, by default the identity only, so every other orientation is rotated in
     software.
   - **One plane** per output.
   - **Timing.** The backend generates `Vblank` and `Completed` with a timer at
     the mode's refresh rate on its own clock, as the device service does on
     QEMU, never from the host's vertical sync.
   - **Capabilities.** The nested backend reports every capability, and a panel
     turned off shows a black window. The headless backend's capabilities,
     subset profile and handover configuration follow the [minimal frame-buffer
     subset](#minimal-frame-buffer-subset) and the [holder
     handover](#holder-handover).
   - Bandwidth and tearing-effect timing are not simulated.
3. **Host input.** The nested backend has one input instance of class
   `Keyboard`, the host's keyboard, whose description gives the host key map as
   its layout hint and registers the reserved stop key from the server's
   configuration, F12 by default. The headless backend's instances are given by
   the test when it is built.
4. **Where things are checked.** The rules of the server and the clients are
   checked on the headless backend. The nested backend's own rules are checked
   on hosted CI only through the stand-in of the [host window
   interface](#host-window-interface), with one more case when a virtual display
   is available. Runs in a host window on macOS are only local checks.

#### Server-side script runner

Scripts run through both the headless framework and the headless display server,
as [headless backend and scripts](#headless-backend-and-scripts) describe, have
a runner on each side:

1. **Split.** Only the framework's runner in `kosmo-testkit` parses the text of
   a script; the server's side never reads script text, since `display/` depends
   on no other workspace. The server's runner is the driver interface of the
   headless backend, with exactly four commands:
   - inject one device record;
   - advance the virtual clock to `t`;
   - run until idle, which is one step;
   - give one output's pixel digest, the SHA-256 of the buffer description and
     the raw bytes, as the [determinism rules](#determinism-rules) state,
     computed with an exactly pinned package and never written by hand.

   Tests of the server alone call these commands in process; tests across
   processes send them through a control connection, as [stepping two
   processes](#stepping-two-processes) describes.
2. **Key lines.** The framework's side projects key lines into device records as
   the [event record](#time-decoding-and-scripts) states, with the lines of one
   time forming a packet that ends with `PacketEnd`, and injects them one by
   one. These scripts hold only presses and releases.
3. **Time lines.** For a time line `t`, the server's side advances the headless
   backend's virtual clock to `t`, which only increases, handling the timers
   that fall due on the way, such as repeat, long press and frame deadlines, in
   time order. The client's side advances its injected clock to the same number.
   The two are separate clock domains: the same number only makes scripts easy
   to write, and release plans never use times.
4. **Checkpoint lines.** First both sides run to a common idle. Then the
   server's side takes the pixel digest of each output, and the client's side
   writes its three records. The server is idle when priorities 0 to 3 have no
   work, no timer is due at the current virtual time and no device commit is
   pending, that is, every `Completed` of the headless backend at the current
   virtual time has been delivered. For this, scripts run on both sides use a
   device model in which `Completed` comes at the same virtual time as its
   commit, as the framework's headless backend gives a presented buffer back
   with `Released` at the next wait that returns it, without its clock
   moving. The model timed by the refresh rate is for tests of the frame
   budget and dropped frames, and for nested runs.
5. Neither the server's runner nor the step mode of the headless server program
   sleeps or reads the wall clock; they use only the virtual clock.

#### Host window interface

The nested backend uses host windows only through one interface, so that it can
be checked on hosted CI without opening windows.

1. **The interface.** The trait, provisionally `HostWindow`, is internal to
   `kosmo-server-host` and not exported.

   | Method (sketch) | What it does |
   | --- | --- |
   | `open(spec) -> Result<WindowId, HostWindowError>` | Opens a window; `spec` has the width and height in device pixels, a whole scale factor and a title, which says that the window is a preview and does not show the behavior of the device |
   | `present(id, frame) -> Result<(), HostWindowError>` | Shows a frame: pixels of the device's resolution in the host format `Xrgb8888`, with rows, size, stride and update regions; scaling happens below the interface |
   | `take_events(out) -> usize` | Takes host events without blocking |
   | `close(id)` | Closes a window |

   `HostEvent`, `#[non_exhaustive]`, has four kinds:
   `Key { usage, down, host_repeat }`, where `usage` is a HID usage of the
   keyboard page `0x07`; `FocusLost { id }` and `FocusGained { id }`; and
   `CloseRequested { id }`. Pointer events are dropped below the interface. The
   interface is single-threaded; the parts across threads are inside its
   implementation.
2. **Below the interface,** an adapter of the window library is the only place
   with the library's types. It maps the library's physical key codes to HID
   usages through a data table and drops keys without a mapping; its unit tests
   build key code values directly, never library events. It scales by whole
   factors with the nearest neighbor, never interpolating, into the library's
   buffer. It sizes windows in the host's physical pixels, and the host's scale
   factor never enters kosmo's coordinates.
3. **Above the interface,** the core of the nested backend is checked on hosted
   CI through the stand-in:
   - **Normalization of host keys.** It keeps the pressed state of each usage. A
     press of a key already pressed, host repeats included, and a release of a
     key not pressed are dropped. Every remaining event becomes one device
     record followed by `PacketEnd`, with the backend's clock at normalization
     as its time, which in nested runs is the real monotonic clock.
   - **Focus lost.** It puts `Dropped` and `PacketEnd` into the input instance's
     queue and empties its pressed state. The server then queries the state,
     which is empty, and synthesizes the releases of the keys that it still
     believes pressed, so synthetic releases come only from the server.
   - The device model of the host, with its timer, commits and completions.
   - **Format.** It converts scan-out buffers to the host's `Xrgb8888` with the
     shared conversion function, the same as compositing; pixel digests are
     taken from the scan-out buffer before conversion.
4. **The stand-in** of `HostWindow` has no threads and no window library: it
   records the frames it gets, whose digests tests can take, and tests inject
   `HostEvent` values. The nested backend passes the server's conformance suite
   with it.
5. **Closing.** `CloseRequested` stops the nested server program, and its
   clients get `Disconnected`.

#### Main thread and window library

macOS requires its window system to run on the main thread, and the server's
event loop is single-threaded. The nested server program therefore gives the
main thread to the window library:

1. **Startup.** The nested server program first starts the server thread, on
   which the server's event loop runs and which is the only thread that runs
   server modules, and then hands the main thread to the window library's event
   loop, winit's `run_app`.
2. **The window thread does window work only.** It opens and closes windows,
   shows frames, turns host events into `HostEvent` values in a bounded queue
   and wakes the server's wait. It never reads or writes the server's state.
3. **Handing over.** From the server to the window thread, `present` copies a
   frame into a buffer that the window side holds, at most one waiting frame per
   window, and wakes the window library's event loop through winit's
   `EventLoopProxy::send_event`. From the window thread to the server, a
   `HostEvent` goes into the bounded queue, and the wake-up handle of the [host
   transport](#host-transport) makes the root port's `wait` return `Ready`. The
   server thus still blocks only in that `wait`, which covers the host's sockets
   and the window events at once; the real `HostWindow` is this handle on the
   server thread's side.
4. **Stopping.** On `CloseRequested` the window thread tells the server through
   the same queue. The server ends its loop and closes every session, whose
   clients get `Disconnected`, and once its thread has ended the main thread
   ends the window library's loop.
5. The window thread is part of a port's implementation, as a device service's
   separate process is on the device. It runs no server modules, so the server
   remains a single-threaded event loop.

The window library is winit with softbuffer:

1. **Dependencies.** `kosmo-server-host` has exactly two direct external
   dependencies: `winit` `=0.30.13` without default features, with the features
   `rwh_06` and `x11`, and `softbuffer` `=0.4.8` without default features, with
   the features `x11` and `x11-dlopen`. macOS needs no features.
2. **Closure.** When chosen, the closure of these two for the two target
   platforms was 74 packages, seven of whose names appear in more than one
   version; the deps step counts it again when the crate is added. The allowlist
   of `display/` holds it.
3. **Exceptions.** The allowlist of `display/` has seven exceptions for it, each
   with its reason:

   | Package | Exception | Reason |
   | --- | --- | --- |
   | objc-sys 0.3.5 | `links` | Links the Objective-C runtime that macOS has, which every binding of its window system needs, only on macOS; compiles no C and downloads nothing |
   | x11-dl 2.21.0 | Native code through pkg-config | Only reads the library directory with pkg-config and links libdl on Linux; the X11 libraries are loaded at run time with `dlopen`, so no X11 development packages are needed to build |
   | tiny-xlib 0.2.5 | Native code through pkg-config | The same, with its `dlopen` feature |
   | bitflags 1.3.2 | License | States `MIT/Apache-2.0`, read as `MIT OR Apache-2.0`; only on macOS |
   | foreign-types 0.5.0 | License | The same |
   | foreign-types-macros 0.2.4 | License | The same |
   | foreign-types-shared 0.3.1 | License | The same |

   The other ten packages of the closure with build scripts only probe the
   compiler's version or emit configuration flags; they compile no C or C++ and
   download nothing at build time.
4. **Linux.** Building needs no X11 development packages and links only libdl.
   At run time, winit and softbuffer load libX11.so.6, libXcursor.so.1,
   libX11-xcb.so.1, libXi.so.6, libxkbcommon.so.0, libxkbcommon-x11.so.0 and
   libxcb.so.1 with `dlopen`. On hosted Ubuntu runners these libraries and Xvfb
   are installed as packages.
5. **macOS.** The nested backend builds on macOS; windows there are checked
   locally.
6. **Wayland.** On Linux only X11 is enabled, and on Wayland desktops the nested
   backend runs through XWayland. Native Wayland would add the features
   `wayland` and `wayland-dlopen`, 26 more packages, two more native-code
   exceptions and three more license exceptions, and is a separate decision.
7. **Versions.** These versions and features are fixed. An upgrade, for a new
   winit release with its changed interface, a security advisory or a build that
   fails with a new toolchain, follows the allowlist rules, and one that needs
   an exception beyond this table is a design change.

Only `kosmo-server-host` in `display/` allows `winit` and `softbuffer`; no other
crate depends on them directly, and the closures of `framework/` and `desktop/`
never contain them. No crate depends on `kosmo-server-host`, a program and
backend in layer D3, so the window library enters `display/`'s lock file and
allowlist only through it. The layout step's negative case for this rule uses
these two package names.

#### Host transport

On a host, a client and a server in separate processes connect through local
sockets, and buffers travel as shared memory whose descriptors are passed over
the socket, as a capability is granted on krepi. Sealing a buffer is still the
copy that [buffer sealing](#buffer-sealing-and-private-copies) describes; this
is how the host carries it out.

| Item | Linux | macOS |
| --- | --- | --- |
| Connection | `AF_UNIX`, `SOCK_STREAM` | The same; `SOCK_SEQPACKET` is not available |
| Frame boundaries | Each transport message is a header of fixed size, with kind, length and counts, followed by one protocol frame; messages are split by length, at most `MAX_FRAME_V2 = 8_192` bytes, whatever the version of the session | The same |
| Creating a memory object, `create_memory(len)` | `memfd_create` with `MFD_CLOEXEC` and `MFD_ALLOW_SEALING`, `ftruncate(len)`, then the seals `F_SEAL_SHRINK`, `F_SEAL_GROW` and `F_SEAL_SEAL` | `shm_open` with `O_CREAT`, `O_EXCL` and `O_RDWR`, mode `0600`, under a short unique name that `shm_unlink` removes at once, then `ftruncate(len)` once |
| Writing pixels, `memory_mut` | `mmap` once with `PROT_READ`, `PROT_WRITE` and `MAP_SHARED` | The same |
| Passing it with `CreateBuffer` | The descriptor travels as `SCM_RIGHTS` with that call's message, exactly one per call | The same |
| The server's checks | `F_GET_SEALS` must include `F_SEAL_SHRINK`, which only a memfd can have, so ordinary files are excluded too; `fstat`'s size is at least `stride × height`; otherwise `InvalidArgument` | The descriptor must be a POSIX shared memory object, and `fstat`'s size at least `stride × height`; otherwise `InvalidArgument`. A size check alone would let a client pass an ordinary file and shrink it, so that the server gets a signal when it reads the mapping |
| The server's mapping | `mmap` once with `PROT_READ` and `MAP_SHARED`, then the descriptor is closed; `drop_memory` unmaps | The same; the mapping stays readable after the client closes its descriptor |
| Copying, `copy_rows` | Reads the read-only mapping word by word into the server's private bytes, after checking that the rectangle and stride lie inside the object, and returns `CopyFault` otherwise; an object that passed the checks cannot shrink, so reading never gets a signal | The same, as far as observed; see below |
| The server's wait | One `poll(2)` over every descriptor of the process, the listening socket, the sessions, the wake-up handle and the control connection, with its timeout from the deadline. Sockets never block; bytes that cannot be written wait in the connection's outgoing queue until it can take them, so writing never blocks the server | The same |
| The client's wait | It has one connection: the standard library's `UnixStream` with a read timeout from the deadline | The same |
| A closed peer | Sending with `MSG_NOSIGNAL` gives `EPIPE` | The socket has `SO_NOSIGPIPE`, and sending gives `EPIPE` |

On macOS, telling a shared memory object from an ordinary file relies on `fstat`
reporting no file type for it, which is an observation on current systems rather
than a documented guarantee; and that the object's size cannot change has been
observed while the client still maps it, but not after the client unmaps it. If
a client could shrink it after unmapping it, a local client could make the
server get a signal while copying and end. The host transport is for development
hosts and is not the device's security boundary.

1. **The server end** is in `kosmo-server-headless` and uses `rustix` `=1.1.6`
   without default features, with the features `std`, `net`, `mm`, `fs` and
   `event`. rustix gives safe interfaces for receiving descriptors, reading
   seals and `poll`; only mapping needs unsafe code. The server end isolates
   its unsafe code across two dedicated modules
   (`display/server-headless/src/host_mmap.rs` for read-only mapping and
   `display/server-headless/src/host_copy.rs` for reading mapped memory in
   `copy_rows`, each carrying `#![allow(unsafe_code, reason = "...")]`), with
   `#![deny(unsafe_code)]` on the library root and `#![forbid(unsafe_code)]`
   on the binary root (`src/main.rs`). Its closure (`rustix`, `linux-raw-sys`,
   `bitflags`, `libc`, `errno`) needs no allowlist exceptions and lies within
   the window library's closure.
2. **The client end** is in `kosmo-client`, written directly over the system
   calls. `kosmo-client` has no external dependency, and the framework's
   backends are core libraries without unsafe code, so the client end can use
   neither rustix nor libc, nor live in `kosmo-backend-display`.
   - Connecting, reading, writing and waiting with a timeout use the standard
     library's `UnixStream`, and error codes come from
     `std::io::Error::last_os_error()`.
   - `extern "C"` declarations give the calls that the standard library lacks:
     `sendmsg`, `recvmsg`, `poll`, `ftruncate`, `mmap`, `munmap` and `fcntl`
     on both systems, plus `memfd_create` on Linux and `setsockopt`,
     `shm_open`, `shm_unlink` and `getpid` on macOS.
   - `msghdr`, `cmsghdr` and the alignment of control messages differ between
     the two systems, so each has its own `repr(C)` layout, checked against the
     system headers by compile-time assertions of sizes and field offsets. Only
     local runs check the macOS layout.
   - These declarations, calls and the access to mappings are isolated in one
     module (`framework/client/src/host_sys.rs`), compiled only on Linux and
     macOS and enforced by the layout step's `unsafe_code` allowlist; the
     trait, the in-process implementation and the other modules of
     `kosmo-client` have no unsafe code. The allowlist of `framework/` does
     not grow.
   - kosmo otherwise takes such general functions from exactly pinned packages;
     this is the one exception, because export crates have no direct
     external dependency.
3. **A memory object is passed once.** The client keeps its descriptor and
   mapping, and the server refers to the object by its handle in the session;
   later commits are ordinary queued frames without descriptors. When a session
   ends, the server unmaps all its objects.
4. **Counts travel with frames.**
   - The header of each message from client to server carries the number of
     events that the client has taken, `events_taken`, so the server sees each
     taking when it reads a later request.
   - The header of each message from server to client carries the number of
     request frames that the server has taken, from which the client computes
     `QueueFull` with `C_R`.
   - When the server has taken requests in a round and has nothing else to send,
     it sends a message with only the counts, at most one per round. Counts are
     totals, so at most one such message waits in the outgoing queue, and a
     newer one replaces it.
   - The client does the same: when it has taken events and has nothing else to
     send, it sends a message with only the counts before it blocks in `wait`.
     Otherwise a client that only reads events would make the server believe
     that the event queue is full, and the server would never see its `Overflow`
     taken.
   - Each session has one reply slot.
   - Both directions are bounded: a connection's outgoing queue in the server
     holds at most `C_E + R` events, one reply and one count message, so a
     client that stops reading does not grow the server's memory; more than
     `C_R` unprocessed request frames from a client mean that it ignored
     `QueueFull`, a protocol violation.
5. **Deadlines.** The client end turns the deadlines of `call` and `wait` into a
   socket read timeout, and the server end turns the deadline of the root port's
   `wait` into the timeout of `poll`. A timeout is the deadline minus the
   injected clock's reading. In nested and production runs the program's entry
   injects the real monotonic clock that it builds; `kosmo-client` never builds
   one. In step mode the deadlines are virtual.
6. **Wake-up handle.** The server end gives a handle that another thread can
   call, the writing end of a local socket pair, through which the nested
   backend's window thread wakes the root port's `wait`.

#### Host programs

Placement:

- The server end of the host transport, the headless server program and its step
  mode are in `kosmo-server-headless`, in layer D3. `kosmo-server-host` uses its
  server end through a same-layer dependency listed in the layout table.
  `kosmo-server` has no host transport.
- The client end is in `kosmo-client`, in layer F0 and exported, compiled only
  on Linux and macOS and without external dependencies, as are the in-process
  implementation and the conformance suite, which only tests use; the trait
  compiles everywhere.
- `kosmo-backend-display` remains a core library with `#![forbid(unsafe_code)]`,
  generic over the transport and without the host transport.
- The program `kosmo` builds the client end of the host transport with a
  constructor of `kosmo-client`, which `desktop/` may use directly, injects the
  real clock that it builds, and hands it to the display server backend that it
  gets through `kosmo-sdk`; how `kosmo-sdk` re-exports the backend's constructor
  is decided with it.
- `kosmo-client`, `kosmo-server-headless` and `kosmo-server-host` are boundary
  crates, registered as [platform boundary](#platform-boundary) states, with
  these categories: `kosmo-client` for `local-sockets` and `shared-memory`;
  `kosmo-server-headless` for `local-sockets`, `shared-memory`, `arguments`
  and `exit-code`; `kosmo-server-host` for `window-library`, `threads`,
  `real-clock`, `arguments`, `environment`, `exit-code` and `child-processes`.
  The program `kosmo` adds no category: it takes the rendezvous path only as
  an argument, and its real clock is already registered.

Rendezvous and identity:

- A server listens on the path that a start argument gives. Without one, the
  nested server uses a default path in the user's runtime directory,
  `$XDG_RUNTIME_DIR` on Linux and `$TMPDIR` on macOS, and removes it when it
  exits.
- A second path, the first with `.shell` appended, is only for the shell.
- Clients get the path as an argument, never from an environment variable. Tests
  use a unique path in a temporary directory for each case.
- Peer identities, `PeerId`, are assigned in the order of acceptance. A session
  that connects through the `.shell` path is set up with the shell's identity,
  any other with an application's; this is the simulated authenticated identity
  of a host. A host does not check the credentials of the peer process.

Program entries:

- Both server programs take the path to listen on, the configuration of the
  simulated outputs and the server's epoch.
- The headless server program has only its step mode in the first release; a
  test driver starts it, and it starts no clients.
- The nested server program may take a client command after `--`: it starts that
  command with `--display <path>`, a provisional name, appended, and does not
  wait for it when the server ends.
- The calculator subcommand of `kosmo`, given `--display <path>`, connects to
  that server through the host transport, and without it runs through the
  headless framework. The path is an argument rather than an environment
  variable because `kosmo` is registered for arguments but not for the
  environment.
- The commands that run `kosmo-client`, `kosmo-server-headless`,
  `kosmo-server-host`, and `kosmo-backend-display` are given in
  [display client and host transport](features/display/client.md),
  [nested host display backend](features/display/host-backend.md), and
  [display server backend](features/framework/display-backend.md).

#### Stepping two processes

Scripts run through the headless server with a client in another process give
byte-identical results only if both processes advance under the test's control:

1. **Step mode.** Started in step mode, the headless server program reads no
   wall clock, only its virtual clock, and advances only on the driver's
   commands, the four commands of the [server-side script
   runner](#server-side-script-runner), which come through a control connection
   whose path is given at start. While it waits for a command, it still reads
   the bytes that have arrived on each connection into that connection's receive
   buffer without handling them, so a client never blocks on a full socket
   buffer; what it reads is bounded by the counts of the host transport. A step
   that runs until idle works like this:
   - The command carries the number of transport messages that the client has
     sent on each session, and the server first reads until all of them have
     arrived, without relying on when the kernel delivers them.
   - It then runs rounds of the [execution model](#execution-model) until idle.
   - It replies with the numbers of request frames it took and events it sent in
     the step.
2. **The client end's step hook.** In test builds, the client end of the host
   transport can take a step hook, an inherent method of that implementation and
   not part of `ClientTransport`. With a hook, `call` sends its call, asks the
   driver through the hook to let the server take a step, and then takes the
   reply; `wait` never blocks; and deadlines are virtual.
3. **Checkpoints.** The driver alternates between letting the server take a step
   and running the client's side until idle, as the framework's single-round
   entry allows, until a round moves no frame in either direction: the server
   took no request frame and sent no event, and the client sent no message. It
   then takes the checkpoint's records. Both processes advance only under
   commands and the hook, and the server rotates over sessions in the order of
   their keys, so two runs are the same, also with two clients in one test
   process.
4. **The stop stand-in.** On a host, the stand-in of the stop-request port in
   `kosmo-server-headless` turns a `PeerId` and a scope into a cancel message of
   the transport, not a protocol frame, on that session's connection, and
   reports `Accepted` if the connection exists and `Rejected` otherwise. The
   client end hands the message to a handler that the program's entry registers,
   the program `kosmo` or a test driver, and the handler calls `cancel_session`
   on the job-layer thread. The handler, too, is an inherent method, not part of
   the trait. Nested runs and step mode use the same path.
5. **Formats.** The commands of the control connection and the kinds of
   transport messages, the count message and the cancel message, exist only on
   hosts and are not part of the protocol. Their encoding is fixed with the host
   transport and its feature document.

## Frontends of the first release

The first release has exactly two frontends: the line-mode terminal of
`kosmo` without arguments, and the framework's headless frontend, the script
runner with the headless backend. A host window appears only through the nested
display server. Frontends hold only input and output buffers; session state is
in the core libraries.

- The terminal is a library function that reads a `BufRead` and writes a
  `Write`; `main` binds only the standard streams, arguments and exit code.
- It reads whole lines with a byte limit per line. An over-long line gives an
  error, is not submitted and never gets a buffer beyond the limit.
- It enters each accepted line into the current line one character at a time
  through the insert operation, which inserts characters only and applies none
  of the rules for [typing in two dimensions](#typing-in-two-dimensions), then
  submits it through the job layer.
- After each submission it waits for the terminal state of every job of the
  group, takes the results and writes them, the exact one first, then reads the
  next line. It has at most one live group, so its output does not depend on
  when results arrive, and two runs on the same input write byte-identical
  output. The host stub fixes only the order in which jobs complete, not when a
  result arrives relative to the next input line; the wait fixes that.
- A result in two dimensions stands above its line, which does not change: the
  [character grid](#character-grid) of each of its parts, when that has more
  than one row and fits 80 columns and 40 rows. Parts of a long value are
  [left out](#what-a-long-formula-leaves-out), and what is wider is
  [broken into lines](#lines-of-a-long-formula). A value from which nothing can
  be left out, since the condition has taken the nodes, is drawn whole if it fits
  into that. A grid with one row is drawn only when the text of its part has more
  than 80 characters. ASCII is the default character set, and only an argument of
  the program chooses the other one: the width and the character set of the
  host's terminal are not known, and its environment is not read, so that the same
  input gives the same output everywhere.
- It produces no event records and uses neither the shared types crate nor the
  framework runtime. The `kosmo` package has no direct external dependency,
  uses neither `std::os` nor `libc`, and neither reads nor changes terminal
  attributes.
- A raw-mode terminal, if added later, is a separate adapter crate that
  produces delivered key events; these rules do not define it.
- The script runner of `kosmo-testkit` reads scripts of delivered key events
  and drives the headless backend, which receives only the events injected
  into it. Tests through it never sleep or read the wall clock; the backend
  has no threads, and only its driver, here the runner, advances its virtual
  clock, as [headless backend and scripts](#headless-backend-and-scripts)
  describes.

## Components

A component is a unit with its own role, contract and level.

| Level | Meaning |
| --- | --- |
| A0 | Tested: tests, with each run recorded with its environment; stated as tested, per environment |
| A1 | Contract: numbered requirements, a contract, contract tests with negative cases, and fuzz tests for untrusted input; pure state machines use bounded exhaustive enumeration instead of fuzz tests; stated as contract tested |
| A2 | Specification checked: an executable specification of the component and its properties is checked; stated as specification checked, never as verified. No component of the first release is at A2 |

- Every planned crate and `xtask/` appear in at least one row; crates with
  components of different roles (`kosmo-math-model`, `kosmo-math-kalyx`,
  `kosmo-scratchpad`, `kosmo-proto`, `kosmo-server` and `kosmo-client`, the last
  three also for the privileged shell extension) appear in several.
- Evidence is `planned` until the component is delivered; the delivering
  change replaces it with a link to the feature document and the location of
  the tests. A tool without a feature document, such as `xtask/`, links
  instead to the sections of `CONTRIBUTING.md` that describe it, with the
  location of its tests. Whether a component exists is read from this column,
  not from the existence of its crate. When a delivered component still
  lacks part of the evidence that its level asks for, the column names that
  part as `planned` after the location of the tests.
- Release tag notes copy each component's level from this table; a component
  not yet delivered at that tag is listed as not complete, without a level,
  and a delivered component with a part of its evidence still `planned` is
  listed as not complete at its level until that part is delivered.
- Crate names are provisional.

| Component | Crates | Role | Level | Evidence |
| --- | --- | --- | --- | --- |
| Workspace base, layout and supply-chain checks | `xtask/` | Tool | A0 | [Building and checking](../CONTRIBUTING.md#building-and-checking) for the steps of `cargo xtask check`, the table of [`std` on the device](#standard-library-on-the-device) in `xtask/std-paths.toml`, and [dependencies](../CONTRIBUTING.md#dependencies) for their rules and the weekly security advisory job; tests in `xtask/src/` |
| Line-mode terminal frontend (lines, and formulas in two dimensions above them) | `kosmo` | Frontend | A0 | [Line-mode terminal](features/desktop/line-mode-terminal.md); tests in `desktop/kosmo/src/` and `desktop/kosmo/tests/` |
| One-line editing structure | `kosmo-math-model` | Data-structure core | A1 | [One-line editing](features/math/one-line-editing.md); tests in `framework/math-model/src/` and `framework/math-model/tests/` |
| Two-dimensional editing (templates, typing, taking apart, selection, linear text) | `kosmo-math-model` | Data-structure core | A1 | [Two-dimensional editing](features/math/two-dimensional-editing.md); tests in `framework/math-model/src/buffer/`, `framework/math-model/src/linear_text/` and `framework/math-model/tests/templates.rs`, and for undo in `framework/ui/tests/template_undo.rs` |
| Operation tree (the one parser of formulas: tokens, holes, completeness, ranges) | `kosmo-math-model` | Data-structure core | A1 | [Reading a line](features/math/one-line-editing.md#reading-a-line) and [the operation tree](features/math/one-line-editing.md#the-operation-tree); tests in `framework/math-model/src/parse/tests.rs`, `framework/math-model/src/tree/tests.rs`, `framework/math-model/tests/operation_trees.rs` and `framework/math-model/tests/bounded_lines.rs`, and against kalyx in `framework/math-kalyx/tests/typed_lines.rs` |
| Exact display | `kosmo-math-model`, `kosmo-math-kalyx` | Presentation | A0 | [What a result shows](features/math/formula-conversion.md#what-a-result-shows) and [the result view](features/framework/controls.md#the-result-view); tests in `framework/math-model/src/display/` and, for the display items read from kalyx's output lines, `framework/math-kalyx/src/output/` and `tests/output_lines.rs`, `tests/displayed_values.rs`, `tests/displayed_states.rs`, `tests/displayed_errors.rs`, `tests/stale_results.rs` and `tests/bounded_display.rs` in `framework/math-kalyx/` |
| Presentation tree (node kinds, origins, linear text, the trees of editing structures, of lines of text and of results, the parts that a reader goes through, the character grid) | `kosmo-math-model` | Presentation | A1 | [Presentation tree](features/math/presentation-tree.md) and its [rules](#presentation-tree), those of the [character grid](#character-grid) among them; tests in `framework/math-model/src/presentation/`, `framework/math-model/tests/presentation_tree.rs` and `framework/math-model/tests/character_grids.rs`, with bounded exhaustive enumerations of small formulas, whose linear text reads back, whose origins cover the line and whose grids all differ; for the values that kalyx computes, with their conditions and assumptions, `framework/math-kalyx/tests/presented_results.rs` |
| Exact numbers as decimals and in scientific and engineering notation | `kosmo-math-model` | Presentation | A0 | [Numbers in another notation](features/math/presentation-tree.md#numbers-in-another-notation) and their [rules](#a-number-in-another-notation); tests in `framework/math-model/src/number_format/tests.rs`, `framework/math-model/src/presentation/number/tests.rs` and `framework/math-model/tests/number_format.rs`, which compares every fraction up to 1 with a denominator up to 200 with a long division of its own |
| Formula conversion (linear text, range mapping, read-back) | `kosmo-math-kalyx` | Cross-project format | A1 | [Formula conversion](features/math/formula-conversion.md); tests in `framework/math-kalyx/src/` and `framework/math-kalyx/tests/` |
| Job layer and protocol stub (kalyx and controllable backends) | `kosmo-jobs`, `kosmo-math-kalyx` | Cross-project protocol core | A1 | [Job layer](features/framework/job-layer.md); tests in `framework/jobs/src/`, `framework/jobs/tests/`, `framework/math-kalyx/src/runner/` and `framework/math-kalyx/tests/` |
| Math typesetting (presentation tree layout, stretched glyphs, layout queries) | `kosmo-math-layout` | Presentation | A0 | [Typesetting formulas](features/math/typesetting.md); tests in `framework/math-layout/src/tests/` and `framework/math-layout/tests/`, with goldens of 48 formulas in one line and 8 in a width and bounded exhaustive enumerations of small formulas for the queries and for laying out again; the metrics of the bundled font in `framework/math-controls/src/metrics.rs` |
| Scratchpad (line, versions, reuse, delivery) | `kosmo-scratchpad` | Composition | A0 | [Scratchpad](features/framework/scratchpad.md); tests in `framework/scratchpad/src/` and `framework/scratchpad/tests/` |
| Submission groups, back-computations and undo of the history | `kosmo-scratchpad` | Data-structure core | A1 | [Scratchpad](features/framework/scratchpad.md) and the [rules of the groups](#submission-groups); tests in `framework/scratchpad/src/group.rs`, `framework/scratchpad/src/scratchpad/tests.rs`, `framework/scratchpad/src/back/tests.rs`, `framework/scratchpad/tests/history.rs` and `framework/scratchpad/tests/undo.rs`, with bounded exhaustive enumerations against reference models in `framework/scratchpad/tests/group_orders.rs` and `framework/scratchpad/tests/history_undo.rs` |
| SDK facade (re-exports only, with the features `call-probes` and `test-hooks` for tests) | `kosmo-sdk` | Facade | A0 | [The SDK facade](features/desktop/line-mode-terminal.md#the-sdk-facade); the example of the crate documentation in `framework/sdk/src/lib.rs`, the layout and deps steps of `cargo xtask check`, the probe pass of the framework, which builds it with its call probes, and the probe pass of `desktop/`, whose tests of the calculator, its test of call relations among them, use both features, and review for holding only re-exports |
| Shared types (geometry and the 26.6 fixed-point type, logical time, focus generation and epoch, event records, pixel formats, buffer descriptions and their conversion, damage regions) | `kosmo-types` | Shared types | A0 | [Rendering](features/framework/rendering.md#pixel-formats-buffers-and-damage-regions) for pixel formats, buffer descriptions, conversion and damage regions, and [Framework runtime](features/framework/runtime.md) for the other types; tests in `display/types/src/` and `display/types/tests/` |
| Framework runtime (control tree and passes, event loop and clock, frame clock and animation scheduling, effects and the execution port, result slot, timers, dispatch, focus checks and key bindings) | `kosmo-ui` | Framework core | A0 | [Framework runtime](features/framework/runtime.md); tests in `framework/ui/src/`, `framework/ui/tests/`, `framework/sdk/tests/client_frame_scheduling.rs`, and, for the shell on the headless backend, `framework/backend-headless/tests/shell.rs` |
| Layout (rows, columns, grids, flex, fixed-height, bands, frames and scrolling; hit testing; appearance design tokens and WCAG 2.2 contrast) | `kosmo-ui` | Framework core | A0 | [Layout](features/framework/layout.md); tests in `framework/ui/src/layout/`, `framework/ui/src/tokens.rs`, `framework/ui/src/app.rs`, `framework/ui/src/hit/`, `framework/ui/src/paint/`, `framework/ui/src/round/tests/layout.rs`, `framework/ui/tests/golden.rs` (28 goldens, including `surface-lost-rebuild.px`), `framework/ui/tests/layout_visits.rs` and `framework/ui/tests/scroll.rs` |
| Measured leaves (content that measures itself, incremental measuring, boxes kept for drawing and for keys, keys put off to the next round) | `kosmo-ui` | Framework core | A0 | [Measured leaves](features/framework/layout.md#measured-leaves) and [keys that wait](features/framework/runtime.md#keys-that-wait); tests in `framework/ui/src/measure/tests.rs`, `framework/ui/src/layout/tests.rs` and `framework/ui/src/layout/tests/`, `framework/ui/src/round/tests/defer.rs`, `framework/ui/src/access/tests.rs`, `framework/ui/src/shell/tests.rs` and `framework/ui/tests/measured_leaf.rs` |
| Readings of what is kept between rounds (glyph masks, layouts, history, undo), their bounds and the call that drops the first two | `kosmo-ui`, `kosmo-scratchpad`, `kosmo-calc` | Framework core | A0 | [What is kept between rounds](features/framework/runtime.md#what-is-kept-between-rounds); tests in `framework/ui/tests/cache_readings.rs`, which compares the table of stores with the source, `framework/scratchpad/tests/undo.rs` and `desktop/calc/tests/long_results.rs` |
| Performance counters, work-count gates and frame-time measurement (incremental render, glyph, layout-visit, math-layout and text counts under `call-probes`, 16 work-count goldens, pre-measurement upper-bound formulas, counterexamples and standalone release timing binary) | `kosmo-ui`, `kosmo-text`, `kosmo-math-layout`, `kosmo-math-controls`, `kosmo-calc` | Framework core and verification | A0 | [Performance counters and frame-time measurement](features/framework/performance.md) and [call probes](../CONTRIBUTING.md#call-probes); tests in `framework/ui/tests/layout_visits.rs`, `framework/math-layout/tests/math_relayout.rs`, `desktop/calc/tests/work_counts.rs` (16 `.count` goldens and counterexamples), and `desktop/calc/tests/palette.rs` (unconditional `call-probes`-toggle digest check), plus the standalone timing example `desktop/calc/examples/frame_times.rs` |
| Static localization (compiled-in `.msg` catalogs, completeness validation, `qps-ploc` pseudo-localization, 5-key `LocaleData`, math non-localization) | `kosmo-ui` | Framework core | A0 | [Static localization](features/framework/localization.md); unit tests in `framework/ui/src/l10n.rs` and responsive pseudo-localized layout test in `framework/controls/tests/matrix.rs` |
| Accessibility tree (AccessKit nodes and tree updates) and test queries | `kosmo-ui`, `kosmo-testkit` | Framework core | A0 | [Accessibility](features/framework/accessibility.md); tests in `framework/ui/src/access/` and `framework/ui/src/shell/tests.rs`, the unit test and the example of `find` in `framework/testkit/src/query.rs` and, on the headless backend, `framework/backend-headless/tests/accessibility.rs` |
| Rendering (renderer interface, display lists and the update region of two of them, rasterization with vello_cpu, per-pixel reference implementation, wrapper of transcendental functions) | `kosmo-render` | Presentation | A0 | [Rendering](features/framework/rendering.md); tests in `framework/render/src/` and `framework/render/tests/` |
| Text (shaping and line breaking with parley, grapheme segmentation with icu_segmenter, glyph outlines and coverage cache, the math font with the values of its `MATH` table, the bundled fonts and their asset manifest) | `kosmo-text` | Presentation | A0 | [Text](features/framework/text.md); tests in `framework/text/src/` and `framework/text/tests/` |
| Platform interface (ten traits, with AccessKit re-exported) and conformance suite | `kosmo-platform`, with the suite in `kosmo-testkit` | Platform contract | A1 | [Platform interface](features/framework/platform-interface.md); the 26-requirement suite in `framework/testkit/src/conformance.rs`, its positive and negative cases on both backends in `framework/backend-headless/tests/conformance.rs` and `framework/backend-display/tests/conformance.rs`, and tests in `framework/platform/src/` |
| Headless backend (no threads, a virtual clock that only the driver advances) | `kosmo-backend-headless` | Backend | A0, passing the platform conformance suite | [The headless backend](features/framework/platform-interface.md#the-headless-backend); the example of the crate documentation in `framework/backend-headless/src/lib.rs` and tests in `framework/backend-headless/tests/` |
| Test support (script runner with checkpoint records, clock control, call probes, digests of pixels and data files) | `kosmo-testkit` | Tool | A0 | [Platform interface](features/framework/platform-interface.md) for the script runner, pixel digests and call probes, and [call probes](../CONTRIBUTING.md#call-probes) for their rules; tests in `framework/testkit/src/`, `framework/testkit/tests/` and, for the runner and call relations, `framework/backend-headless/tests/` |
| Basic controls (20 controls including buttons, separators, group boxes, progress indicators, grids, flex, fixed-height boxes, menus, 1-level submenus, menu rows, modal dialogs, single-line `TextInput`, and `CommandPalette` / `PaletteList` / `PaletteOption`) | `kosmo-controls` | Controls | A0 | [Controls](features/framework/controls.md#basic-controls); 40 goldens, accessibility, appearance, menu/dialog, text-input/command-palette, and responsive matrix tests in `framework/controls/tests/`, optional `call-probes` (9 probes), and zero-literal static check in `xtask/src/layout/tokens.rs` |
| Math controls (formula editing in two dimensions, result view with long results in lines, in part and scrolled, with the selected part of a result and with a result that is waited for or approximate, read-only formula, panels of templates and functions with the static tables of functions, constants and operations, the text about the argument at the cursor, the display settings and their line) | `kosmo-math-controls` | Controls | A0 | [The formula editing control](features/framework/controls.md#the-formula-editing-control), [the result view](features/framework/controls.md#the-result-view) with [the selected part](features/framework/controls.md#the-selected-part) and [long results](features/framework/controls.md#long-results), [the read-only formula control](features/framework/controls.md#the-read-only-formula-control), [the display settings](features/framework/controls.md#the-display-settings) and [the panels of templates and functions](features/framework/controls.md#the-panels-of-templates-and-functions); tests in `framework/math-controls/src/` and `framework/math-controls/tests/`, the static check of literals in `xtask/src/layout/tokens.rs`, and the comparison of the static tables with kalyx in `framework/math-kalyx/tests/catalog.rs`, which compiles `framework/math-controls/src/catalog/table.rs` by its path, since neither crate may depend on the other: the file uses no crate and stays where it is |
| One-line calculator | `kosmo-calc` | Application | A0 | [One-line calculator](features/desktop/calculator.md); tests in `desktop/calc/src/` (including `app/clipboard_tests.rs` and `app/result_tests.rs`), `desktop/calc/tests/` (including `display_server_e2e.rs` with `desktop/calc/tests/data/{cancel,late,undo,undo-isolation}-server.pixels`, `display_settings.rs`, `focus_nav.rs`, `history.rs`, `long_results.rs`, `palette.rs`, `reconnect_kill.rs`, `work_counts.rs` with `call-probes`, and `call_relations.rs`, `undo_call_relations.rs`, `grid_call_relations.rs`, `frame_clock_call_relations.rs`, `display_call_relations.rs`, and `reconnect_call_relations.rs` with `call-probes`), and, for `kosmo calc`, `kosmo calc --display <path>`, three-frontend keymap consistency, interactive menu/dialog/palette VM, two-calculator cross-client clipboard VM, and call-relation tests, `desktop/kosmo/src/calculator.rs`, `desktop/kosmo/tests/calculator.rs`, `desktop/kosmo/tests/display_disconnect.rs`, `desktop/kosmo/tests/frontend_key_meaning.rs`, `desktop/kosmo/tests/menus_dialogs_vm.rs`, `desktop/kosmo/tests/menus_dialogs_call_relations.rs`, `desktop/kosmo/tests/palette_vm.rs`, `desktop/kosmo/tests/palette_call_relations.rs`, `desktop/kosmo/tests/structured_results.rs`, `desktop/kosmo/tests/two_dimensional_input_call_relations.rs`, `desktop/kosmo/tests/history_call_relations.rs`, `desktop/kosmo/tests/insert_call_relations.rs`, `desktop/kosmo/tests/clipboard_vm.rs`, and `desktop/kosmo/tests/clipboard_call_relations.rs` |
| Display protocol v0 (provisional) codec and conformance suite | `kosmo-proto`, `kosmo-proto-conformance` | Parsing of untrusted input | A1, with fuzz tests | [Display protocol](features/display/proto.md); unit tests in `display/proto/src/`, deterministic fuzz tests in `display/proto/tests/fuzz_zero_alloc.rs`, and 36-requirement conformance self-tests (including reconnect and epoch checks `31..=36`) and the Wayland table check in `display/proto-conformance/tests/` |
| View tree and stacking order | `kosmo-scene` | Trusted-core pure core | A1 | [View tree](features/display/view-tree.md); tests in `display/scene/src/` and `display/scene/tests/`; bounded exhaustive enumeration `planned` |
| Focus routing and focus generation (with the server part of the stop key's short press) | `kosmo-focus` | Trusted-core pure core | A1 | [Focus routing](features/display/focus.md); the examples of the crate documentation in `display/focus/src/`, tests in `display/focus/tests/`, and the bounded exhaustive enumeration in `display/focus/tests/exhaustive/` with its frozen vectors in `display/focus/tests/vectors/` |
| Surface and buffer lifecycle | `kosmo-surface` | Trusted-core pure core | A1 | [Surface and buffer lifecycle](features/display/surface.md); the examples of the crate documentation in `display/surface/src/`, tests in `display/surface/tests/`, and the bounded exhaustive enumeration in `display/surface/tests/exhaustive/` with its frozen vectors in `display/surface/tests/vectors/` |
| Clipboard mediation | `kosmo-clipboard`, `kosmo-server` (outer mediator), `kosmo-client`, `kosmo-backend-display`, `kosmo-ui`, `kosmo-calc` | Trusted-core pure core and end-to-end mediation stack | A1 | [Clipboard mediation](features/display/clipboard.md), [display server](features/display/server.md), [display client and host transport](features/display/client.md), [display server backend](features/framework/display-backend.md), [framework runtime](features/framework/runtime.md), and [one-line calculator](features/desktop/calculator.md); pure-core examples, unit/integration tests, and bounded exhaustive frozen vectors in `display/clipboard/`, outer server mediation and restart tests in `display/server/tests/d4_clipboard_mediation.rs` and `display/server-headless/tests/quota_and_flood.rs`, client and display-backend tests (`26/26` conformance requirements) in `framework/client/tests/d2_headless_server.rs`, `framework/backend-display/tests/conformance.rs`, and `framework/backend-display/tests/d3_headless_server.rs`, control-pair and fallback tests in `framework/ui/tests/key_map.rs` and `desktop/calc/src/app/clipboard_tests.rs`, reproducible two-calculator cross-client VM scripts in `desktop/kosmo/tests/clipboard_vm.rs` (`calc-clipboard-cross-client.{record,pixels}` and `calc-clipboard-restart-and-cut.{record,pixels}`), and end-to-end call-relation probes in `desktop/kosmo/tests/clipboard_call_relations.rs` |
| Trusted indicator | `kosmo-indicator` | Trusted-core pure core | A1 | [Trusted indicator](features/display/indicator.md); the examples of the crate documentation in `display/indicator/src/`, positive and negative tests in `display/indicator/tests/`, and the bounded exhaustive enumeration in `display/indicator/tests/exhaustive/` with its frozen vectors in `display/indicator/tests/vectors/exhaustive.tsv` |
| Screenshot authorization | `kosmo-capture`, `kosmo-server` (`capture_gate`, default-off `test-capture`) | Trusted-core pure core and test-build outer harness | A1 | [Screenshot authorization](features/display/capture.md) and [trusted presentation](features/display/trusted-presentation.md#test-build-capture-harness-test-capture); examples in `display/capture/src/`, tests and bounded exhaustive frozen vectors in `display/capture/tests/`, release zero-role test in `display/server/tests/trusted_presentation.rs` (`release_capture_zero`), test-build outer harness tests in `display/server/tests/capture_harness.rs`, golden `tp-capture-active-and-masked`, and layout negative check in `xtask/src/layout/tests.rs` |
| Trusted presentation | `kosmo-server` (`trusted_presentation`) | Trusted-core outer module | A1 | [Trusted presentation](features/display/trusted-presentation.md); 27 pre-generated MIT `.px` bitmaps and `MANIFEST.toml` in `display/server/assets/trusted/` verified by `cargo xtask trusted-assets --verify` and `xtask/src/trusted_assets/`, final-frame blitter in `display/server/src/trusted_presentation.rs`, 9 pixel goldens (6 trusted-presentation plus 3 transparent compositing) in `display/server/tests/golden/`, integration, release-guard, shell-kill survival, and 64-seed × 200-step random-sequence property tests in `display/server/tests/trusted_presentation.rs`, reproducible cross-process scripts in `desktop/kosmo/tests/trusted_presentation_vm.rs`, and `display/` text/render dependency prohibition in `xtask/src/layout/tests.rs` |
| Software compositing | `kosmo-compositor` | Presentation | A0 | [Software compositing](features/display/compositor.md); the example of the crate documentation in `display/compositor/src/lib.rs`, unit tests in `display/compositor/src/` (including `dim_shell_pixel`, `ComposeOptions::shell_degraded`, and pure-integer `OutputTransform`/`OutputScale` projection in `transform.rs`), integration and differential tests in `display/compositor/tests/`, and the 21 pixel goldens in `display/compositor/tests/golden/` |
| Session and device ports | `kosmo-server` | Port | A1, with fuzz tests of inbound messages | [Display server](features/display/server.md); unit tests in `display/server/src/` (including frame-credit scheduling, presentation feedback, `emit_session_lost` / `broadcast_session_lost`, trace-point table verification, and `activation.rs` credential freshness), session, port conformance, loop, handover, and bounded exhaustive activation vector tests in `display/server/tests/` (`d1_sessions.rs`, `d3_port_conformance.rs`, `d3_loop_and_handover.rs`, `activation_vectors.rs` with `vectors/activation_freshness_exhaustive.tsv`), and fixed-seed inbound fuzz tests in `display/server/tests/d3_inbound_fuzz.rs` |
| Input pipeline and key maps | `kosmo-server` (module) | Server module | A0 | [Display server](features/display/server.md#input-pipeline-and-key-maps); unit tests in `display/server/src/keymap.rs` and input pipeline tests in `display/server/tests/d2_input.rs` |
| Headless server backend, with the server end of the host transport, the headless server program and its step mode (unsafe code only in the read-only mapping and in `copy_rows`) | `kosmo-server-headless` | Backend | A0, passing the session and device port suite | [Display server](features/display/server.md#headless-backend-and-runner) and [display client and host transport](features/display/client.md#step-mode-headless-server-binary); unit tests in `display/server-headless/src/` (including shared-memory unmap cleanup in `host_mmap.rs`), port conformance, subset, handover, determinism, isolation, fairness, quota/flood/cleanup (`quota_and_flood.rs`), frame scheduling and presentation feedback (`frame_scheduling_and_presentation.rs`), and `call-probes` step-mode query tests in `display/server-headless/tests/`, cross-process step-mode and `CMD_EMIT_LOST` reconnect tests in `framework/client/tests/d2_headless_server.rs`, and cross-process step-mode, disconnect, and reconnect tests in `framework/backend-display/tests/d3_headless_server.rs`, `desktop/calc/tests/display_server_e2e.rs`, `desktop/calc/tests/reconnect_kill.rs`, `desktop/calc/tests/display_call_relations.rs`, `desktop/calc/tests/reconnect_call_relations.rs`, `desktop/kosmo/tests/reconnect_vm.rs`, and `desktop/kosmo/tests/display_disconnect.rs` |
| Nested backend | `kosmo-server-host` | Backend | A0 | [Nested host display backend](features/display/host-backend.md); unit tests in `display/server-host/src/`, port conformance and stand-in window tests in `display/server-host/tests/d2_nested_conformance.rs`, and Linux Xvfb presentation smoke test in `display/server-host/tests/d3_xvfb_smoke.rs` |
| Client library and client transport, with the client end of the host transport (hand-written system calls in one module, a platform boundary) | `kosmo-client` | Port | A1 | [Display client and host transport](features/display/client.md); `ClientTransport`, `ChannelTransport`, `HostClientTransport`, `ClientSession` (including v2 `Popup`/`Dialog`/shell-extension v2 controls, `InterfaceId::Output` binding/events, `add_logical_output`/`remove_logical_output`, and `InterfaceId::Clipboard` v1 `bind_clipboard`/`destroy_clipboard`/`clipboard_set_snapshot`/`clipboard_read_snapshot`/`clipboard_clear` over `MAX_FRAME_V2`), `ReconnectPolicy` / `ReconnectLoop` (`reconnect.rs`), and 10-requirement conformance suite in `framework/client/src/`, conformance tests in `framework/client/tests/d1_transport_conformance.rs`, and cross-process step-mode, reconnect (`hr01`–`hr03`), clipboard, and `call-probes` tests in `framework/client/tests/d2_headless_server.rs`, `desktop/calc/tests/display_server_e2e.rs`, `desktop/calc/tests/display_call_relations.rs`, `desktop/calc/tests/reconnect_call_relations.rs`, `desktop/kosmo/tests/logical_outputs_call_relations.rs`, and `desktop/kosmo/tests/clipboard_call_relations.rs` |
| Display server backend (through the client library and the client transport port) | `kosmo-backend-display` | Backend | A1 | [Display server backend](features/framework/display-backend.md); all ten `kosmo-platform` traits (with `FrameCredit` pacing, `PresentationFeedback`, `ClipboardPort` wired to `InterfaceId::Clipboard` with `clipboard_offer_types()`, `DisplayBackend::reconnect()` with `SurfaceLost` rebuild, `DisplayBackend::subscribe_output_updates()` delivering `PlatformEvent::CapsChanged`, and `Popup`/`Dialog`/shell-role `Overlay` surface roles) in `framework/backend-display/src/lib.rs`, full platform conformance suite (26 positive and single-defect negative cases) in `framework/backend-display/tests/conformance.rs`, and cross-process step-mode, keyboard overflow, reconnect, shell-kill survival, trusted-bar overlay fallback, clipboard mediation, disconnect, and `call-probes` tests in `framework/backend-display/tests/d3_headless_server.rs`, `desktop/calc/tests/display_server_e2e.rs`, `desktop/calc/tests/reconnect_kill.rs`, `desktop/calc/tests/display_call_relations.rs`, `desktop/calc/tests/reconnect_call_relations.rs`, `desktop/kosmo/tests/display_disconnect.rs`, `desktop/kosmo/tests/logical_outputs_call_relations.rs`, and `desktop/kosmo/tests/clipboard_call_relations.rs` |
| Window policy module | `kosmo-wm` | Policy | A0 | [Window policy](features/display/wm.md); `WindowPolicy`, `NoopPolicy`, and `FullscreenPolicy` (popups, dialogs with `MAX_MODAL_DEPTH = 2`, `Back` navigation, document-declared `MAX_PAGE_SLOTS = 4` page layouts, multi-output view and focus migration across `OutputRemoved`/`ViewOutputChanged`, and 52-cell screen × font-scale property matrix in `display/wm/tests/policy_matrix_and_standin.rs`) in `display/wm/src/`, and stand-in replacement plus overprivileged-policy core-rejection tests in `display/server-headless/tests/d2_wm_substitution.rs` |
| Shell (skeleton, switch and stop entries, lifecycle presentation, status area, notifications, interactive overlay menus/dialogs, logical output management, crash recovery) | `kosmo-shell` | Shell | A0 | [Graphical shell](features/desktop/shell.md); shell state (`on_server_reconnected`, `outputs`, `command_states`, `menu_model`, `palette_commands`), non-trusted switch/stop entry state machine, mock-backed status-area view model, bounded non-focus-stealing notification queue, `ShellSurface` v2 `Overlay` context menu/submenu, command palette (including `Add Logical Output` / `Remove Logical Output`), and capability-gated system modal dialog (`overlay.rs`), status-bar rendering, `ShellClient` (including `ShellClient::reconnect` and `InterfaceId::Output` subscription), and `call-probes` in `desktop/shell/src/`, cross-process headless script tests in `desktop/shell/tests/d3_shell_scripts.rs`, and end-to-end switching, stop, lifecycle fault-injection, `Layer::Trusted` denial, status/notification non-focus-stealing, reserved-area/stuck-shell scripts, crash-recovery scripts, interactive menu/dialog/palette/logical-output VM scripts, and call-relation tests in `desktop/kosmo/tests/shell_switch_stop.rs`, `desktop/kosmo/tests/shell_lifecycle_trusted.rs`, `desktop/kosmo/tests/shell_status_notifications.rs`, `desktop/kosmo/tests/trusted_presentation_vm.rs`, `desktop/kosmo/tests/reconnect_vm.rs`, `desktop/kosmo/tests/menus_dialogs_vm.rs`, `desktop/kosmo/tests/menus_dialogs_call_relations.rs`, `desktop/kosmo/tests/palette_vm.rs`, `desktop/kosmo/tests/palette_call_relations.rs`, `desktop/kosmo/tests/logical_outputs_call_relations.rs`, and `desktop/kosmo/tests/desktop_call_relations.rs` (live status-area data sources, notification protocol, and trusted-path system dialogs planned) |
| Privileged shell extension (wire definition and codec; role checks, v2 visibility/layer/focus/reports, and activation freshness; client interface) | `kosmo-proto`, `kosmo-server`, `kosmo-client` | Protocol extension | A1, with fuzz tests of extension message decoding | [Display protocol](features/display/proto.md), [display server](features/display/server.md), and [display client and host transport](features/display/client.md); wire codec in `display/proto/src/shell_ext.rs`, extension fuzz tests in `display/proto/tests/fuzz_zero_alloc.rs`, Wayland table check in `display/proto-conformance/tests/wayland_table.rs`, role, v2 dispatch, and activation freshness tests in `display/server/tests/d4_shell_extension.rs` and `display/server/tests/activation_vectors.rs`, and client extension tests in `framework/client/src/session.rs` and `framework/client/tests/d3_shell_extension.rs` |
