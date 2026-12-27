# Two-dimensional editing

A line of the library `kosmo-math-model` can hold two-dimensional templates
beside its characters. A template has slots, and each slot is a block of items
like the line itself, so formulas nest. There are six kinds: the fraction, the
superscript, the square root, the nth root, the absolute value and the piecewise
value.

This page covers what the library does with a formula that has templates: how
it is stored and read, how it is typed and taken apart, how the cursor and the
selection move in it, how edits are undone, how it is written as a line of
characters, and how such a line is read back into templates. In the
[calculator](../desktop/calculator.md#typing-in-two-dimensions) you type, paste
and see a formula in this way, also in the
[history](../desktop/calculator.md#the-history-list), while a screen reader and a
copy have its [linear text](#linear-text). What you type in the line-mode terminal
stays characters.

[One-line editing](one-line-editing.md) describes everything that a line of
characters has too, and the design rules are in the
[architecture](../../architecture.md#two-dimensional-templates).

## The templates

Everything that depends on the kind of a template is in one table in the code,
with a row for each `TemplateKind`:

| Kind | Slots, in the order in which they are kept | Order in which they are visited | Written as | Counts as | Alone, the content of a slot goes back to the line |
| --- | --- | --- | --- | --- | --- |
| `Fraction` | Numerator, denominator | The same | `(numerator)/(denominator)` | A division | Yes |
| `Superscript` | Exponent | The same | `(base)^(exponent)` | A power | No |
| `SquareRoot` | Radicand | The same | `sqrt(radicand)` | A call of `sqrt` | Yes |
| `NthRoot` | Radicand, degree | Degree, radicand | `rootn(radicand, degree)` | A call of `rootn` | Yes |
| `Absolute` | Content | The same | `abs(content)` | A call of `abs` | Yes |
| `Piecewise` | Condition, value, otherwise | Value, condition, otherwise | `piecewise(condition, value, otherwise)` | A call of `piecewise` | Yes, but not that of the condition |

- A template is one item of its block and one operand. The base of a
  superscript is no slot: it is the operand before it in the same block, and
  without one the base is missing.
- The slots are kept in the order of the arguments, and the cursor visits them
  in the order in which one reads the drawn formula. That is the reading order.
- The condition of a piecewise value is read as a condition, and every other
  slot as a value. `EditBuffer::start_at_cursor` gives the start symbol of the
  slot that the cursor is in.
- Each slot has a role, `SlotRole`, whose name is used in records.
  `EditBuffer::slot` gives the role of a block and where its template stands, and
  `EditBuffer::cursor_path` where the cursor is, such as `1.exponent.0` for the
  start of the exponent of item 1. `EditBuffer::call_at_cursor` gives the function
  whose argument the cursor is in, typed in brackets or as a slot, and the number of
  this argument.
- `/` and `^` are the keys of the first two, and the other four are
  [typed](#typing) as their name and a `(`. Every kind also comes from
  `insert_template` and from a text that is [read into
  templates](#reading-a-line-into-templates).
- [Deleting](#deleting) uses the last column.

## Storing a formula

- `Item::Template` holds the identity and the kind of a template, and each slot
  is a block with an identity of its own. A new template takes the next
  identity and its slots those after it, in the order of the arguments.
- `insert_fragment` copies templates with all that their slots hold. The copies
  take new identities in reading order. A template with its base is a single
  operand, so a copy of it gets no brackets.
- Deleting a template deletes its slots. `restore` brings a template back with
  the identities that it had, and the counter of identities never goes back.
- `EditState::new` takes characters only. A state with templates comes from
  `EditBuffer::state`.
- `Snapshot::content` gives the items of a line with the slots of its
  templates, and `Snapshot::content_of` those of a fragment in any block.
  `Items::slots` leads from a template to its slots. `parse` and `linear_text`
  take such items.

## Reading a formula

`parse` reads the slots together with the line and gives one [operation
tree](one-line-editing.md#the-operation-tree) for all of it.

- A template is one node, of the kind `OpKind::Template`. Its children are what
  its slots hold; a superscript has its base before them. The `origin` of the
  node is the identity of the template, and its `range` its item, for a
  superscript from the start of its base.
- A superscript binds more tightly than `^`, and several on one base group from
  the left: $x^2$ with another superscript 3 is $(x^2)^3$, while the characters
  `x^2^3` are $x^{(2^3)}$.
- Brackets pair only within one block. A right bracket in a denominator does not
  close a left one in front of the fraction.
- The holes come from all blocks in reading order. An empty slot is a missing
  operand at its start, or after its spaces. The invalid part of the line is
  the first one in reading order, in whichever block it is.
- `true` or `false` at the start of a slot that is read as a value is an
  ordinary name, so the condition $\frac{\mathrm{true}}{2} = x$ is complete,
  although `true/2 == x` is not: there the first token is the whole condition.
- A condition slot that holds only a value misses its comparison, and the hole
  is at the end of what it holds. A comparison in any other slot is invalid.

`OperationTree::same_operations` compares two trees. It does not compare places
and brackets. A fraction counts as a division, a superscript as a power, each
other template as the call of its function, an empty slot as a missing operand,
and a number as what conversion writes for it, so `.5` is `0.5`. Two trees with
the same operations can differ in their completeness, which has to be compared
on its own.

## Typing

`EditBuffer::type_char` types a character as a formula is edited in two
dimensions, and after a `(` `EditBuffer::complete_function` makes the template
of a function whose name stands before it. The [formula editing
control](../framework/controls.md#the-formula-editing-control) calls both.
`insert_char` inserts `/`, `^` and `(` as characters, as the line-mode terminal
needs it. The cursor can stand in the line or in any slot, and all operations
work there.

| Typed | Result |
| --- | --- |
| `x+1/` | $x+\frac{1}{□}$ |
| `(x+1)/` | $\frac{x+1}{□}$, without the brackets |
| `x^2`, Right, `/` | $\frac{x^2}{□}$ |
| `/` with nothing before it | $\frac{□}{□}$, with the cursor in the numerator |
| `^` after `x` | $x^□$ |
| `/` with `x+1` selected | $\frac{x+1}{□}$ |
| `^` with `x+1` selected | $(x+1)^□$, with brackets that you can see |
| `sqrt(` | $\sqrt{□}$, with the cursor under the root |
| `sqrt(x)` | $\sqrt{x}$, with the cursor behind the root |
| `rootn(8,3` | $\sqrt[3]{8}$, with the cursor behind the 3 |

- `/` takes in one operand: a number, a name, a pair of brackets, a call or a
  template, together with its exponent, but without a minus sign before it. The
  brackets around the whole operand go, and so do the spaces between it and the
  cursor. A bracket that is not closed is no part of an operand, so
  `(1+2/` takes in `2`.
- `^` adds the superscript where the cursor is. What is selected gets brackets
  unless it is exactly the base that the superscript would have; spaces at its
  ends do not count. So `23`, selected in `123`, gives $1(23)^□$.
- The cursor goes to the first slot without content, behind the spaces in it.
- `insert_template` inserts a template of any kind. Without a selection it takes
  nothing in, and the cursor goes to the first slot in the order in which they
  are kept: to the radicand of an nth root and the condition of a piecewise
  value. What is selected becomes the base of a superscript, as when `^` is
  typed. In every other template it becomes the content of that slot, without
  brackets, and the cursor goes to the next slot, or stays at the end of the
  content when there is only one.
- `EditBuffer::insert` does the same for a template that is chosen from a list, and
  puts in a function that has a template as this template: [editing
  operations](one-line-editing.md#editing-operations).
- `sqrt(`, `rootn(`, `abs(` and `piecewise(` become their templates. The name is
  the whole name before the bracket, so `absx(` and `x_abs(` stay characters,
  and `2abs(` becomes a number beside an absolute value. What stands behind the
  cursor is not taken in. These are two edits, the character and the template,
  and [undoing](#undo) the second gives `sqrt(` back. It stays characters then,
  and can be completed and submitted as such. `EditBuffer::typed_function` says
  whether such a name and its `(` stand before the cursor.
- An operator never leaves a slot: `1/2+1/3` typed without the arrow keys is
  $\frac{1}{2+\frac{1}{3}}$. Only `)` and `,` do. At the end of a slot without an
  open bracket they would be invalid, so the templates around the cursor are
  asked from the inside outwards:
  - One that is written as a function has these signs already, so they add no
    character: `)` moves the cursor behind the template, and `,` to the start of
    its next slot in the order of the arguments, also when that has content.
  - A fraction or a superscript takes them when an open bracket stands to its
    left, and they go behind it: `(1/2)^x` is $(\frac{1}{2})^x$.

  The search goes on outwards only while each template is the last item of the
  slot around it, and never past a function. When it finds no place, or the
  function has no slot after the comma, the character stays where it is typed:
  `1/2)` has the denominator `2)`. With a selection the character replaces it
  and stays in the slot too.

## Deleting

`delete_backward` behind a template moves the cursor to the end of its last slot,
and `delete_forward` before one to the start of its first. Neither changes the
formula. At the start and the end of a slot they take the template apart:

| Slots with content | What takes the place of the template |
| --- | --- |
| None | Nothing. The base of a superscript stays |
| One, and it is neither an exponent nor the condition of a piecewise value | The content of that slot |
| Any other | The characters of its [linear text](#linear-text): the exponent of $x^2$ becomes `^2`, and a piecewise value with nothing but its condition `piecewise(x > 0, , )` |

- The rest of the line keeps its meaning. When the line would read as other
  operations, or would be complete, incomplete or invalid unlike before, what
  takes the place of the template gets brackets, together with the base of a
  superscript: `2` and $\frac{1}{3}$ become `2(1/3)`. With a name directly
  before the template the brackets make a call. That is one of the reasons,
  which stand under [linear text](#linear-text), why some lines that are not
  complete read differently even so.
- The operation decides whether the line itself is read as a value or as a
  condition. As a value it keeps its meaning, and a line that could be a
  condition still can: $\sqrt{\mathrm{true}} > x$ becomes `(true) > x`, because
  `true > x` is no condition. A line that could be none gets no brackets for
  this, so $\sqrt{x > 0}$ becomes `x > 0`.
- A `,` that moved the cursor into a slot is no character that could be deleted.
  After `rootn(8,` the cursor stands at the start of the empty degree, so
  `delete_backward` takes the root apart and leaves `8`.
- Templates in the slots stay as they are and keep their identities.
- The cursor stays at the same end of the content that it was at, inside the
  added brackets. From an empty slot it goes before or after what remains, in
  reading order. When the template becomes characters, it stays where the empty
  slot is written, between the commas of `piecewise(x > 0, , -x)` for example.
- Spaces alone are no content, and they go.
- When a slot with content has a bracket without a partner, the edit is rejected
  with `UnpairedBracket` and changes nothing. A bracket in a template inside the
  slot does not matter.
- Deleting a selection deletes its templates with all that their slots hold.

## Moving and selecting

`move_left` and `move_right` go through every position in reading order: from a
place before a template into its first slot, from the end of a slot to the next
one, and from the last to behind the template. In an nth root the degree comes
before the radicand, and in a piecewise value the value before its condition.

`move_to` goes to a position that you give it, in whichever block it is, such as
the one above or below the cursor, which only a layout knows.

`move_to_next_hole` goes to the nearest hole after the cursor in reading order,
in whichever block it is, and `move_to_previous_hole` to the nearest before it.
A hole at the cursor does not count, and neither goes on from the other end of
the line. `move_to_first_hole` goes to the first hole of the line. You give all
three the start symbol that the line is read from: as a condition, $x^2$ misses
a comparison, and as an input nothing.

These four end the selection and answer `false` when there is no such place;
then nothing changes, and the selection stays too. The holes of an invalid line
count as well.

A selection always lies in one block, so it can be copied and inserted as it
is. `extend_left` and `extend_right` move its active end by these rules:

- A template is selected as a whole. The active end never goes into a slot.
- At the end of a slot `extend_right` selects the whole template in the block
  around it, with the anchor before it, and at the start of a slot `extend_left`
  does so with the anchor behind it. Going the other way then shrinks the
  selection in that block and does not lead back into the slot.
- A selection with a superscript has its base too: with the cursor between `12`
  and its superscript, `extend_right` selects both. The anchor moves to the left
  for that when it has to. When the left end is the active one and leaves the
  base, it leaves the superscript as well; from the right the selection can
  shrink to the base alone. A superscript without a base is selected alone.
- `select_all` selects the line with all that it holds, wherever the cursor is.

## Undo

Undo puts back an `EditState`: the whole formula with the identities of its
blocks and templates, the cursor and the selection. The source version still
increases by 1, and a new template takes an identity that none had before, also
after an undo.

- Every edit that adds a template or takes one apart is one undo step, whichever
  key it came from. So is one that replaces a selection, and undoing it brings
  the selection back.
- Characters typed in a slot within 500 milliseconds of each other are one step,
  as in the line, and so are characters deleted there. Of the edits by one
  character, `EditState::only_types_to` tells these from the others: nothing was
  selected, the templates are the same, and the cursor stays in its block. A `)`
  or a `,` that goes behind a fraction or an exponent is a step of its own.
- A function that is typed makes two steps: its `(` belongs to the step of the
  characters before it, and the template is the next one.
- Moving the cursor ends the step, also when `delete_backward` or
  `delete_forward` moves it into a template and when a `)` or a `,` moves it out
  of the slot of a function.
- `EditState::bytes` counts 64 bytes for a state, 16 for each item in any block
  and 64 more for each template. The [Scratchpad](../framework/scratchpad.md#local-undo-and-isolation)
  uses it for the byte limit of its undo history.

## Linear text

`linear_text` writes a formula with its templates as one line of characters. It
is the only writer for this, so the value of the input line for assistive
technology, the [text of an entry](../desktop/calculator.md#the-text-of-an-entry)
in the history, the copies, the terminal and the text for kalyx never differ in
where they put a bracket.
All of them write a line from the start symbol that its
operation reads it from, so the line of an inequality has the brackets that the
start of a condition needs, the last case below. `Writing` names what the text
is for:

| Writing | Holes | Numbers |
| --- | --- | --- |
| `Shown`, for screen readers, also in the text of an entry of the calculator's history, and on the input line for a formula that is [too large](../framework/controls.md#the-formula-editing-control) for two dimensions | `□` for each | As typed |
| `Copied`, on the clipboard and in the terminal's history | Nothing | As typed |
| `Converted`, for kalyx | Nothing; only a complete formula is converted | `.5` as `0.5` and `1.` as `1` |

Every state has a text, an unfinished and an invalid one too, and the one for the
screen shows the holes of an invalid line as well: `1)+` is shown as `1)+□`. The
calculator [does not copy](../desktop/calculator.md#copying) a line with holes, since
the text for the clipboard shows none, unless it is an expression without them, such as
an inequality that has no comparison yet.

Brackets are added in two places, judged on the operation tree from the
innermost template outwards:

1. Around the content of a slot, when its characters are not a single operand,
   or when it is an exponent that has an exponent itself.
2. Around a whole template with its base, when it would read differently beside
   what stands around it: as the base of a power, as the right operand of `*`,
   `/` or `^`, under a minus sign, beside characters that would join its first or
   last ones, and at the start of a condition when it would start with the word
   `true` or `false`, or with a call that is a condition.

A root, an absolute value and a piecewise value are written as calls, with a
comma and a space between their slots. The brackets of the call are enough for
its slots, and the call needs none around it either, except directly behind a
name, which would join its own: `x` and $\sqrt{3}$ beside it are written
`x(sqrt(3))`.

| Formula | Text |
| --- | --- |
| $\frac{x+1}{2}$ | `(x+1)/2` |
| $\frac{(x+1)}{2}$, with typed brackets | `(x+1)/2` |
| $2 \cdot \frac{1}{3}$ | `2*(1/3)` |
| $\frac{1}{2}$ with the exponent $x$ | `(1/2)^x` |
| $\frac{1}{1/2}$, a fraction in the denominator | `1/(1/2)` |
| $x^{x^2}$ | `x^(x^2)` |
| $x$ with the exponent $-1$ | `x^(-1)` |
| $\frac{\mathrm{true}}{2} = x$ as a condition | `(true/2) == x` |
| $\sqrt{x+1}$ with the exponent 2 | `sqrt(x+1)^2` |
| $\sqrt[3]{x}$ | `rootn(x, 3)` |
| $\lvert x \rvert$ where $x < 0$, and otherwise $\frac{1}{2}$ | `piecewise(x < 0, abs(x), 1/2)` |
| A fraction with an empty denominator, shown | `1/□` |

Read from the same start symbol, the text of a complete formula has the
operations of the formula. Of a line without a template it is the line itself,
apart from holes and numbers. Some formulas that are not complete have no text
that reads back as they are, among them:

- Brackets that do not pair. A template with such a slot gets brackets in the
  first place only, and in the line itself a surplus bracket can pair with an
  added one: `x)` with the superscript 2 and `^3` after it is written
  `(x)^2)^3`.
- A name directly before a template in brackets reads as a call: `x` and a
  fraction beside it are written `x(2/3)`. The architecture explains why this
  [exception](../../architecture.md#taking-a-template-apart) stays.
- A condition such as $(\mathrm{true}^2)^3 = x$ is invalid, because `true` is the
  whole condition. In the brackets that the text needs, `true` is an ordinary
  name, and `(true^2)^3 == x` is complete.

A `LinearText` also says where everything stands. `parts` gives its parts, which
cover the text without gaps: tokens, spaces, holes, the signs of templates and
added brackets, each with the items that it stands for. `offset` gives the byte
of a position of any block, for the cursor. `place` leads back from bytes to
items: when they lie in different blocks, to the items of the innermost block
around both, with whole templates. An empty range leads to the position at its
byte. `characters` counts the characters up to a place, as the [text of an
error](formula-conversion.md#output-lines) names it: the fraction $\frac{1}{0}$
is one item and has three characters, `0..3`.

## Reading a line into templates

`Snapshot::read_templates` takes a text and a start symbol and gives the formula
in which each division is a fraction, each power a superscript, and each call of
`sqrt`, `rootn`, `abs` and `piecewise` the template of that function:

- `1/2+1/3` gives two fractions with a plus sign between them, and `x^2/3` a
  fraction with a superscript in its numerator.
- One pair of brackets around the whole content of a numerator, a denominator or
  an exponent is dropped, and so are the spaces beside the sign. The base of a
  power keeps its brackets, and so does an argument of a call that becomes a
  template, as in `sqrt((x))`. The spaces around such an argument are dropped,
  and the template is written with one behind each comma: `rootn(8,3)` becomes
  `rootn(8, 3)`.
- The formula has the same operations as the text. A text that is not complete
  from the start symbol gives no formula. One that is too long, has a character
  outside the [character set](one-line-editing.md#the-line) or nests too deep is
  rejected.

[Reading a value back](formula-conversion.md#reading-back) with templates uses
this function, and so do a [paste](../desktop/calculator.md#operations) and the reuse
of a [part of a result](../desktop/calculator.md#the-parts-of-a-result) in the
calculator.

## Limits

- `MAX_ITEMS` counts the items of all blocks, in which a template is one.
- `MAX_PARSE_DEPTH` counts slots, brackets and minus signs together, across the
  blocks: each adds a level for what it encloses. So $\frac{1}{2}$ has the depth
  1, and `(1+` before a fraction with the numerator `-2` the depth 3. Exponents
  that are written as characters add none.
- The [formula editing
  control](../framework/controls.md#the-formula-editing-control) draws a formula
  beyond its own bounds as its linear text, on one line.

## Requirements

The tests are in `framework/math-model` unless another place is named: the unit
tests in the `tests` modules under `src/`, named here with their module, and the
integration tests in `tests/`. Many of them read
`tests/data/template-cases.tsv`, a table of what each operation makes of a
formula at each place, which its
[README](../../../framework/math-model/tests/data/README.md) describes.

1. Each kind has one row with its slots, their reading order, its key, its
   operation and what goes back, and the columns agree. Tests:
   `template::tests::every_kind_has_one_row`,
   `template::tests::the_columns_of_a_row_agree`,
   `template::tests::the_rows_are_those_of_the_public_table`.
2. A template and its slots have identities of their own, which are never used
   again. Copies take new ones in reading order, and restoring brings the old
   ones back. Tests:
   `structure::tests::a_template_takes_one_identity_and_one_for_each_slot`,
   `structure::tests::a_copy_takes_new_identities_in_reading_order`,
   `structure::tests::a_copied_root_takes_the_identities_of_its_degree_first`,
   `structure::tests::pruning_removes_what_the_root_does_not_hold`,
   `structure::tests::restored_content_keeps_the_counter_above_its_identities`,
   `buffer::tests::a_fragment_with_templates_is_copied_with_new_identities`,
   `buffer::tests::deleting_and_restoring_a_template_keeps_its_identities`,
   `buffer::tests::a_state_with_a_template_comes_only_from_a_buffer`.
3. A formula with templates has one operation tree, with the nodes, ranges,
   holes and invalid part that this page states. Tests:
   `tree::tests::a_template_is_one_node_over_its_item_and_its_base`,
   `tree::tests::a_superscript_binds_tighter_than_a_power_and_groups_from_the_left`,
   `tree::tests::the_holes_and_the_first_invalid_part_come_from_every_block`,
   `tree::tests::a_condition_can_start_with_a_template`,
   `parse::tests::a_template_is_a_token_and_one_operand`,
   `parse::tests::a_value_is_needed_in_a_slot_only_beside_something_else`,
   `parse::tests::the_condition_of_a_piecewise_value_is_read_as_one`;
   `tests/incomplete_inputs.rs`: `an_empty_template_of_each_function`,
   `the_condition_of_a_piecewise_value_while_it_is_typed`.
4. Trees are compared by their operations alone. Test:
   `tree::tests::trees_are_compared_without_places_and_brackets`.
5. The items of all blocks count towards the item limit, and slots, brackets and
   minus signs add up to the depth. Tests:
   `tree::tests::slots_brackets_and_minus_signs_add_up_to_the_depth`,
   `buffer::tests::the_items_of_every_slot_count_toward_the_limit`,
   `buffer::tests::slots_nest_up_to_the_depth_limit`.
6. The linear text of a formula is that of the table of cases, with brackets only
   where they are needed, and it reads back as the same operations. Tests:
   `linear_text::tests::the_shown_texts_of_the_table`,
   `linear_text::tests::the_converted_texts_of_the_table_read_back`,
   `linear_text::tests::a_template_gets_brackets_where_its_neighbours_would_run_into_it`,
   `linear_text::tests::a_slot_whose_brackets_do_not_pair_gets_no_brackets_around_its_template`,
   `linear_text::tests::a_name_before_brackets_and_a_word_in_them_read_differently`,
   `linear_text::tests::holes_and_brackets_stand_where_what_they_are_about_is_written`,
   `linear_text::tests::a_line_of_characters_is_its_own_text`;
   `tests/templates.rs`: `a_part_of_a_formula_is_written_alone`.
7. The parts of a linear text cover it and every item: a character or a space
   once, and a template with each part of its writing. Each position has its
   place, and bytes lead back to items. Tests:
   `linear_text::tests::the_parts_cover_the_text_and_every_item`,
   `linear_text::tests::every_position_has_its_place_in_the_text`,
   `linear_text::tests::every_formula_of_the_table_has_its_holes_and_positions_in_the_text`,
   `linear_text::tests::bytes_of_the_text_stand_for_items_of_the_innermost_block_around_them`,
   `linear_text::tests::an_empty_range_stands_for_the_position_at_its_byte`.
8. A complete text is read into templates with the same operations, and a text
   that is not complete is not. Tests:
   `linear_text::tests::a_text_is_read_into_templates_as_the_table_says`,
   `linear_text::tests::the_brackets_and_the_spaces_around_a_slot_are_dropped`,
   `buffer::tests::text_that_is_not_complete_is_not_read_into_templates`.
9. Requirements 6 and 8 hold for every formula of a bounded size: the 9,182
   formulas of a name, a number, a minus sign, the five operations, the roots,
   the absolute value and a piecewise value with a fixed condition that nest up
   to three deep, of which 8,396 have a template. Each is read into templates,
   written in all three writings and read back as the same formula. Test:
   `tests/templates.rs`:
   `small_formulas_keep_their_operations_in_templates_and_in_linear_text`.
10. What shows or copies a formula uses its linear text and leaves no template
    out. Tests: `framework/math-controls/tests/accessibility.rs`:
    `a_template_is_written_as_the_characters_that_it_stands_for`;
    `desktop/calc/src/app/clipboard_tests.rs`:
    `a_line_with_templates_is_copied_as_its_characters`,
    `the_templates_of_the_functions_are_copied_and_pasted_as_calls`,
    `a_selection_with_templates_is_copied_as_its_characters`,
    `a_history_entry_with_templates_is_shown_and_copied_as_its_characters`;
    `desktop/kosmo/src/output.rs`:
    `a_line_with_templates_is_written_as_characters`.
11. Typing, inserting and deleting do what the 458 rows of the table for them
    say. An edit increases the source version by 1, and restoring the state from
    before it brings back the formula, the cursor and the selection, with the
    same identities. What only moves the cursor keeps the version, and a
    rejected edit changes nothing. Tests:
    `buffer::templates::tests::the_keys_of_the_table`,
    `buffer::templates::tests::the_names_of_functions_of_the_table`,
    `buffer::templates::tests::the_insertions_of_the_table`,
    `buffer::templates::tests::the_deletions_of_the_table`,
    `buffer::templates::tests::a_rejected_template_says_why`.
12. `/` takes in one operand, a selection becomes the base itself or gets
    brackets, the names of the four functions become their templates with their
    `(`, and `)` and `,` leave a slot only for an open bracket to its left or
    where a function has them. Tests:
    `buffer::templates::tests::formulas_are_typed_key_by_key`,
    `buffer::templates::tests::a_function_is_completed_only_directly_behind_its_bracket`,
    `buffer::templates::tests::a_fraction_takes_in_the_operand_before_the_cursor`,
    `buffer::templates::tests::a_selection_is_the_base_itself_or_in_brackets`,
    `buffer::templates::tests::a_closing_sign_leaves_the_nearest_slot_that_it_cannot_close`.
13. Taking a template apart keeps the operations of the line and the templates
    inside. Tests:
    `buffer::templates::tests::what_a_template_leaves_reads_as_before`,
    `buffer::templates::tests::what_a_template_leaves_at_the_start_reads_as_before_in_a_condition_too`,
    `buffer::templates::tests::templates_inside_keep_their_identities`.
14. The arrow keys pass every position once, in either direction: in each
    formula of the table of cases, before and after its action, and in the 9,182
    of requirement 9, whose blocks have 110,338 positions together. Tests:
    `buffer::templates::tests::the_arrow_keys_of_the_table`,
    `buffer::templates::tests::the_cursor_passes_every_position_once`;
    `tests/templates.rs`:
    `the_arrow_keys_pass_every_position_of_every_small_formula`. The cursor also
    goes to any position that it is given and to none that the line does not
    have, and in a slot its path names each slot around it. Tests:
    `buffer::templates::tests::the_cursor_goes_to_any_position_of_the_line_and_to_no_other`,
    `buffer::templates::tests::a_cursor_in_a_slot_has_a_path_from_the_line`.
15. Extending a selection, selecting the line and going from hole to hole do
    what the 79 rows of the table for them say, and none of them changes the
    formula or its version. Inserted into an empty line, each selection that
    comes of these rows is what was selected, and so is each selection that one
    step to the left or to the right makes from a position of the 9,182
    formulas. Tests: `buffer::templates::tests::the_arrow_keys_of_the_table`,
    `buffer::templates::tests::a_selection_of_the_table_can_be_copied_alone`,
    `buffer::templates::tests::extending_a_selection_keeps_superscripts_with_their_bases`,
    `buffer::templates::tests::the_next_and_the_previous_hole_are_the_nearest_ones`,
    `buffer::templates::tests::the_first_hole_is_that_of_the_start_symbol`;
    `tests/templates.rs`:
    `a_selection_from_every_position_of_a_small_formula_can_be_copied_alone`.
16. An edit that adds a template, takes one apart, puts a character behind the
    template that the cursor was in or replaces a selection is an undo step of
    its own, and only characters beside each other in one block share a step. A state counts its items and templates. Tests:
    `buffer::templates::tests::an_edit_that_only_types_stays_in_its_block_and_keeps_the_templates`,
    `buffer::templates::tests::a_state_counts_its_items_and_its_templates`;
    `framework/scratchpad/src/scratchpad/tests.rs`:
    `a_function_is_typed_in_two_steps`;
    `framework/ui/tests/template_undo.rs`:
    `only_characters_beside_each_other_become_one_step`,
    `every_edit_at_every_position_of_a_small_formula_is_undone`.
17. Undoing an edit brings back the formula, the cursor, the selection and the
    identities, and redoing it does what it did. This holds for thirteen edits
    at each of the 110,338 positions of requirement 14, of which 1,353,930
    change the formula and 80,464 only move the cursor or do nothing; six moves
    there change neither the formula nor its version. An edit makes one step,
    but `abs(`, which is one of them, two where it becomes a template. New
    templates never take an identity that was used. Tests:
    `framework/ui/tests/template_undo.rs`:
    `every_edit_at_every_position_of_a_small_formula_is_undone`,
    `undo_brings_identities_back_and_new_ones_are_never_used_twice`.
18. In 10,000 random sequences of 40 edits, moves, undos and redos from a fixed
    seed, every item and template that the line holds can be reached from its
    root, the cursor and the selection stand in it, it stays within its limits,
    and its version only increases. The slots of a template that goes away go
    with it, also when they are empty. Tests:
    `structure::tests::pruning_removes_what_the_root_does_not_hold`;
    `framework/ui/tests/template_undo.rs`:
    `random_edits_leave_no_dangling_identity_and_a_valid_cursor`.
