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

`replay-0.1.0.tsv` is a frozen corpus: 479 inputs and what kalyx 0.1.0 made
of each of them, written while kosmo locked that version. `tests/replay.rs`
runs every input again on the locked kalyx, so moving to a later version
cannot change an old result unseen. No build holds two versions of kalyx, so
the file is never written again; the test states its SHA-256. It has a header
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

`replay-0.1.0-differences.tsv` lists every input whose output line on the
locked kalyx is not the frozen one, byte for byte, one row each: the `id`,
both output lines with each backslash written `\\` and each tab `\t`, and the
place in the contract of the locked kalyx that states the change. An output
of `-` says that the value does not fit the limits of its request, so that
kalyx writes no line. The test fails for a change that is not listed and for
a row that lists none. It accepts no row for a text that reads as another
term or as none, for an old value that no longer reads back as itself, or for
a value that became another value or an error other than a resource limit.
With kalyx 0.2.0 the table has 109 rows: 103 inputs that kalyx 0.1.0 answered
with an error, and 6 values that no longer fit the limits of their requests.

The requests of a corpus keep the default limits of its kalyx version, so that
both versions answer the same request. kosmo's own default limits allow more
work. Another test runs, under those limits, the inputs that had a value: all
give the old value again except `limits/07`, whose integers are too long.

A change that moves kosmo to another kalyx version is made in two steps.
First, with the old version still locked, it freezes a corpus of the inputs
that the old version reads and that no earlier corpus holds with a value. The
file `framework/target/tmp/replay-inputs.tsv` takes the header row and one
row for each of these inputs, with `-` in the last three columns. This
command, run in `framework`, writes the same rows with all columns to
`replay.tsv` beside it:

```sh
cargo test --locked -p kosmo-math-kalyx --test replay -- --ignored --exact write_corpus
```

It becomes `replay-<old version>.tsv` here, with a table of differences that
has only its header row. `tests/replay.rs` then names both files, with the
digest of the corpus, its rows by source and the limits of the requests that
name none; until it does, the new corpus is not replayed. Second, with the
new version locked, the change lists the differences of every corpus.
