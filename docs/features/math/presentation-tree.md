# Presentation tree

The presentation tree of `kosmo-math-model` in the `framework/` workspace is
what a formula looks like in two dimensions, before it is laid out: fractions,
superscripts, roots, tables and signs, each with the part of the source that it
shows. It is made from a formula that is being edited, from a line of text or
from a result. Whatever draws formulas reads the tree and nothing else about
them. The character grid draws it in rows of characters.

The rules are in the architecture: [the kinds of nodes and their
origins](../../architecture.md#presentation-tree), [what a presentation may
rewrite](../../architecture.md#what-a-presentation-may-rewrite), [a number in
another notation](../../architecture.md#a-number-in-another-notation), [what a
long formula leaves out](../../architecture.md#what-a-long-formula-leaves-out),
[the display block of a
result](../../architecture.md#display-block-of-a-result) and
[the characters and the places of the
grid](../../architecture.md#character-grid).
The documentation of the module `presentation` states what holds for rows.

## Using it

`PresentationTree::of_structure` takes the items of an [editing
structure](two-dimensional-editing.md#storing-a-formula) with its templates, and
`PresentationTree::of_line` the characters of a line, both with the start symbol
that they are read from. `DisplayItem::parts` takes a result and gives a block of
characters with its tree for the value, one for its condition and one for its
assumptions.

| Source | Tree |
| --- | --- |
| The typed keys `1/`, a fraction without a denominator | A fraction with a hole below its line |
| The characters `sqrt(2)`, as they stay when the template is undone after the `(` | A name, two brackets and a number: only templates are drawn in two dimensions while you type |
| The template of a square root that holds `2` | A root |
| The line `(x + 1)/2` | A fraction, without the brackets, whose numerator still names them as its source |
| The line `1/`, which is not complete | One text |
| The value `-2/3` | A fraction of −2 and 3 |
| The value `(-1 + t)*(1 + t)`, a factorization | One text: values of this kind are only shown |
| The condition `and(x != 0, y != 0)` | Two conditions, one below the other |

`linear_text` writes a tree in one line, in the characters of the input.
`CharacterGrid::draw` draws it in ASCII or with the signs of mathematical
notation. The line `(x + 1)/2 <= pi`, read as a condition, in both:

```text
 x + 1             x + 1
------- <= pi     ─────── ≤ π
   2                 2
```

### Numbers in another notation

`DisplayItem::parts_in` takes a `NumberFormat`, a notation and a number of
significant digits, and gives the same parts as `DisplayItem::parts` with a value
that is an integer or a fraction written in that notation. `NumberFormat::write`
gives the digits and the power of ten alone. The value `1/3` with six digits:

| `NumberNotation` | Tree in linear text | `ResultPart::number`, in linear text |
| --- | --- | --- |
| `Fraction`, the default | `1/3` | `None` |
| `Decimal` | `~ 0.333333` | `0.333333`, rounded |
| `Scientific` | `~ 3.33333*10^(-1)` | `3.33333*10^(-1)`, rounded |
| `Engineering` | `~ 333.333*10^(-3)` | `333.333*10^(-3)`, rounded |

The sign ≈, `~` in linear text, is part of the tree of a rounded number, so
whoever draws the tree draws it. `ResultPart::number` gives the number that the
tree shows without that sign. Text that says the value in words takes it from
there, and has to say that it is rounded where `DecimalNumber::is_rounded` is
`true`. The block of the part has the exact text in every notation; that is what
to copy.

### Long formulas

`PresentationTree::shortened` gives the tree with parts of what is long left out,
and `shorten_value` does this for the value among the parts of a result, within
the nodes that its condition and its assumptions leave. `Shortened::omissions`
lists the places in reading order, each with its number of parts and what they
are. `Opened` holds what a reader opened: `open` with the name of a place shows
more there, and `close` takes the last step back. Nothing is computed again. The
names are those of one formula, so for the next one start with a new `Opened`.
A step that does not fit is not applied, and `Omission::is_full` says so. The
bounds do not know a display, so `Opened::refusing_last` takes back the step that
a program could not draw, and keeps the steps after it. `Opened::first` gives the
first steps alone, with which the program finds that step.

The sum of 41 terms that `(x + 1)^40` expands to, in its linear text, with
nothing opened and with its place opened once:

| Opened | Terms shown | The mark in the middle |
| --- | --- | --- |
| Nothing | The first 5 and the last 5 | `... (31 terms)` |
| Once | The first 10 and the last 10 | `... (21 terms)` |
| Twice | All 41 | None |

A formula that is one of many has less room than a result. For it
`PresentationTree::shortenings` gives the formula as `shortened` does with nothing
opened, and then up to three more, each with the limits halved once more.

`Shortened::with_notes` puts a badge behind each mark for whoever draws the tree,
since a layout and a grid draw only the sign of the mark.

### The part that an error is about

`PresentationTree::marked` takes the tree of an editing structure and a `Place`
in it, such as one that the [mapping of error
ranges](formula-conversion.md#error-ranges) gives, and puts an error mark around
the smallest part that shows the place. It is what the engine draws in the
colour of errors with a line below it. In $\frac{x}{\frac{1}{0}} + 2$:

| Place | What is marked |
| --- | --- |
| The item that is the inner fraction | $\frac{1}{0}$ |
| The `0` in its denominator | That digit |
| `+` and `2`, a part of a row | Both together |
| One digit of a number or one letter of a name | The whole number or name |
| The item of a superscript | The superscript with its base |
| A position between two items | What stands after it; at the end of a slot or of the line, what stands before it |
| The whole line, or a place that the formula does not have | Everything |

A mark is one level more. `marked` gives no tree when it would be nested deeper
than [the 512 levels of a tree](#limits), and the caller then draws the formula
without a mark.

### Lines

`PresentationTree::line_breaks` gives the signs before which a long formula may
go on in the next line: those of relations, sums and products in its outermost
row. The [architecture](../../architecture.md#lines-of-a-long-formula) states
which. The layout engine breaks lines there, and so does
`CharacterGrid::draw_lines`, which draws a tree like `CharacterGrid::draw` when
it fits. In 44 columns the sum above, with nothing opened and a note, is

```text
                2         3          4
1 + 40*x + 780*x  + 9880*x  + 91390*x

                            36         37
  + ... [31 terms] + 91390*x   + 9880*x

         38       39    40
  + 780*x   + 40*x   + x
```

### The parts of a formula

A reader who selects something in a formula goes through its parts. A part is what
one source names, which is a node, or a few nodes that show the same, such as a mark
with the note beside it. A node without a source is no part, and what is in it counts
for the part around it.

| Method of `PresentationTree` | What it gives for `(x + 1)/abs(y)` |
| --- | --- |
| `outermost_parts` | The whole formula |
| `parts_inside` | For the whole formula `(x + 1)` and `abs(y)`; for `abs(y)` the `y`, since the bars have no source; for `y` nothing |
| `part_outside` | For `y` the part `abs(y)` |
| `part_around` | For the characters `x +` the part `(x + 1)`, the smallest that shows both |

`ResultRange` names a part of a result: the value, the condition or the assumptions,
and the characters in it. The [result
view](../framework/controls.md#the-selected-part) uses these methods for its steps.

### Copying

`DisplayItem::copied` gives the copy of a whole result, and `DisplayItem::copied_part`
that of the part that a `ResultRange` names. A copy, `CopiedText`, has the characters
that kalyx wrote, all of them: neither what is left out nor how a number is shown
changes it. It says from which start symbol kalyx reads it by itself, when it does:

| What is copied | Text | Read from |
| --- | --- | --- |
| The whole value | With a line for its condition and one for its assumptions, when it has them | The start symbol of its [kind](formula-conversion.md#value-kinds), if it is one of the seven that are read back and has neither line |
| An operand of a value of these seven kinds, such as `(x + 1)` or `abs(y)` in `(x + 1)/abs(y)`, or the levels that a mark leaves out, when they are one operand | Its characters, with the brackets around it if they are in the part | The start symbol of its place: `field_input` for the first argument of `field_element`, `set_input` for a set in a set, and `input` for most |
| Any other part: a sign, the name of a function, the brackets with its arguments, the digits beside a mark, or what else a mark leaves out, such as terms, factors or digits | Its characters | None |
| A condition or a part of one, and the assumptions | Its characters | None |

In a value that is read from `input`, an operand goes back to its place in brackets,
which gives the same value again. Only the variable of `derivative` has no brackets
there, and neither has a set in a set or the first argument of `field_element`. A copy
that no line can hold, such as a text of more than 4,096 bytes, has no start symbol,
and no part has one of a value that is [cut](#limits).

## Limits

- Numbers have 3 to 30 significant digits. Repeating decimals have no notation of
  their own. The calculator [offers the
  notations](../desktop/calculator.md#how-numbers-are-shown), and the line-mode terminal
  shows the exact text.
- Only sums, products, numbers and nested parts are shortened. A long list of
  arguments, a long name and a number with a point are not. The [result
  view](../framework/controls.md#long-results) of the calculator opens the places
  and closes them; the line-mode terminal has no command for it.
- A tree has at most 65,536 nodes and 512 levels. A line of text that needs more
  is one text. An editing structure never has so many nodes; one that needs more
  levels, a chain of 256 superscripts, has no tree.
- A value, its condition and its assumptions have at most 65,536 bytes
  together, as in the [lines of a
  result](formula-conversion.md#what-a-result-shows). What is cut is one text.
- `of_line` reads characters only. A line that has
  [templates](two-dimensional-editing.md) is one text, with U+FFFD for each of
  them.
- A grid is drawn whole or not at all: when it needs more columns or rows than
  it is given, also in lines, there is none. What has no sign to break at, such
  as a wide fraction or a long number, stays in one line.
- A character outside ASCII in a piece of text is drawn as its code point.
- The [line-mode
  terminal](../desktop/line-mode-terminal.md#formulas-in-two-dimensions) draws
  the trees of results, in characters, and the
  [calculator](../desktop/calculator.md) those of its input line, of results and
  of the entries of its [history](../desktop/calculator.md#the-history-list), in
  the math font. It shows the entries with the [read-only formula
  control](../framework/controls.md#the-read-only-formula-control), which sets
  any tree in that font.

## Requirements

The tests are in `framework/math-model`, the unit tests in the `tests` modules
under `src/presentation/` (named here with their module, such as
`from_tree::tests::…`) and the integration tests in `tests/` (named with their
file), and in `tests/` of `framework/math-kalyx`, which computes the results
with kalyx 0.2.0.

1. There are 17 kinds of nodes. A node has one kind and one origin and keeps
   both, and it has at most 512 levels. Tests: `tests/presentation_tree.rs`:
   `there_are_seventeen_kinds_and_each_is_written_in_a_line`,
   `the_architecture_page_lists_the_same_kinds`, `a_node_keeps_its_one_origin`,
   `the_deepest_formula_of_an_editing_structure_is_a_tree`,
   `the_deepest_tree_needs_little_stack`.
2. The same line gives the same tree. The origins of the nodes lie inside that
   of the node around them and do not overlap, and no two nodes have the same.
   The root shows the whole line, and every character belongs to a node.
   Tests: `tests/presentation_tree.rs`:
   `every_formula_of_three_levels_is_written_back_from_its_origins`,
   `calls_and_conditions_are_written_back_from_their_origins`;
   `from_tree::tests::spaces_belong_to_the_node_around_them`.
3. Only `/`, `^`, `sqrt`, `rootn`, `abs` and `piecewise` are drawn as shapes.
   What looks like one of them keeps its sign or its name. Tests in
   `from_tree::tests`: `a_fraction_is_drawn_for_a_division_only`,
   `a_superscript_is_drawn_for_a_power_only`,
   `a_square_root_is_drawn_for_sqrt_only`,
   `a_root_with_a_degree_is_drawn_for_rootn_only`,
   `bars_are_drawn_for_abs_only`, `a_table_is_drawn_for_piecewise_only`.
4. A tree changes signs, drops brackets and adds brackets only where the table
   of rewritings says so. The lists of conditions and of assumptions of a
   result (10) are the only other changes. Tests in `from_tree::tests`:
   `signs_and_constants_change_their_characters_and_nothing_else`,
   `a_fraction_and_a_superscript_drop_one_pair_of_brackets`,
   `a_piecewise_base_gets_brackets_that_have_its_origin`,
   `connectives_stand_between_their_operands`,
   `the_terms_of_a_sum_and_the_factors_of_a_product_stand_in_one_row`.
5. A line that is not complete from its start symbol, one that has a template,
   and one whose tree would be too large or too deep are one text each, of all
   characters of the line. Tests in `from_tree::tests`:
   `a_line_that_is_not_complete_is_one_text`,
   `a_line_with_a_template_is_one_text`,
   `every_start_symbol_has_its_formulas`,
   `a_tree_has_at_most_as_many_nodes_as_a_display_text_has_bytes`,
   `a_formula_nests_as_deep_as_a_tree_may`.
6. The linear text of the tree of a line is read as the same formula. Tests:
   `tests/presentation_tree.rs`:
   `every_formula_of_three_levels_is_written_back_from_its_origins`,
   `every_small_formula_reads_back_as_what_it_shows`,
   `conditions_are_written_as_calls_without_the_added_brackets`,
   `a_piecewise_table_is_written_as_its_call`; what cannot be typed is not
   written as a formula: `what_cannot_be_typed_is_not_written_as_a_formula`.
7. A display block has one item for each character and gives back the
   characters of any of its items. It refuses a control character and a text of
   more than 65,536 bytes. Tests in `block::tests`:
   `a_text_is_read_by_the_parser_of_lines`,
   `a_character_that_cannot_be_seen_is_one_item_and_stays`,
   `a_control_character_is_an_error`, `a_text_has_at_most_65536_bytes`,
   `only_items_of_the_block_have_a_text`.
8. A result has a part for each of its lines, in their order and with the same
   text. Content that is no value has none. Tests in `result::tests`:
   `a_part_for_each_line_in_their_order`, `what_is_no_value_has_no_parts`,
   `the_parts_share_the_bytes_as_the_lines_do`,
   `a_value_is_whole_up_to_65536_bytes`, `a_character_is_not_cut_in_two`,
   `a_control_character_in_any_part_is_an_error`.
9. A value of one of the seven kinds that are read back has a structure, and a
   value of the other 16 kinds is one text. Every number, name and text of a
   tree is what the block has at its origin, but for the word `otherwise` of a
   piecewise value, which is not in the block. Tests:
   `tests/presented_results.rs`:
   `seven_kinds_have_a_structure_and_the_other_sixteen_are_a_text`,
   `a_value_is_drawn_as_it_is_written`, `a_set_is_read_as_a_set`,
   `a_value_with_semicolons_and_colons_is_one_text`,
   `a_value_too_long_to_be_read_back_has_a_structure`.
10. The conditions that an outermost `and` joins stand one below the other, and
    so do several assumptions. Tests:
    `result::tests::only_the_outermost_and_is_a_list`,
    `result::tests::a_condition_that_is_not_read_is_a_text`,
    `result::tests::each_assumption_is_a_text`; `tests/presented_results.rs`:
    `conditions_and_assumptions_stand_one_below_the_other`.
11. A grid has the frozen rows for each of 24 formulas in both character sets,
    and its signs and parts are those of the architecture page. Tests:
    `tests/character_grids.rs`:
    `twenty_four_formulas_are_drawn_as_they_were_written_down`,
    `the_signs_are_those_that_the_architecture_page_lists`,
    `the_parts_are_those_that_the_architecture_page_lists`;
    `cells::tests::a_typed_sign_is_drawn_as_it_is_typed`,
    `cells::tests::signs_are_parted_from_what_stands_beside_them_only`,
    `cells::tests::a_bracket_is_as_tall_as_what_it_encloses`,
    `cells::tests::what_follows_a_piecewise_value_is_parted_from_its_conditions`,
    `cells::tests::what_follows_a_marked_piecewise_value_or_one_in_a_subscript_is_parted_too`,
    `cells::tests::a_table_with_an_odd_number_of_rows_has_the_baseline_of_the_middle_one`,
    `cells::tests::conditions_are_parted_by_a_blank_row_when_one_of_them_is_tall`,
    `cells::tests::a_fraction_keeps_its_line_beside_other_parts`,
    `cells::tests::a_degree_stands_beside_the_hook_and_reaches_above_the_root`.
12. Every row of a grid has as many characters as the grid has columns, and a
    grid in ASCII has only printable characters of ASCII. A tree that needs more
    columns or rows than it is given is not drawn. Tests:
    `tests/character_grids.rs`: `every_formula_of_three_levels_fills_its_grid`;
    `cells::tests::a_grid_of_exactly_the_size_is_drawn_and_a_larger_one_is_not`,
    `cells::tests::what_draws_nothing_has_no_rows`,
    `cells::tests::a_character_outside_ascii_is_shown_by_its_code_point`.
13. The deepest tree is drawn in a thread with a stack of 1 MB. Test:
    `tests/character_grids.rs`:
    `the_deepest_tree_is_drawn_in_a_thread_with_a_stack_of_one_megabyte`.
14. The line of a real or complex algebraic number, of a set, of a number field
    or of an element of one can be typed again without its beginning: it is read
    from the start symbol of its kind, and kalyx takes it for the same value and
    writes the same text. Test: `tests/presented_results.rs`:
    `a_line_typed_again_is_the_same_value_with_the_same_text`.
15. A value of the 16 kinds that are only shown is one row in both character
    sets and is not read back. Test: `tests/presented_results.rs`:
    `a_kind_that_is_only_shown_is_one_row_and_is_not_read_back`.
16. The tree of an editing structure has one node for each block, each part that
    was typed and each operation, but for those that stand in the row around
    them, and it draws every item once and every hole at its position and in the
    order of the [holes of the line](one-line-editing.md#holes). For a complete
    formula of templates its nodes are those of the tree of its linear text, but
    for brackets. Tests: `tests/presentation_tree.rs`:
    `each_part_of_a_typed_formula_has_one_node_and_the_nodes_of_its_text`, over
    9,182 formulas typed with their keys, and
    `the_tree_of_an_unfinished_formula_shows_all_that_was_typed_and_every_hole`,
    over what is there after each of their keys and over lines that cannot be
    read, from three start symbols; in `edit::tests`:
    `a_slot_is_a_block_of_its_own`,
    `a_function_with_a_template_is_drawn_as_its_shape`,
    `a_superscript_covers_its_base_and_what_stands_between`,
    `a_base_with_two_dimensions_gets_brackets_that_are_only_drawn`,
    `operations_of_one_kind_stand_in_one_row`,
    `names_and_relations_are_drawn_as_they_were_typed`,
    `a_pair_of_brackets_is_a_row_of_what_it_holds`,
    `a_left_bracket_alone_does_not_grow_and_its_hole_ends_the_block`,
    `holes_stand_where_something_is_missing`,
    `what_cannot_be_read_is_drawn_where_it_stands`,
    `a_formula_with_too_many_superscripts_in_a_chain_has_no_tree`.
17. A sum, a product, a number and a nested formula are whole up to their limit
    and shortened with one part more. The number beside a mark is that of the
    parts that its origin holds, also for what kalyx computes. The same tree
    gives the same omissions. Tests in `elide::tests`:
    `a_sum_of_more_than_twenty_terms_shows_five_at_each_end`,
    `a_product_of_more_than_twenty_factors_shows_five_at_each_end`,
    `a_number_of_more_than_forty_digits_shows_ten_at_each_end`,
    `a_formula_of_more_than_sixteen_levels_shows_the_outer_eight`,
    `only_brackets_that_are_typed_count_as_a_level`,
    `a_part_that_is_left_out_is_not_looked_into`,
    `a_sum_ends_at_a_relation_in_the_same_row`,
    `every_kind_of_node_keeps_its_children`; `tests/presented_results.rs`:
    `a_long_value_shows_its_ends_and_the_number_of_what_is_left_out`.
18. No condition and no assumption is shortened, and the levels of a condition
    do not count towards the 16 of its value. Tests:
    `elide::tests::a_condition_beside_a_value_is_never_left_out`,
    `elide::tests::a_condition_does_not_make_its_value_too_deep`,
    `result::tests::only_the_value_is_shortened`,
    `result::tests::a_state_and_an_error_have_nothing_to_shorten`.
19. Each step that opens a place shows more there and closing goes back step by
    step. With every place opened the tree is that of the whole formula. Tests
    in `elide::tests`: `each_step_doubles_what_is_shown`,
    `closing_goes_back_step_by_step`,
    `a_formula_that_is_opened_everywhere_is_the_whole_one`,
    `a_note_stands_behind_each_mark`.
20. What is shown stays within the bounds: less is shown of a formula that is
    beyond them, and a step that does not fit is not taken and is marked, while
    other places can still be opened. Tests in `elide::tests`:
    `less_is_shown_when_the_formula_is_beyond_the_bounds`,
    `a_formula_is_shown_with_more_and_more_left_out`,
    `the_note_beside_each_mark_counts_too`,
    `as_little_as_four_parts_and_two_levels_are_shown`,
    `less_is_shown_when_the_characters_are_too_many`,
    `less_is_shown_when_signs_nest_too_deep_for_a_layout`,
    `a_sum_that_nearly_fills_a_display_text_is_shown_within_the_bounds`,
    `a_formula_never_nests_deeper_than_the_bounds`,
    `a_step_that_does_not_fit_leaves_the_other_places_to_open`,
    `a_number_that_is_opened_makes_no_room_for_a_step_before_it`,
    `a_step_that_is_too_large_where_the_formula_is_shown_is_refused`,
    `a_place_with_a_refused_step_stays_open_when_another_step_does_not_fit`,
    `a_step_beyond_the_bounds_is_not_the_one_to_refuse`;
    `result::tests::the_condition_takes_its_nodes_first`.
21. A formula has the same places to break at in the engine and in a grid: the
    infix signs of relations, sums and products of the outermost row, and none
    in brackets or in any other node. Tests in `line_breaks::tests`:
    `a_line_ends_before_the_signs_of_the_outermost_row`,
    `each_condition_of_a_list_has_lines_of_its_own`,
    `every_infix_sign_starts_a_line_or_none`.
22. A grid that fits is the same with and without lines. In one that is broken
    no row is wider than the columns, each line ends before the last sign up to
    which it fits, and the next starts with that sign two columns to the right.
    Tests in `cells::tests`:
    `a_line_takes_the_last_sign_that_it_has_room_for`,
    `a_broken_line_is_drawn_as_that_part_of_the_whole_line`,
    `more_columns_never_need_more_lines`, `tall_lines_are_parted_by_a_blank_row`,
    `a_condition_that_is_too_wide_is_broken_by_itself`,
    `lines_that_are_too_many_are_not_drawn`.
23. The mark of an error is one mark around the smallest part of the formula that
    shows the place of the error, and the tree is otherwise the same. This holds
    for each of the 5,923 items of the formulas that the tests of the trees
    share. Tests in `mark::tests`:
    `a_fragment_is_marked_by_the_smallest_part_that_shows_it`,
    `a_position_marks_what_stands_after_it_and_at_the_end_what_stands_before_it`,
    `the_whole_line_and_a_place_that_is_not_there_mark_everything`,
    `every_item_of_a_formula_can_be_marked`,
    `a_mark_that_makes_a_tree_too_deep_is_not_made`.
24. Going from the outermost parts of a formula into each part and back comes once
    to every source that its nodes have, also where several nodes show the same. (In a
    line that is still being typed, such as `sin(`, the missing operand and the missing
    bracket have one source and are not beside each other, so it comes there twice.) A
    range has the smallest part that shows all of it, and a part that is left out is
    in that of its mark. Tests in `places::tests`:
    `the_parts_of_a_formula_are_what_its_nodes_show`,
    `a_piecewise_value_has_its_cells_as_parts_row_by_row`,
    `nodes_that_show_the_same_are_one_part`, `a_frame_around_a_formula_is_no_part`,
    `a_range_has_the_innermost_part_that_shows_it`,
    `a_mark_is_the_part_around_what_it_leaves_out`,
    `every_part_of_many_formulas_is_reached_once`.
25. A number in another notation has the digits of a long division, rounded to
    nearest with ties to even, for each of the 12,232 fractions up to 1 with a
    denominator up to 200 with 3, 6 and 10 digits, for numbers from 10⁻¹¹ to
    10¹² of both signs and for integers of 4,096 bits and of 4,096 decimal
    digits. Tests: `tests/number_format.rs`:
    `fractions_with_three_digits_are_those_of_a_long_division`,
    `fractions_with_six_digits_are_those_of_a_long_division`,
    `fractions_with_ten_digits_are_those_of_a_long_division`,
    `numbers_of_every_size_are_those_of_a_long_division`,
    `a_carry_adds_a_digit_as_in_a_long_division`,
    `an_integer_of_4096_bits`, `an_integer_of_4096_decimal_digits`; in
    `number_format::tests`:
    `a_tie_goes_to_the_even_digit`, `a_carry_can_add_a_digit`,
    `a_negative_number_is_rounded_like_a_positive_one`,
    `zero_is_zero_in_every_notation`, `an_integer_is_whole_in_a_decimal`,
    `all_digits_before_the_point_are_written_in_a_decimal`,
    `a_small_number_has_a_power_of_ten_in_a_decimal`, `the_longest_numbers`.
26. A rounded number stands after ≈ and one that fits its digits does not. Tests:
    `number_format::tests::a_number_that_fits_the_digits_is_exact`,
    `number_format::tests::any_other_number_is_rounded_and_keeps_its_zeros`,
    `presentation::number::tests::a_rounded_number_stands_after_its_sign`.
27. Only a value that is a number is written in another notation, one node of it
    has the origin of the exact text, and the text of the block stays. Tests in
    `presentation::number::tests`:
    `only_a_value_that_is_a_number_is_written_in_another_notation`,
    `one_node_has_the_origin_of_the_whole_number`,
    `a_condition_stays_beside_a_number`, `the_beginning_of_a_number_is_none`,
    `an_exact_text_is_read_as_before`,
    `digits_are_left_out_of_a_long_number_after_it_is_written`;
    `number_format::tests::a_text_that_is_no_number_stays`.
28. A copy of a value or of an operand in it has the characters that kalyx wrote,
    and kalyx alone reads them as the same value or operand. This holds for two values
    of each kind that is read back, for 26 listed parts of these and three more values,
    and for every other part of them that is a formula. In the values that are read from
    `input`, the parts go back to their places in brackets, 17 of the 26 among them; a
    copy that is cut in the middle of an operand fails it. The other 16 kinds, values
    with a condition, digits and the mark of a sum or a number are text, and the mark of
    many levels is a formula when it leaves out one operand. Of the values in the two
    [replay corpora](formula-conversion.md#requirements), 7 of 211 and 1 of 428 have a
    copy of more than 4,096 bytes. Tests in `copy::tests`:
    `an_operand_is_a_formula_with_and_without_its_brackets`,
    `a_part_is_read_from_the_start_symbol_of_its_place`,
    `a_condition_and_a_binding_are_text`, `the_whole_value_is_the_whole_result`,
    `what_is_not_there_has_no_copy`, `a_text_that_is_cut_on_the_screen_is_copied_whole`,
    `a_formula_that_no_line_can_hold_is_text`; in `framework/math-kalyx`,
    `tests/copied_parts.rs`:
    `a_value_of_a_kind_that_is_read_back_is_a_formula_of_its_kind`,
    `a_part_of_a_value_is_a_formula_that_goes_back_to_its_place`,
    `a_part_that_cuts_an_operand_is_found_out`,
    `every_part_that_is_a_formula_goes_back_to_its_place`,
    `a_value_that_is_only_shown_is_text`,
    `a_value_under_a_condition_is_copied_with_it_as_text`,
    `a_mark_and_the_digits_beside_one_are_text`,
    `a_mark_of_many_levels_is_the_formula_that_it_leaves_out`,
    `few_values_of_the_replay_corpora_are_too_long_to_copy`; in
    `framework/math-controls`, `tests/result_selection.rs`:
    `what_is_left_out_of_a_result_is_in_its_copy`.
