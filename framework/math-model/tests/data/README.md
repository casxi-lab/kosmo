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

`template-cases.tsv` holds what each operation makes of a formula with
[templates](../../../../docs/features/math/two-dimensional-editing.md) at each
place. The rows are written down from the rules on that page and not copied from
what the program does. The unit tests in `src/linear_text/` read the rows with
the actions `display` and `convert`, and those with the action `read` that start
from an empty line. They also write out the formulas before and after the action
of every row. Those in `src/buffer/templates/` read all rows but
those with `display` and `convert`, and the arrow keys walk through the formulas
before and after the action of every row. Its columns:

| Column | Content |
| --- | --- |
| `case` | The name of the row |
| `before` | The formula with its cursor and its selection |
| `action` | What is done: a key or a command (`type /`, `name (`, which is a typed `(` and then what completes the function, `backspace`, `delete`, `left`, `extend right`, `next hole`), an insertion (`insert fraction`, `insert sqrt`, `fragment x+1`), reading a text into templates (`read 1/2`), or writing the formula (`display`, `convert`) |
| `after` | The formula afterwards, or its text; `-` when there is no text |
| `outcome` | `edit` when the content changes, `edit2` when it does so twice, `move` when only the cursor or the selection does, `none` when nothing does, `rejected` when the edit is rejected or the formula is not converted, and `text` for a text |

In a formula `{a|b}` is a fraction, `[a]` a superscript, `{sqrt:a}` a square
root, `{rootn:a|n}` the `n`th root of `a`, `{abs:a}` an absolute value and
`{piecewise:c|a|b}` a value that is `a` where `c` holds and else `b`. `@` is the
cursor and `#` the other end of a selection. `deep(n)` is the cursor in `n`
numerators, one in the other, and `mixed(n)` the cursor in `n` levels that are a
bracket, a minus sign, a numerator and an exponent in turn; a second argument
stands in the place of the cursor. Every other character stands for itself.
