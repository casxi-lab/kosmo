# Typesetting formulas

The library `kosmo-math-layout` in the `framework/` workspace sets a formula in
two dimensions: it takes the [presentation
tree](../../architecture.md#presentation-tree) of the formula, three sizes and
the metrics of a math font, and tells where every glyph and every line goes. It
also answers where a cursor stands, what a point hits and which boxes a
selection covers. It knows no fonts and draws nothing.

This page says what the library does and how to use it. The rules by which it
places things, with the reasons, are in the
[architecture](../../architecture.md#math-typesetting). Three controls set
formulas with it in the bundled font Fira Math: the [formula editing
control](../framework/controls.md#the-formula-editing-control), in which you type
in the calculator, the [result
view](../framework/controls.md#the-result-view), which shows its results, and the
[read-only formula
control](../framework/controls.md#the-read-only-formula-control), which shows the
entries of its history.

## What it sets

| Part of a formula | How it is set |
| --- | --- |
| A number, a name, a sign | In the glyphs of its characters. A name of one letter is in math italic, a longer one upright |
| A sum, a product, a relation | Side by side on one baseline, with the [spaces of the signs](../../architecture.md#operators) |
| A fraction | One above the other, with a line on the height of a minus sign |
| A superscript, a subscript, both | Smaller, beside the base, as close as the shapes of the glyphs allow |
| Brackets, bars, the brace of a piecewise value | As high as what they enclose: a larger glyph of the font, or one [assembled from parts](../../architecture.md#stretched-glyphs) |
| A square root, a root with a degree | A radical sign as high as the radicand, with a line over it |
| A piecewise value, a list of conditions | In rows and columns |
| An empty place | A frame, a bar for a missing operator, or the missing bracket itself in a secondary color |
| Parts that are left out, a note such as `stale` | Three dots, or the note, in a secondary color |
| A part that an error is about | In the color of errors with a line below it. Nothing moves |

## Using it

`layout` takes the tree, the sizes, the metrics and, after a change, the
[earlier layout](#after-a-change). It gives `MathBoxes`:

- `size` and `baseline` say how much room the formula takes. The program puts
  the baseline on a whole pixel; then the baselines of all parts are on whole
  pixels too. The drawing pass of `kosmo-ui` does so for the control.
- `draws` lists the glyphs, the lines, the signs assembled from parts and the
  frames of empty places in the order in which they are drawn. Each but the
  frames has an `Ink`, for which the program has a color.
- `caret`, `hit`, `vertical`, `selection`, `boxes_of` and `origin_at` answer the
  questions of an editor, in the positions and origins of the source. [Cursors,
  selections and points](../../architecture.md#cursors-selections-and-points)
  states what each answers. The [result
  view](../framework/controls.md#the-selected-part) uses the last two for the ground
  of what is selected and for the step to the part beside it.
- `text` writes everything as text with integers alone, for goldens.

`fit` does the same for the formulas of a result in a width, such as a value and
its condition. It breaks each formula that is wider [into
lines](../../architecture.md#lines-of-a-long-formula), before the signs of
relations, sums and products in its outermost row. When a line is still too wide,
it sets all of them one step smaller. `Fitted` says whether they are smaller and
whether a line is too wide even then, so that the program scrolls to the side.
`caret`, `hit` and the other questions answer for the lines as they are drawn,
and `MathBoxes::breaks` counts how often a formula is broken.

`MathSizes::scaled` makes the three sizes from one with the percentages of the
font, and `MathSizes::new` takes three. Whoever has a font implements
`MathMetrics` for it, in the design units of the font; the documentation of the
trait says what each method gives. The crate documentation has a whole example
with a made-up font, which `cargo test` runs.

The result is the same on every machine, since the library computes in integers.

Run the library's tests from the repository root with:

```sh
cargo test --locked --manifest-path framework/Cargo.toml -p kosmo-math-layout
```

## After a change

Whoever edits a formula lays it out after every key. `layout` then takes the
`MathBoxes` from before the change as `previous` and computes only what is new
and what is around it: after a change of a digit deep in a formula that is the
digit, its row and each fraction, root or pair of brackets around it. The rest
keeps its shape and only moves. What gets into another slot, or into or out of a
pair of brackets, is not looked for and is laid out again with all in it. The
result is the same with and without `previous`.

- Two parts are the same when they have the same nodes. Their origins do not
  matter, so a character at the start of a line, which gives all others a new
  position, leaves them as they are.
- In a row, nodes are compared from both ends, so what is put in or taken out in
  the middle does not touch the rest. [Laying out
  again](../../architecture.md#laying-out-again) states the rules.
- After a change of the width alone, `fit` computes no shape again while the
  formula has the sizes that were asked for. What is set smaller is laid out in
  those sizes first each time, since it may fit now.
- `previous` can be the layout of any formula, also in other sizes; then less is
  the same, or nothing. It has to have the same metrics: after a change of the
  font, give none.
- `==` tells whether two layouts are the same, for a program that then has
  nothing to draw.

With the feature `call-probes`, which only the command line turns on,
`MathBoxes::work` counts the nodes that were looked at, those that were laid out
and the questions for a glyph.

## Limits

- A formula with more than 8,192 nodes, with more than 65,536 glyphs or with
  more than 64 levels is not laid out. `layout` says which limit it is. The
  result view and the read-only formula control then
  [leave parts of it out](presentation-tree.md#long-formulas), and show text when
  that does not help; the formula editing control shows a line of text.
- No length is larger than $2^{18}$ pixels. `layout` cuts what would be there, so
  metrics without sense do no harm. `fit` refuses a formula that reaches that to
  the right or down, since the parts beyond it would be drawn over each other.
- Nothing is broken inside a fraction, a root, brackets or bars, a script or a
  table, nor a long number or name.
- Large operators such as ∑ and accents are not drawn yet. The [table of the
  rules](../../architecture.md#rules) says how they will be.
- Letters are set as they are typed. There are no ligatures, and a character
  that the font lacks is drawn as the glyph for missing ones, which
  `missing_glyphs` counts.

## Requirements and their tests

The tests are in `framework/math-layout/`: unit tests in `src/tests/` and
integration tests in `tests/`. Their font is made up, with values that are easy
to add up.

1. Each rule of the table in the architecture is kept, one unit test for each,
   with its name. Tests: `src/tests/rules.rs`, and
   `each_rule_of_the_page_has_a_unit_test_with_its_name` in `tests/golden.rs`,
   which also names the two rules without one.
2. 48 formulas, with each kind of node that kosmo makes in two of them, have the
   same boxes as another implementation of the rules gave them, byte for byte.
   Tests: `tests/golden.rs`, `each_kind_of_node_is_in_two_formulas` among them.
3. Brackets, braces, bars and radical signs grow as the architecture says, each
   checked at 12 heights around the points where the glyph changes. Tests:
   `src/tests/heights.rs`.
4. Every position has one cursor, every point a closest one, and every node leads
   from its origin to its box and back. Tests: `tests/math_queries.rs`, over
   the 9,182 formulas of `1`, `x`, a minus sign, five operations, two roots, an
   absolute value and a piecewise value that nest up to three deep.
   `the_positions_of_typed_formulas_are_those_of_their_cursors` does so for the
   110,338 positions of as many formulas typed with their keys.
5. The limits hold and nothing beyond them fails in another way; a formula of the
   greatest depth is laid out, asked and compared on a stack of 256 KB. Tests:
   `src/tests/limits.rs`; `the_deepest_formula_needs_little_stack`,
   `queries_of_the_deepest_formulas_need_little_stack` and
   `the_deepest_formulas_need_little_stack_again`.
6. A layout after an earlier one is the same as one without it, and no more nodes
   are laid out than the slot of the change has and one for each node around it.
   This does not count what comes with a row: the signs in it that grow, and the
   rows and error marks in it that give way to their nodes.
   Tests: `tests/math_relayout.rs`, after each of the 10,606 changes of one leaf
   of the 2,906 formulas of these without roots, absolute values and piecewise
   values, after nodes are put in and taken out, and after each of
   the 48 formulas for each other one.
7. A formula in a width is broken only at the signs that the tree gives, each line
   takes the last one up to which it fits, and only what cannot be broken is too
   wide, after all formulas are set smaller. In the same sizes more width never
   needs more lines, checked for the 48 formulas in every width in whole pixels.
   One that reaches $2^{18}$ pixels is refused. Tests:
   `src/tests/break_lines.rs`, `line_breaking` in `src/tests/rules.rs`.
8. Eight formulas in a width have the boxes of their goldens: a sum of twelve
   terms in 2,400, 1,080 and 480 pixels, where it just fits, in one pixel less
   and in less than one number, a fraction that is set smaller, and a root that is
   too wide also then. Tests: `tests/golden.rs`,
   `each_width_shows_what_it_is_for` among them.
9. The questions of an editor are answered in a broken formula as in one line, by
   the line that the position is on. Tests: `tests/math_queries.rs`:
   `every_formula_that_is_broken_answers`, over the same 2,906 with a break at
   every sign, and `the_lines_of_a_broken_condition_are_next_to_each_other`.
10. An earlier layout in another width changes nothing but the work. Tests:
    `tests/math_relayout.rs`:
    `an_earlier_layout_in_another_width_changes_nothing`,
    `another_width_lays_nothing_out_again`.
