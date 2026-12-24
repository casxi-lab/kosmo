//! The signs and names of a formula: which one each is, how it is drawn and
//! how it is written in a line.

/// How the sign or the name of a node is drawn.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Notation {
    /// In mathematical notation, one sign for one token: ≤ for `<=` and π
    /// for `pi`. A formula read from text is drawn like this.
    #[default]
    Mathematical,
    /// One sign for one typed character: `<=` and `pi` stay two characters,
    /// and only `*` and `-` are drawn as ⋅ and −. A line that is being
    /// edited is drawn like this, so that the cursor has a place between
    /// any two characters.
    Typed,
}

/// The name of a variable, a constant or a function.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Identifier {
    name: String,
    notation: Notation,
}

impl Identifier {
    /// The name `name`, drawn in `notation`. Two names are equal when they
    /// are drawn and written alike, so the notation counts only for `pi`.
    pub fn new(name: impl Into<String>, notation: Notation) -> Identifier {
        let name = name.into();
        let notation = if name == "pi" {
            notation
        } else {
            Notation::Mathematical
        };
        Identifier { name, notation }
    }

    /// The name as it is typed.
    pub fn written(&self) -> &str {
        &self.name
    }

    /// The characters that are drawn: the name, with π for the constant
    /// `pi` in mathematical notation. Which letters are drawn in italics is
    /// up to the engine.
    pub fn drawn(&self) -> &str {
        match self.notation {
            Notation::Mathematical if self.name == "pi" => "π",
            Notation::Mathematical | Notation::Typed => &self.name,
        }
    }
}

impl From<&str> for Identifier {
    /// The name `name` in mathematical notation.
    fn from(name: &str) -> Identifier {
        Identifier::new(name, Notation::Mathematical)
    }
}

/// Where an operator stands among its operands. Together with the symbol it
/// decides the spacing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Form {
    /// Before its operand, as the minus sign of `-x` or a left bracket.
    Prefix,
    /// Between two operands. The ≈ of `≈ 3.14` is one too, at the start of
    /// its row.
    Infix,
    /// After its operand, as a right bracket.
    Postfix,
}

/// A sign in a formula. Two operators are equal when they are drawn, spaced
/// and written alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Operator {
    symbol: Symbol,
    form: Form,
    stretchy: bool,
    notation: Notation,
}

impl Operator {
    /// `symbol` between two operands.
    pub const fn infix(symbol: Symbol) -> Operator {
        Operator::new(symbol, Form::Infix, false)
    }

    /// `symbol` before its operand, such as a minus sign, or a left bracket
    /// without a partner.
    pub const fn prefix(symbol: Symbol) -> Operator {
        Operator::new(symbol, Form::Prefix, false)
    }

    /// `symbol` after its operand, such as a right bracket without a
    /// partner.
    pub const fn postfix(symbol: Symbol) -> Operator {
        Operator::new(symbol, Form::Postfix, false)
    }

    /// `symbol` as the left one of a pair of brackets, growing with what it
    /// encloses.
    pub const fn opening(symbol: Symbol) -> Operator {
        Operator::new(symbol, Form::Prefix, true)
    }

    /// `symbol` as the right one of a pair of brackets, growing with what it
    /// encloses.
    pub const fn closing(symbol: Symbol) -> Operator {
        Operator::new(symbol, Form::Postfix, true)
    }

    const fn new(symbol: Symbol, form: Form, stretchy: bool) -> Operator {
        Operator {
            symbol,
            form,
            stretchy,
            notation: Notation::Mathematical,
        }
    }

    /// The same operator drawn as it is typed: `<=` as two characters. A
    /// sign that is drawn alike in both notations stays as it is.
    pub const fn typed(self) -> Operator {
        let notation = match self.symbol {
            Symbol::Equal | Symbol::NotEqual | Symbol::LessOrEqual | Symbol::GreaterOrEqual => {
                Notation::Typed
            }
            _ => self.notation,
        };
        Operator { notation, ..self }
    }

    /// Which sign it is.
    pub const fn symbol(&self) -> Symbol {
        self.symbol
    }

    /// Where it stands among its operands.
    pub const fn form(&self) -> Form {
        self.form
    }

    /// Whether it grows with what it encloses, as each bracket of a pair
    /// does. A bracket without a partner does not.
    pub const fn is_stretchy(&self) -> bool {
        self.stretchy
    }

    /// Whether the sign is parted from its operands by spaces when it is
    /// written in characters: an infix sign that binds looser than a product.
    pub(super) fn is_spaced(&self) -> bool {
        self.form == Form::Infix
            && !matches!(
                self.symbol,
                Symbol::Times
                    | Symbol::Cross
                    | Symbol::InvisibleTimes
                    | Symbol::Application
                    | Symbol::Slash
                    | Symbol::Caret
            )
    }

    /// The characters that are drawn, none for an invisible sign.
    pub const fn drawn(&self) -> &'static str {
        match self.notation {
            Notation::Mathematical => self.symbol.drawn(),
            Notation::Typed => self.symbol.typed(),
        }
    }
}

/// Which sign an operator is, rather than what it looks like: the relation
/// `==` and the `=` of a binding are both drawn as `=`. The signs only grow.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Symbol {
    /// `+`.
    Plus,
    /// `-`, drawn as −, between two operands or before one.
    Minus,
    /// `*`, drawn as ⋅.
    Times,
    /// The × of a number in scientific notation, written `*`.
    Cross,
    /// The character `/` of a line that is being edited. A division that is
    /// drawn as a fraction has no sign.
    Slash,
    /// The character `^` of a line that is being edited.
    Caret,
    /// The relation `==`, drawn as `=`.
    Equal,
    /// The relation `!=`, drawn as ≠.
    NotEqual,
    /// The relation `<`.
    Less,
    /// The relation `<=`, drawn as ≤.
    LessOrEqual,
    /// The relation `>`.
    Greater,
    /// The relation `>=`, drawn as ≥.
    GreaterOrEqual,
    /// The `=` between a name and the value that it stands for.
    Binding,
    /// ∧, between the operands of `and`.
    And,
    /// ∨, between the operands of `or`.
    Or,
    /// ¬, before the operand of `not`.
    Not,
    /// `,` between arguments.
    Comma,
    /// `(`.
    LeftBracket,
    /// `)`.
    RightBracket,
    /// The `{` of a piecewise table.
    LeftBrace,
    /// A bar of an absolute value.
    Bar,
    /// ±, between a value and its error bound.
    PlusMinus,
    /// ≈, before an approximation. It is an infix operator there as well: an
    /// engine leaves no space at the start of a row.
    AlmostEqual,
    /// Between a function and its brackets. It is not drawn.
    Application,
    /// A multiplication sign that is not drawn.
    InvisibleTimes,
}

/// Writes [`Symbol::ALL`]. The `match` has no wildcard, so a sign that the
/// list lacks does not compile.
macro_rules! list_the_signs {
    ($($sign:ident,)*) => {
        impl Symbol {
            /// Every sign, in the order here.
            pub const ALL: &'static [Symbol] = &[$(Symbol::$sign),*];
        }

        const _: fn(Symbol) = |sign| match sign {
            $(Symbol::$sign)|* => {}
        };
    };
}

list_the_signs! {
    Plus,
    Minus,
    Times,
    Cross,
    Slash,
    Caret,
    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    Binding,
    And,
    Or,
    Not,
    Comma,
    LeftBracket,
    RightBracket,
    LeftBrace,
    Bar,
    PlusMinus,
    AlmostEqual,
    Application,
    InvisibleTimes,
}

impl Symbol {
    /// The characters of the sign in mathematical notation, one or none.
    pub const fn drawn(self) -> &'static str {
        match self {
            Symbol::Plus => "+",
            Symbol::Minus => "−",
            Symbol::Times => "⋅",
            Symbol::Cross => "×",
            Symbol::Slash => "/",
            Symbol::Caret => "^",
            Symbol::Equal | Symbol::Binding => "=",
            Symbol::NotEqual => "≠",
            Symbol::Less => "<",
            Symbol::LessOrEqual => "≤",
            Symbol::Greater => ">",
            Symbol::GreaterOrEqual => "≥",
            Symbol::And => "∧",
            Symbol::Or => "∨",
            Symbol::Not => "¬",
            Symbol::Comma => ",",
            Symbol::LeftBracket => "(",
            Symbol::RightBracket => ")",
            Symbol::LeftBrace => "{",
            Symbol::Bar => "|",
            Symbol::PlusMinus => "±",
            Symbol::AlmostEqual => "≈",
            Symbol::Application | Symbol::InvisibleTimes => "",
        }
    }

    /// The characters of the sign when it is drawn as it is typed.
    const fn typed(self) -> &'static str {
        match self {
            Symbol::Equal => "==",
            Symbol::NotEqual => "!=",
            Symbol::LessOrEqual => "<=",
            Symbol::GreaterOrEqual => ">=",
            _ => self.drawn(),
        }
    }

    /// The characters of the sign in a line of input. The connectives, the
    /// brace and the bars have none of their own there: they are part of the
    /// calls `and`, `or`, `not`, `piecewise` and `abs`, and give the
    /// character that is drawn.
    pub const fn written(self) -> &'static str {
        match self {
            Symbol::Minus => "-",
            Symbol::Times | Symbol::Cross | Symbol::InvisibleTimes => "*",
            Symbol::PlusMinus => "+/-",
            Symbol::AlmostEqual => "~",
            _ => self.typed(),
        }
    }
}
