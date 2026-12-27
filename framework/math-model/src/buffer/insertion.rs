//! Inserting what a list offers: templates, calls of functions and names.

use super::{EditBuffer, Rejected, items_of_text};
use crate::linear_text::brackets_pair;
use crate::parse::{fewest_arguments, is_blank, is_name_char};
use crate::structure::Item;
use crate::template::TemplateKind;
use crate::tree::OpKind;

/// What a list of templates and functions puts into a line.
///
/// It names no slots and no numbers of arguments, which the model knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Insertion {
    /// A two-dimensional template.
    Template(TemplateKind),
    /// A call of the function with this name: its template if it has one, and
    /// else the name and brackets with the fewest arguments that it takes.
    Function(&'static str),
    /// A name that stands alone, such as that of a constant.
    Name(&'static str),
}

impl EditBuffer {
    /// Puts `insertion` in at the cursor, as one edit.
    ///
    /// A template goes in as [`insert_template`](EditBuffer::insert_template)
    /// puts it. Without one, what is selected becomes the first argument of a
    /// function, and the cursor goes to the first argument without content, or
    /// to the end of the first one when all have some. A selection whose
    /// brackets do not pair would end the call elsewhere and is rejected. A
    /// name takes the place of the selection, and the cursor goes behind it.
    ///
    /// Where the name would run into a letter, a digit or an underscore beside
    /// it, there is a space between them.
    ///
    /// ```
    /// use kosmo_math_model::{EditBuffer, Insertion, Start, Writing, linear_text};
    ///
    /// let mut line = EditBuffer::new();
    /// line.insert_text("x")?;
    /// line.select_all();
    /// line.insert(Insertion::Function("root"))?;
    /// line.insert_char('1')?;
    /// let snapshot = line.snapshot();
    /// let text = linear_text(&snapshot.content(), Start::Input, Writing::Copied);
    /// assert_eq!(text.into_text(), "root(x, 1)");
    /// # Ok::<(), kosmo_math_model::Rejected>(())
    /// ```
    ///
    /// With the feature `call-probes`, which only the command line turns on,
    /// each call records the call probe `kosmo-math-model::insert` of
    /// `kosmo-testkit`; without it no probe code is compiled.
    pub fn insert(&mut self, insertion: Insertion) -> Result<(), Rejected> {
        #[cfg(feature = "call-probes")]
        kosmo_testkit::probe!("kosmo-math-model::insert");
        match insertion {
            Insertion::Template(kind) => self.insert_template(kind),
            Insertion::Function(name) => {
                match TemplateKind::of_operation(OpKind::Call, Some(name)) {
                    Some(kind) => self.insert_template(kind),
                    None => self.insert_call(name),
                }
            }
            Insertion::Name(name) => self.insert_name(name),
        }
    }

    /// Puts in the function `name`, which has no template, with its brackets.
    fn insert_call(&mut self, name: &str) -> Result<(), Rejected> {
        let selected = self.selected().map_or(0..0, |(start, end)| start..end);
        let argument = self.block().get(selected).unwrap_or_default().to_vec();
        if !brackets_pair(&argument) {
            return Err(Rejected::UnpairedBracket);
        }
        let (mut items, at) = self.without_selection();
        let mut call = items_of_text(name)?;
        if runs_into_a_name(items.get(..at)) {
            call.insert(0, Item::Char(' '));
        }
        call.push(Item::Char('('));
        let is_empty = is_blank(&argument);
        call.extend(argument);
        let mut cursor = call.len();
        for number in 1..fewest_arguments(name) {
            call.extend([Item::Char(','), Item::Char(' ')]);
            if number == 1 && !is_empty {
                cursor = call.len();
            }
        }
        call.push(Item::Char(')'));
        items.splice(at..at, call);
        let mut structure = self.structure.clone();
        structure.set_block(self.cursor.block, items);
        self.commit(structure, self.at(at + cursor))
    }

    /// Puts in `name` alone.
    fn insert_name(&mut self, name: &str) -> Result<(), Rejected> {
        let (mut items, at) = self.without_selection();
        let mut written = items_of_text(name)?;
        if runs_into_a_name(items.get(..at)) {
            written.insert(0, Item::Char(' '));
        }
        let cursor = at + written.len();
        if items.get(at).copied().is_some_and(is_in_a_name) {
            written.push(Item::Char(' '));
        }
        items.splice(at..at, written);
        let mut structure = self.structure.clone();
        structure.set_block(self.cursor.block, items);
        self.commit(structure, self.at(cursor))
    }
}

/// Whether a name that is put behind `before` would go on with what stands there.
fn runs_into_a_name(before: Option<&[Item]>) -> bool {
    before
        .and_then(|items| items.last())
        .copied()
        .is_some_and(is_in_a_name)
}

const fn is_in_a_name(item: Item) -> bool {
    matches!(item, Item::Char(c) if is_name_char(c))
}

#[cfg(test)]
mod tests;
