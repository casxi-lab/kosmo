# Templates, functions and operations

The [calculator](../desktop/calculator.md) has two panels from which you put
something into the formula without knowing how it is typed: one with the
[templates](two-dimensional-editing.md#the-templates), such as a fraction or a
root, and one with the functions, the constants and the operations of kalyx. While
the cursor is in a call of a function, a line of text below the input explains the
argument that you are writing.

This page covers what you see and which keys you press. The controls behind it are
in [the panels of templates and
functions](../framework/controls.md#the-panels-of-templates-and-functions), and how
an insertion changes the line is in [editing
operations](one-line-editing.md#editing-operations).

## Opening a panel

| Panel | Key | Title in English |
| --- | --- | --- |
| Templates | `Ctrl+T`, on a device `Alt+T` | `Templates` |
| Functions and operations | `Ctrl+F`, on a device `Alt+F` | `Functions and Operations` |

`Insert Template` and `Insert Function` in the [context
menu](../desktop/calculator.md#context-menu-submenu-and-modal-dialog) and in the
command palette open them too. A panel inserts into the input line. So when an entry
of the history is selected, opening one selects the entry no longer, and the focus
is back in the line, also after `Escape`.

In an open panel:

| Key | What it does |
| --- | --- |
| A character, `Backspace` and the other keys of a text | Edits the query, which filters the entries |
| `Up`, `Down` | Selects the entry above or below, and goes round at the ends. An entry that is higher than the list first scrolls to its end, or to its start |
| `PageUp`, `PageDown`, or `Shift+Up`, `Shift+Down` | Selects an entry five places away, and stops at the ends |
| `Enter` | Takes the selected entry and closes the panel |
| `Escape` | Closes the panel. The line, its cursor and its selection are as before |

The query finds an entry by its name, by how it is written, or by the beginning of
a word of its explanation. `root` finds `root` first, then names that begin with it,
such as `rootn`, then `croot`, and last what only has the word in its explanation,
such as `sqrt`. `logarithm` and `ln` find `log`, and `sin(x)` finds what `sin` finds.
With several words each has to be found. The first entry is selected.

## Inserting

- **A template** goes in with empty slots, and the cursor goes to the first one in the
  order of the arguments, such as the numerator of a fraction or the radicand of a
  root. A superscript has the operand before the cursor as its base.
- **A function** goes in with its brackets and as many empty arguments as it needs,
  such as `root(□, □)`, and the cursor stands in the first one. `sqrt`, `rootn`,
  `abs` and `piecewise` go in as their templates.
- **A constant**, `pi` or `i`, goes in as its name.
- **What is selected** becomes the first argument, or what stands in the first slot,
  and the cursor goes to the next empty one. For a superscript it becomes the base,
  in brackets if it is more than one operand, and the cursor goes to the exponent. A
  constant takes the place of the selection.

An insertion is one step: one `Undo` takes it back, and the cursor and the selection
are as they were.

An entry that cannot go in is disabled and says why: the formula would be nested too
deep or be too long, or a bracket in the selection has no partner. `Enter` does
nothing on it.

## The operations

The panel of functions also lists the 65 operations of kalyx 0.2.0. An operation is
no part of a formula, so its entry shows its name and what it works on, such as
`refine <variable> <input> <width>`, with what can be left out in square brackets,
and what you type in the [terminal](../desktop/line-mode-terminal.md) to run it, if
the terminal can.

| Operations | What their entries do |
| --- | --- |
| `eval`, `expand`, `diff`, `roots`, `factor`, `fexpr`, `ineq` | `Enter` makes it the [current operation](../desktop/calculator.md#operations), as the menu does. The line stays, nothing is submitted, and the line of text below the input says which operation it is now |
| `simplify`, `subs`, `at`, `ask`, `refine` | Disabled: `It runs only in the terminal` |
| The other 53 | Disabled: `This version cannot run it` |

## The argument at the cursor

While the cursor is in the brackets of a call, the line of text below the input names
the function and the argument, and says what the function does: with the cursor at the
end of `rootn(8, ` it is `rootn, argument 2 (n): The principal nth root`.

- The call does not have to be complete, and the line can have errors elsewhere.
- In calls inside each other, the innermost one counts. A name that is no function of
  the catalog, such as `f` in `f(x)`, and the predicates of conditions do not count,
  so the call around them is explained.
- The slots of a root, an nth root, an absolute value and a function by cases are
  arguments too. A fraction and an exponent are not, so the call around them counts.
- Behind the last argument that a function takes there is no name to show, so the
  text says how the function is written: `sin(z): The sine of an angle in radians`.
- The text is one line high. When the window is too narrow for it, its end is not
  shown; the accessibility node has the whole text.
- The line shows one text at a time, and these come first: the reason of a [refused
  edit](../desktop/calculator.md#refused-edits), what is [wrong with the
  line](../desktop/calculator.md#errors-in-the-line), what [an entry of the history
  left out](../desktop/calculator.md#using-an-entry-again), and which operation was
  just chosen here or came back with an entry. The last one stays until the line or
  the operation changes, or until `Enter` submits the line or finds it wrong.

## Limits

- The result and the history move down by one line when the cursor comes into a call,
  and up again when it leaves it.
- A constant in front of a left bracket is read as a call, as when you type it:
  `pi` put before `(x+1)` gives `pi(x+1)`, which kalyx does not know. Type a `*`
  between them.
- What stands beside an insertion is not multiplied with it: `2` and then `pi` gives
  `2 □pi`, where the hole is the missing operator.
- The operations take their other operands, such as the width of `refine`, only in the
  terminal.
- A key that comes together with the one that opens a panel does not go into the panel:
  it [acts in the window or is lost](../desktop/calculator.md#selecting-an-entry). A
  character right behind `Ctrl+T` or `Ctrl+F` goes into the line, unless an entry of the
  history was selected.
- Keys other than characters that come together with the `Enter` or `Escape` that
  closes a panel, such as `Backspace`, an arrow key or the one that pastes, are lost. So
  is every key, also a character, that comes a moment later while the panel is still
  closing, as when a menu or the command palette closes.
- The entries are those of the kalyx version that kosmo is built with. A function that
  you define yourself is not among them, and neither are programs.

## Requirements

1. Each panel opens with its key in both key maps, from the menu and from the command
   palette, and `Escape` closes it and leaves the line, the cursor and the selection
   alone. Opened over a selected entry of the history it goes back to the line. It
   closes without a choice when the focus or its surface goes, and opens alone when keys
   come together. The keys go through an entry that is higher than the list. The
   characters that come together with the `Enter` or `Escape` go into the line. Tests: in
   `desktop/calc`, `app::panel::tests`:
   `a_key_of_each_profile_opens_each_panel_and_escape_leaves_the_line_alone`,
   `a_panel_that_opens_over_a_selected_entry_goes_back_to_the_line`,
   `a_panel_that_the_command_palette_opens_over_a_selected_entry_goes_back_to_the_line`,
   `the_context_menu_and_the_command_palette_open_the_panels`,
   `a_panel_closes_without_a_choice_when_the_focus_or_its_surface_goes`,
   `a_panel_goes_with_its_surface_and_with_the_window`,
   `a_character_that_comes_with_the_key_that_closes_a_panel_is_not_lost`,
   `a_panel_opens_alone_and_over_the_line`,
   `the_keys_go_through_an_entry_that_is_higher_than_the_list`; in `framework/ui`,
   `tests/key_map.rs`.
2. What is chosen goes in at the cursor or around the selection, as one step of
   undoing. When the line has changed so that it does not go in any more, the line stays
   and the window says why. Tests: `app::panel::tests`:
   `what_is_chosen_goes_to_the_cursor_as_one_step_of_undo`,
   `what_the_line_rejects_after_all_leaves_it_alone_and_says_why`.
   What each entry inserts, the filter and the disabled entries are requirement 32 of
   [the controls](../framework/controls.md#requirements), and how the line takes it is
   requirement 17 of [one-line editing](one-line-editing.md#requirements).
3. The clipboard works in the query of a panel, and a panel is in the language of the
   calculator. Tests: `app::panel::tests`: `the_clipboard_works_in_the_query_of_a_panel`,
   `a_panel_speaks_the_language_of_the_calculator`.
4. Seven operations can be chosen in the calculator and become the current one; 5 are
   disabled as those of the terminal and 53 as those that cannot run. What an entry says
   is typed in the terminal is the command of that operation, and no other operation has
   a command. Tests: `app::panel::tests::an_operation_that_the_calculator_has_becomes_the_current_one`;
   in `desktop/kosmo`,
   `command::tests::the_panel_of_functions_shows_the_commands_of_the_terminal` and
   `tests/terminal.rs`:
   `the_documentation_has_each_command_that_the_panel_of_functions_shows`.
5. The line below the input explains the argument at the cursor, of the innermost call,
   also of an incomplete one and in the slots of a template, and there is no such text
   outside a call or while the line has something else to show. It is one line high at
   each font size and in each language, begins with the name of the function and the
   number of the argument, and draws little. Tests: `app::panel::tests`:
   `the_argument_at_the_cursor_is_explained_below_the_input`,
   `the_text_about_an_argument_is_one_line_high_and_starts_with_what_matters`,
   `the_text_about_an_argument_draws_little`; in `framework/math-controls`,
   `hint::tests`; in `framework/math-model`, `call::tests`.
6. `tests/scripts/insert-template.script` and `insert-function.script` open the panels
   over a `kosmo-server-headless` process, insert from them and submit the formula, each
   twice with the same record and the same frames, and every node has a role and a name.
   They reach the public entries that `tests/insert_call_relations.rs` lists. Tests: in
   `desktop/kosmo`, `tests/structured_results.rs`:
   `a_template_that_is_chosen_from_its_panel_goes_into_the_line`,
   `a_function_and_an_operation_are_chosen_from_their_panel`;
   `tests/insert_call_relations.rs`:
   `the_scripts_of_the_panels_reach_their_public_entries`.
