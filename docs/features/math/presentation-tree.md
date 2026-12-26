# Presentation tree

The presentation tree of `kosmo-math-model` in the `framework/` workspace is
what a formula looks like in two dimensions, before it is laid out: fractions,
superscripts, roots, tables and signs, each with the part of the source that it
shows. It is made from a formula that is being edited, from a line of text or
from a result. Whatever draws formulas
reads the tree and nothing else about them. The character grid draws it in rows
of characters.

The rules are in the architecture: [the kinds of nodes and their
origins](../../architecture.md#presentation-tree), [what a presentation may
rewrite](../../architecture.md#what-a-presentation-may-rewrite), [the display
block of a result](../../architecture.md#display-block-of-a-result) and [the
characters and the places of the grid](../../architecture.md#character-grid).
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
| The typed characters `sqrt(2)` | A name, two brackets and a number: only templates are drawn in two dimensions while you type |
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

## Limits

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
  it is given, there is none. It is never broken into lines.
- A character outside ASCII in a piece of text is drawn as its code point.
- The programs draw the trees of results only: the [line-mode
  terminal](../desktop/line-mode-terminal.md#formulas-in-two-dimensions) in
  characters and the [calculator](../desktop/calculator.md#results) in the math
  font. No program uses the [read-only formula
  control](../framework/controls.md#the-read-only-formula-control), which sets
  any tree in the math font, or the trees of editing structures, which the
  [formula editing control](../framework/controls.md#in-two-dimensions) sets.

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
16. The tree of an editing structure has one node for each block, each part
    that was typed and each operation, but for those that stand in the row
    around them, and it draws every item once and every hole at its position and
    in the order of the [holes of the
    line](one-line-editing.md#holes). For a complete formula of
    fractions and superscripts its nodes are those of the tree of its linear
    text, but for brackets. Tests: `tests/presentation_tree.rs`:
    `each_part_of_a_typed_formula_has_one_node_and_the_nodes_of_its_text`, over
    2,906 formulas typed with their keys, and
    `the_tree_of_an_unfinished_formula_shows_all_that_was_typed_and_every_hole`,
    over what is there after each of their keys and over lines that cannot be
    read, from three start symbols; in `edit::tests`:
    `a_slot_is_a_block_of_its_own`,
    `a_superscript_covers_its_base_and_what_stands_between`,
    `a_base_with_two_dimensions_gets_brackets_that_are_only_drawn`,
    `operations_of_one_kind_stand_in_one_row`,
    `names_and_relations_are_drawn_as_they_were_typed`,
    `a_pair_of_brackets_is_a_row_of_what_it_holds`,
    `a_left_bracket_alone_does_not_grow_and_its_hole_ends_the_block`,
    `holes_stand_where_something_is_missing`,
    `what_cannot_be_read_is_drawn_where_it_stands`,
    `a_formula_with_too_many_superscripts_in_a_chain_has_no_tree`.
