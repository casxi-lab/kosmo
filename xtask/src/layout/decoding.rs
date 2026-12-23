//! Decoding without allocation: no Rust file under the `src/` of
//! `kosmo-proto`, which decodes the frames of the display protocol, names
//! the crates `alloc` and `std`, a type or macro of theirs that allocates, or
//! a method that may allocate. Encoding and unit tests lie in the same files
//! and follow the same rule. Two parts of `src/lib.rs` are exempt: the
//! statement `extern crate alloc;` and the function `encode_message_vec`,
//! which encodes a message into a new `Vec` and which no other code of the
//! crate names.
//!
//! The check reads tokens, so comments and strings never match, while the
//! bodies and arguments of macros do, and a raw identifier counts without its
//! `r#`. It reads names, not what they mean: a name counts wherever it
//! stands, so no rename, glob import or qualified path has to be followed,
//! since each names `alloc`, the type or the method. A field or function of
//! such a name counts as well, `core::mem::replace` among them; `vec` and
//! `format` count only as macro calls, and a call of `concat!` does not count.
//!
//! The crate has to be pure core: the rules of these crates keep all its code
//! in the `.rs` files under `src/`, which this check reads. The check does
//! not read `kosmo-types`, the only dependency of the crate, which is
//! `no_std` without `alloc`, and it does not know an allocating method that
//! the list lacks, such as one that a later toolchain adds.

use std::collections::BTreeMap;

use proc_macro2::{TokenStream, TokenTree};

use super::clock::item_end;
use super::source::{self, is_punct, unraw};
use super::{Index, Problems, TABLE, is_rust_under};
use crate::repo::Tree;

/// The crate that decodes the frames of the display protocol.
const PROTOCOL: &str = "kosmo-proto";

/// The function of its library root that may allocate.
const ENCODER: &str = "encode_message_vec";

/// The names that count wherever they stand, except in a call of `concat!`.
const NAMES: [&str; 52] = [
    // The crates.
    "alloc",
    "std",
    // Types that own heap memory.
    "Vec",
    "VecDeque",
    "String",
    "Box",
    "Rc",
    "Arc",
    "BTreeMap",
    "BTreeSet",
    "BinaryHeap",
    "LinkedList",
    "Cow",
    // Methods that `alloc` gives slices and strings, which need no import,
    // and those of its types and traits that make another owned value.
    "sort",
    "sort_by",
    "sort_by_key",
    "sort_by_cached_key",
    "to_vec",
    "to_vec_in",
    "into_vec",
    "repeat",
    "concat",
    "join",
    "connect",
    "replace",
    "replacen",
    "to_lowercase",
    "to_uppercase",
    "to_ascii_lowercase",
    "to_ascii_uppercase",
    "word_to_titlecase",
    "to_casefold_unnormalized",
    "to_owned",
    "clone_into",
    "into_owned",
    "to_string",
    "to_string_lossy",
    "into_string",
    "into_c_string",
    "into_boxed_slice",
    "into_boxed_str",
    "into_boxed_bytes",
    // Methods of iterators that fill a collection, and those that they call.
    "collect",
    "collect_into",
    "try_collect",
    "partition",
    "unzip",
    "from_iter",
    "extend",
    // The function that may allocate.
    ENCODER,
    // What would hide a use: code from a file that is not read here, and
    // `#[macro_use]` on the crate `alloc`, with which a macro could call
    // `format!` by a name that it is given.
    "include",
    "macro_use",
];

/// The names that count only as the name of a macro call.
const MACROS: [&str; 2] = ["vec", "format"];

/// What the function that may allocate does not hold: with it, other code
/// could reach what the function defines without naming the function.
const REACHABLE: [&str; 3] = ["impl", "macro_rules", "include"];

/// The sources of the crate that decodes the display protocol. A file whose
/// tokens cannot be read is reported by the repository boundary instead.
pub fn check(tree: &Tree, index: &Index, problems: &mut Problems) {
    let Some(place) = index.place(PROTOCOL) else {
        return;
    };
    if !place.krate.pure_core {
        problems.insert(format!(
            "{TABLE}: crates.{PROTOCOL}: must set pure-core = true; the check that it decodes without allocating relies on the rules of pure-core crates"
        ));
    }
    let src = format!("{}/src", place.krate.path);
    let root = format!("{src}/lib.rs");
    for (path, text) in tree.texts().filter(|(path, _)| is_rust_under(path, &src)) {
        let Ok(mut stream) = source::tokens(text) else {
            continue;
        };
        if path == root {
            stream = without_exempt(stream);
        }
        let mut found = BTreeMap::new();
        scan(stream, &mut found);
        for (line, names) in found {
            problems.insert(format!(
                "{path}:{line}: may not use {}; {PROTOCOL} decodes without allocating, and only `extern crate alloc;` and the function {ENCODER} in {root} are exempt",
                names.join(", ")
            ));
        }
    }
}

/// The names in `stream`, at any depth, that count, by line, in the order in
/// which they first appear on the line; a macro call has its `!`.
fn scan(stream: TokenStream, found: &mut BTreeMap<usize, Vec<String>>) {
    let trees: Vec<TokenTree> = stream.into_iter().collect();
    for (at, tree) in trees.iter().enumerate() {
        match tree {
            TokenTree::Ident(ident) => {
                let mut name = unraw(ident);
                // `!` also starts the operator `!=`.
                let call = is_punct(trees.get(at + 1), '!')
                    && matches!(trees.get(at + 2), Some(TokenTree::Group(_)));
                let counts = NAMES.contains(&name.as_str()) && !(call && name == "concat")
                    || call && MACROS.contains(&name.as_str());
                if !counts {
                    continue;
                }
                if call {
                    name.push('!');
                }
                let names = found.entry(ident.span().start().line).or_default();
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            TokenTree::Group(group) => scan(group.stream(), found),
            _ => {}
        }
    }
}

/// `stream`, the tokens of the library root, without its exempt parts: the
/// first statement `extern crate alloc;` and the first function [`ENCODER`],
/// from its `fn` to the end of its body, each outside every module, function
/// and macro. A function that holds a name of [`REACHABLE`] stays.
fn without_exempt(stream: TokenStream) -> TokenStream {
    let mut trees: Vec<TokenTree> = stream.into_iter().collect();
    let statement = (0..trees.len()).find(|at| {
        words_at(&trees, *at, &["extern", "crate", "alloc"]) && is_punct(trees.get(at + 3), ';')
    });
    if let Some(at) = statement {
        trees.drain(at..at + 4);
    }
    let function = (0..trees.len()).find(|at| words_at(&trees, *at, &["fn", ENCODER]));
    if let Some(at) = function {
        let end = item_end(&trees, at);
        if !is_reachable(trees[at..=end].iter().cloned().collect()) {
            trees.drain(at..=end);
        }
    }
    trees.into_iter().collect()
}

/// Whether the identifiers from `at` on are `words`.
fn words_at(trees: &[TokenTree], at: usize, words: &[&str]) -> bool {
    words.iter().enumerate().all(|(offset, word)| {
        matches!(trees.get(at + offset), Some(TokenTree::Ident(ident)) if unraw(ident) == *word)
    })
}

/// Whether `stream` holds a name of [`REACHABLE`] at any depth.
fn is_reachable(stream: TokenStream) -> bool {
    stream.into_iter().any(|tree| match tree {
        TokenTree::Ident(ident) => REACHABLE.contains(&unraw(&ident).as_str()),
        TokenTree::Group(group) => is_reachable(group.stream()),
        _ => false,
    })
}
