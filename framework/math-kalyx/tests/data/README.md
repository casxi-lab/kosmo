# Test data

`r02.tsv` is a byte-for-byte copy of the answer vectors of kalyx 0.2.0, the
version of kalyx that this crate depends on:

| | |
| --- | --- |
| Source | the package `kalyx` 0.2.0 on crates.io, the file `vectors/r02.tsv` in it |
| SHA-256 | `102053fe9f632f8da7f20d9fa1467a425d011e96a8a11de572737b8cd6fb8102` |
| License | MIT, Copyright (c) 2026 The casξ Authors, the same as kosmo's |

kalyx's `vectors/README.md` describes the format: seven tab-separated
columns, `id`, `operation`, `variable`, `input`, `result`, `answer` and
`limits`, with a header row. The read-back tests in `tests/read_back.rs` take
the answers of the cases whose result is `ok`, read them back into lines,
convert those lines and compare the terms that kalyx 0.2.0 reads from both
texts. The display tests in `tests/displayed_values.rs` compute the value
lines of the same cases and compare the terms of their display texts with
the answers. Both read the file through `tests/support/mod.rs` with
`include_str!`, so the tests need no package other than kalyx.

The tests check, by term, that each `ok` answer of the copy that fits one
insertion is what the kalyx version in `framework/Cargo.lock` computes for
its input, but not that the copy is byte for byte that version's file, nor
its error cases. A change that moves kosmo to another kalyx version replaces
the copy with the file of that version's package and updates the SHA-256
here.

`operation-index-0.2.0.txt` is a byte-for-byte copy of the index of the 65
operations in kalyx's contract, with the two lines of its table header:

| | |
| --- | --- |
| Source | the package `kalyx` 0.2.0 on crates.io, the lines 446 to 512 of the file `docs/components/command/contract.md` in it |
| SHA-256 | `ae50e650fc4f6c4f5408968ec02f63d6760213498783b7b577d9427f69d182c3`, of these lines |
| License | MIT, Copyright (c) 2026 The casξ Authors, the same as kosmo's |

`tests/catalog.rs` compares the names in it, in order, with those of the
table of operations in `kosmo-math-controls`, and tries every word that the
signatures write as code as a role of each operation. The links in the copy
lead to other files of kalyx's package. No test compares the copy with that
package. A change that moves kosmo to another kalyx version replaces it with
the index of that version, under a name with that version, and updates the
line numbers and the SHA-256 here.

`long-value.txt` is the expected rendering of the long value in
`tests/bounded_display.rs`, followed by a line feed. Under the raised limits
of that test, kalyx 0.2.0 computes `expand x (x+1)^600` and writes a value
line of 82,971 bytes. Its display text of 82,958 bytes is longer than the
bound, so the rendering as the current result keeps the first 65,536 bytes
and ends in ` ... (82958 bytes)`, 65,584 bytes in all. The file is written
from the line that kalyx's own program writes, not by kosmo's code. Where
`kalyx` is the program that `cargo install --locked kalyx@0.2.0` installs,
these commands, run in this directory, write it under the limits of the
test:

```sh
limits='max_output_bytes=1000000;max_work=1000000000'
limits="$limits;max_storage_bytes=100000000;max_nodes=10000000"
kalyx --limits "$limits" expand x '(x+1)^600' | cut -f5 | tr -d '\n' > text
{ printf 'value (source 0, settings 0): '; head -c 65536 text
  printf ' ... (%d bytes)\n' "$(wc -c < text)"; } > long-value.txt
rm text
```

Without its final line feed, the file's SHA-256 is
`cfb287d1b4c5e6e0c5ad47510c1ed30f141d445c43c0f3d730edadba12debe45`. The test
compares the rendering with the whole file. A change that moves kosmo to
another kalyx version, or changes the bound or how a cut text ends, rewrites
the file.

`replay-0.1.0.tsv` and `replay-0.2.0.tsv` are frozen corpora: inputs and what
the kalyx version in the name made of each of them, written while kosmo
locked that version. `tests/replay.rs` runs every input again on the locked
kalyx, so moving to a later version cannot change an old result unseen. No
build holds two versions of kalyx, so the files are never written again; the
test states their SHA-256. `replay-0.1.0.tsv` has 479 inputs. It has a header
row and these tab-separated columns:

| Column | Holds |
| --- | --- |
| `id` | The source of the input and its name there, as the next table lists them |
| `line` | The line as typed, or `-` when kosmo does not convert such a line and the text goes to kalyx as it is |
| `operation`, `variable`, `text`, `limits` | The request, in the form of a line of input of kalyx's own program; a limit that `limits` does not name is the default of kalyx 0.1.0, which the test writes out |
| `term` | The display text of the term that the text reads as, or `-` when it reads as none; both under limits far above the defaults, so that the limits of a request show in its output only |
| `reuse` | For a value, whether its display text reads back into a line whose text reads as the same term: `same`, or `too-long` when it is longer than one insertion; otherwise `-` |
| `output` | The output line with the versions 0, without its line feed. Its own fields are separated by tabs too, so this column is the rest of the row |

| Rows | Inputs |
| --- | --- |
| `r02/`, 58 | The answer vectors, by their `id`, with their operation, variable and limits |
| `complete/`, 69 | The lines, readings and misreadings that `tests/complete_inputs.rs` had when the corpus was frozen, each once, in order, except that `pi(x)`, `2*i`, `-undefined` and `f(x)` come last |
| `span/`, 14 | The lines that `tests/error_spans.rs` had when the corpus was frozen, evaluated as that test does, in order |
| `random/`, 300 | The first lines of the generator of complete lines in `tests/random_lines.rs`, from its first seed |
| `limits/`, 13 | Nine values within kalyx's default limits, most of them near one by the count of kalyx 0.1.0 or of 0.2.0, which charges some of the same work differently, and four inputs above the default `max_integer_bits` |
| `names/`, 20 | Calls of functions and uses of constants that kalyx 0.1.0 rejects and a later version may know, a reserved name as the variable, and names such as `sin` and `true` as ordinary symbols |
| `signs/`, 5 | Comparison signs and a comma, which kosmo did not type when the corpus was frozen and kalyx 0.1.0 does not read |

A text of `complete/` or `random/` without a symbol is evaluated. One with
symbols is expanded and differentiated in its first symbol, a random line
only expanded in an even row and only differentiated in an odd one. No row
holds an input that kalyx 0.1.0 itself ended at `max_work` or
`max_storage_bytes`, or a value that did not fit its limits, so for such an
input the replay does not show which limit a later version reports.

The columns `term` and `reuse` come from the library; the output lines are
those that kalyx's own program writes too. Where `kalyx` is the program that
`cargo install --locked kalyx@0.1.0` installs, these commands, run in this
directory, print nothing:

```sh
tail -n +2 replay-0.1.0.tsv | cut -f9- > expected
tail -n +2 replay-0.1.0.tsv | cut -f3-6 | kalyx | cmp - expected
rm expected
```

`replay-0.2.0.tsv` has 602 inputs. It has the same columns and two more,
`operands` and `typed`, and three of them hold more:

| Column | Holds |
| --- | --- |
| `line` | As above. The line is read from the start symbol of its operation: a condition for `ineq` and the operations `rel-…`, a set for `interval`, `contains` and the operations `set…`, and a value for the others |
| `operation`, `variable`, `text`, `limits`, `operands` | The request. The operands stand after the limits, each as `role=text` with a `;` between two of them; a `\` or a `;` in a text has a `\` before it |
| `typed` | What typing the text one character after the other gave: `complete`, the holes or the invalid part of the line, or the first rejection and how many characters came before it |
| `term` | The display text of what the text reads as: a term, a condition or a set, as for `line` |
| `reuse` | For a value of one of the seven kinds that are read back, whether its text gives the same value again, as above; otherwise `-` |
| `output` | The output line, or `-` for a value whose line does not fit the limits of the request, so that kalyx writes none |

| Rows | Inputs |
| --- | --- |
| `kinds/`, 59 | Values of all 23 kinds, and more than one of a kind where its text has several forms, as an empty list of roots |
| `operations/`, 65 | Each operation that no row above has, and others with more operands or another form of answer |
| `errors/`, 50 | Requests that end in an error: in the input, in an operand or in a step inside the request, with a range or without |
| `states/`, 2 | A polynomial whose factors kalyx does not find, with a `max_work` that is large enough for it to say so, and with that of kosmo |
| `functions/`, 75 | The functions and constants, their special values, exact arithmetic and the canonical form |
| `conditions/`, 32 | Answers of the operations on functions with their conditions and assumptions, some of which a later version may correct |
| `cancelled/`, 62 | Parts of an expression that are multiplied by 0, raised to the power 0 or subtracted from themselves, among them a `piecewise`, a `substitute` and a `derivative` with a negative power inside, and values put in for a symbol inside a `defined`; a later version may correct their results |
| `names/`, 16 | Symbols without a value as operands, and names that a later version may read in another way |
| `limits/`, 80 | Requests on both sides of a limit: of `max_work` as kosmo and as kalyx set it, of the work that a value and that its line need, and of each other limit |
| `typed/`, 31 | Lines as a user types them, with numbers that conversion rewrites |
| `random/`, 130 | The first lines of the generator in `tests/typed_lines.rs`, from its seed: 90 values that hold more than a number or a name, 30 conditions and 10 bindings |

Together they have every kind of output line, every kind of value, every one of
the 65 operations and every role of an operand of kalyx 0.2.0, and the 11
kinds of errors that a request can give. kosmo submits 12 of the operations,
which run as its jobs; the others go to kalyx itself.

The column `limits` names the `max_work` of a request, 1,000,000 in most rows:
the default of kosmo when the corpus was frozen, under which a user gets these
lines. In the rows `limits/` it also names a smaller number, or is `-` for the
defaults of kalyx 0.2.0, which are those of kalyx 0.1.0. A limit that `limits`
does not name has that default in both corpora. The test writes the defaults
out, so both versions answer the same request whatever the defaults of kosmo
and of kalyx become.

The program of kalyx 0.2.0 reads no operands. Where `kalyx` is the program that
`cargo install --locked kalyx@0.2.0` installs, these commands, run in this
directory, print nothing: they compare the rows without operands and with a
line.

```sh
tail -n +2 replay-0.2.0.tsv | awk -F '\t' '$7 == "" && $11 != "-"' > rows
cut -f11- rows > expected
cut -f3-6 rows | kalyx | cmp - expected
rm rows expected
```

`replay-0.1.0-differences.tsv` and `replay-0.2.0-differences.tsv` list every
input whose output line on the locked kalyx is not the frozen one, byte for
byte, one row each: the `id`, both output lines with each backslash written
`\\` and each tab `\t`, and the place in the contract of the locked kalyx that
states the change. An output of `-` says that the value does not fit the
limits of its request, so that kalyx writes no line. The test fails for a
change that is not listed and for a row that lists none. It accepts no row for
a text that reads as another term, condition or set or as none, for an old
value that no longer reads back as itself, or for a value that became another
value, a state or an error other than a resource limit. The condition and the
assumptions of an answer are not part of its value, so a change of them is
listed. Rows of two corpora can share an `id`, so the test names the kalyx
version of the corpus before it. With kalyx 0.2.0 the first table has 109
rows: 103 inputs that kalyx 0.1.0 answered with an error, and 6 values that no
longer fit the limits of their requests. The second has none, since kalyx
0.2.0 wrote its corpus.

kosmo's own default limits allow more work than those of the first corpus.
Another test runs, under those limits, the inputs of that corpus that had a
value: all give the old value again except its `limits/07`, whose integers are
too long.

A change that moves kosmo to another kalyx version is made in two steps.
First, with the old version still locked, it freezes a corpus of the inputs
that the old version reads and that no earlier corpus holds with a value, and
of inputs that it answers with an error. The file
`framework/target/tmp/replay-inputs.tsv` takes the header row of
`replay-0.2.0.tsv` and one row for each of these inputs, with `-` in the last
four columns. This command, run in `framework`, writes the same rows with all
columns to `replay.tsv` beside it, with `-` for a line that kosmo does not
convert:

```sh
cargo test --locked -p kosmo-math-kalyx --test replay -- --ignored --exact write_corpus
```

It becomes `replay-<old version>.tsv` here, with a table of differences that
has only its header row. `tests/replay.rs` then names both files, with the
digest of the corpus and its rows by source; until it does, the new corpus is
not replayed. A request whose row names no limit has the defaults that the
test writes out. Second, with the new version locked, the change lists the
differences of every corpus. No entry excuses a value that the new version
corrects, so the change also says in the test which corrections it accepts,
each with the place that announces it. `each_corpus_is_the_frozen_file` also
compares the defaults written out with those of the locked kalyx. When the
new version has others, that comparison goes and the defaults written out
stay, so that the old requests do not change; a limit that the new version
adds is written out with them.
