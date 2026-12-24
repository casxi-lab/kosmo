# Test data of the math model

`operation-trees.tsv` holds lines with their state, their holes or their first
invalid part, and their operation tree, written by hand from the rules in
[one-line editing](../../../../docs/features/math/one-line-editing.md).
`tests/operation_trees.rs` reads it. Its columns:

| Column | Content |
| --- | --- |
| `start` | The start symbol: `input`, `condition`, `binding`, `set`, `field` or `element` |
| `line` | The line, spaces included; it may be empty |
| `state` | `complete`, `incomplete` or `invalid` |
| `place` | Every hole as `kind@position`, the invalid part as `kind@from..to`, or `-` |
| `tree` | The tree, as below |

In the tree a number, a name and a call are written as they are, the arguments
of a call in square brackets. `(+ a b)` is a binary operation, a comparison or
a binding, `(- a)` a unary minus and `(group a)` a pair of brackets. `_` is a
missing operand and `(_ a b)` what misses between two parts; a malformed number
is `?`. After the tree, `?from..to` gives each character that stays outside it.

`character-grids-ascii.txt` and `character-grids-unicode.txt` hold 24 formulas
as the [character grid](../../../../docs/architecture.md#character-grid) draws
them, one file for each character set: `input` is a line, `condition` the
condition of a result, and `nodes` a tree that the test makes itself. They are
written down from the rules on that page and not copied from what the program
draws. `tests/character_grids.rs` compares them.
