//! The parser of a block: its tokens and its operation tree, with the holes,
//! the first invalid part and the parse depth.
//!
//! It is the only reader of formulas in the product code. It reads the
//! grammar of kalyx 0.2.0 with two readings of kosmo's own: a call of a name
//! that is not in the table of [`heads`] is an operand, whatever its number
//! of arguments, since only kalyx judges that name; and a number is a run of
//! digits and points with at most one point and at least one digit, so `.5`
//! and `1.` are numbers (conversion writes them as `0.5` and `1`):
//!
//! ```text
//! value     = term , { ( "+" | "-" ) , term } ;
//! term      = unary , { ( "*" | "/" ) , unary } ;
//! unary     = "-" , unary | power ;
//! power     = primary , [ "^" , unary ] ;
//! primary   = number | name | call | "(" , value , ")" ;
//! condition = value , comparison , value | "true" | "false" | call ;
//! binding   = name , "=" , value ;
//! ```
//!
//! Where a value, a condition, a binding or a bare name stands follows from
//! the start symbol and, inside a call, from the table.
//!
//! The parser is a single pass over the tokens with three stacks, of the
//! operands read, of the signs that wait for their right operand, and of the
//! open brackets, so it does not recurse. It alternates between expecting an
//! operand and expecting an operator. Where the expected token is missing it
//! notes a hole and goes on as if it were there, and a character that cannot
//! be read is noted and left out, so one pass finds every hole, the first
//! invalid part, the depth and the tree of any line.

mod heads;

use crate::structure::{Item, NodeId, character};
use crate::tree::{
    BinaryOp, Brackets, Items, OpId, OpKind, OperationTree, Parts, RelationOp, Start,
};
use crate::{Fragment, HoleKind, InvalidKind, TokenKind};
use heads::{Head, Place, UNKNOWN, head};

/// What a token is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A run of digits and points; `valid` when it forms a number, with at
    /// most one point and at least one digit.
    Number {
        valid: bool,
    },
    /// A letter or `_`, then letters, digits and `_`.
    Name,
    /// `+`, `-`, `*`, `/` or `^`.
    Operator(BinaryOp),
    Relation(RelationOp),
    /// `=`.
    Equals,
    Comma,
    Open,
    Close,
    /// Any other character except a space.
    Unreadable,
}

/// A token and the half-open range of items it covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Token {
    kind: Kind,
    start: usize,
    end: usize,
}

const fn is_number_char(c: char) -> bool {
    c.is_ascii_digit() || c == '.'
}

const fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The tokens of a block. Spaces only separate tokens. A number ends at the
/// first character that is neither a digit nor a point, so `2x` is a number
/// followed by a name.
fn tokens(chars: &[char]) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut index = 0;
    while let Some(&c) = chars.get(index) {
        let start = index;
        index += 1;
        let equals = chars.get(index) == Some(&'=');
        // A comparison of two characters takes the `=` after it.
        let mut relation = |with, without| {
            index += usize::from(equals);
            Kind::Relation(if equals { with } else { without })
        };
        let kind = match c {
            ' ' => continue,
            '+' => Kind::Operator(BinaryOp::Add),
            '-' => Kind::Operator(BinaryOp::Subtract),
            '*' => Kind::Operator(BinaryOp::Multiply),
            '/' => Kind::Operator(BinaryOp::Divide),
            '^' => Kind::Operator(BinaryOp::Power),
            '<' => relation(RelationOp::LessOrEqual, RelationOp::Less),
            '>' => relation(RelationOp::GreaterOrEqual, RelationOp::Greater),
            '=' if equals => relation(RelationOp::Equal, RelationOp::Equal),
            '!' if equals => relation(RelationOp::NotEqual, RelationOp::NotEqual),
            '=' => Kind::Equals,
            ',' => Kind::Comma,
            '(' => Kind::Open,
            ')' => Kind::Close,
            _ if is_number_char(c) => {
                while chars.get(index).copied().is_some_and(is_number_char) {
                    index += 1;
                }
                let run = chars.get(start..index).unwrap_or_default();
                let points = run.iter().filter(|&&d| d == '.').count();
                Kind::Number {
                    valid: points <= 1 && points < run.len(),
                }
            }
            _ if is_name_char(c) => {
                while chars.get(index).copied().is_some_and(is_name_char) {
                    index += 1;
                }
                Kind::Name
            }
            _ => Kind::Unreadable,
        };
        tokens.push(Token {
            kind,
            start,
            end: index,
        });
    }
    tokens
}

fn characters(items: &[Item]) -> Vec<char> {
    items.iter().map(character).collect()
}

/// The tokens of the items of `block`, as the public type gives them.
pub(crate) fn tokens_of(block: NodeId, items: &[Item]) -> Vec<crate::Token> {
    tokens(&characters(items))
        .iter()
        .map(|token| crate::Token {
            kind: match token.kind {
                Kind::Number { .. } => TokenKind::Number,
                Kind::Name => TokenKind::Name,
                Kind::Operator(_) => TokenKind::Operator,
                Kind::Relation(_) => TokenKind::Relation,
                Kind::Equals => TokenKind::Equals,
                Kind::Comma => TokenKind::Comma,
                Kind::Open => TokenKind::LeftBracket,
                Kind::Close => TokenKind::RightBracket,
                Kind::Unreadable => TokenKind::Unreadable,
            },
            fragment: Fragment::between(block, token.start, token.end),
        })
        .collect()
}

/// Whether inserted items need brackets to stay one operand: they hold a
/// token and are not a single operand, that is, a number, a name, a call or
/// a bracketed expression. Brackets hold a value, so they do not help items
/// that no value has, such as the comparison `x > 0` or the arguments
/// `x, y`.
pub(crate) fn needs_grouping(block: NodeId, items: &[Item]) -> bool {
    if items.iter().all(|item| character(item) == ' ') {
        return false;
    }
    let tree = parse(&Items { block, items }, Start::Input);
    !tree.is_single_operand() && !tree.is_beyond_a_value()
}

/// Reads the items of a block from a start symbol. Every block has a tree,
/// which says what is missing and what cannot be read.
///
/// ```
/// use kosmo_math_model::{BinaryOp, EditBuffer, OpKind, Start, parse};
///
/// let mut line = EditBuffer::new();
/// line.insert_text("rootn(8, 3) + x")?;
/// let snapshot = line.snapshot();
/// let tree = parse(&snapshot.content(), Start::Input);
/// assert_eq!(tree.kind(tree.root()), OpKind::Binary(BinaryOp::Add));
/// let call = tree.children(tree.root())[0];
/// assert_eq!(tree.name(call), Some("rootn"));
/// assert_eq!(tree.children(call).len(), 2);
/// # Ok::<(), kosmo_math_model::Rejected>(())
/// ```
pub fn parse(items: &Items<'_>, start: Start) -> OperationTree {
    let chars = characters(items.items);
    let tokens = tokens(&chars);
    let place = match start {
        Start::Input => Place::Value,
        Start::Condition => Place::Condition,
        Start::Binding => Place::Binding,
        Start::RealSet => Place::Set,
        Start::NumberField => Place::Field,
        Start::FieldElement => Place::Element,
    };
    Parser::new(items.block, &chars, place).run(&tokens)
}

/// A sign that waits for its right operand.
#[derive(Clone, Copy, Debug)]
struct Sign {
    kind: SignKind,
    /// Its items; none for a sign that the line misses.
    fragment: Option<Fragment>,
}

#[derive(Clone, Copy, Debug)]
enum SignKind {
    /// The `=` of a binding, with the token of its name.
    Bind(Option<Token>),
    /// What separates two parts that nothing can join: a comma outside a
    /// call or an equals sign in the wrong place.
    Separate,
    Relation(RelationOp),
    Binary(BinaryOp),
    /// A missing operator.
    Join,
    Negate,
}

/// How tightly the signs bind; a missing operator binds like `*`.
mod binding {
    pub(super) const BIND: u8 = 0;
    pub(super) const SEPARATE: u8 = 1;
    pub(super) const RELATION: u8 = 2;
    pub(super) const SUM: u8 = 3;
    pub(super) const PRODUCT: u8 = 4;
    pub(super) const NEGATE: u8 = 5;
    pub(super) const POWER: u8 = 6;
}

impl SignKind {
    const fn binding(self) -> u8 {
        match self {
            SignKind::Bind(_) => binding::BIND,
            SignKind::Separate => binding::SEPARATE,
            SignKind::Relation(_) => binding::RELATION,
            SignKind::Binary(BinaryOp::Add | BinaryOp::Subtract) => binding::SUM,
            SignKind::Binary(BinaryOp::Multiply | BinaryOp::Divide) | SignKind::Join => {
                binding::PRODUCT
            }
            SignKind::Negate => binding::NEGATE,
            SignKind::Binary(BinaryOp::Power) => binding::POWER,
        }
    }
}

/// The bracket that a frame lies in.
#[derive(Clone, Copy, Debug)]
enum Bracket {
    /// The whole block.
    None,
    Group(Token),
    Call {
        name: Token,
        open: Token,
        head: Head,
    },
}

/// What the argument that is being read holds so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    Nothing,
    /// One name, which is not the head of a call.
    Name(Token),
    /// One call of a name that is not in the table. Only kalyx judges it, so
    /// it may be a whole condition.
    Unknown,
    /// A whole condition, set, interval or field, after which nothing can
    /// stand: a truth value or a call.
    Whole,
    /// A condition with its comparison.
    Compared,
    /// A binding with its `=`; a value follows.
    Bound,
    /// Anything else.
    Other,
}

/// The block or an open bracket, with the argument that is being read in it.
#[derive(Clone, Debug)]
struct Frame {
    bracket: Bracket,
    /// What the argument is read as.
    place: Place,
    held: Held,
    /// How many operands and signs lie below this frame.
    operands: usize,
    signs: usize,
    /// The commas after the finished arguments.
    commas: Vec<Fragment>,
    /// The names of the bindings so far, in ascending order.
    bound: Vec<String>,
}

struct Parser<'a> {
    chars: &'a [char],
    tree: OperationTree,
    operands: Vec<OpId>,
    signs: Vec<Sign>,
    /// The innermost open bracket, or the block.
    frame: Frame,
    /// The frames around it, from the outside in.
    outer: Vec<Frame>,
    /// Whether an operand is expected.
    expecting: bool,
    /// The end of the token before the one that is read.
    previous: usize,
    /// The open brackets and the unary minus signs whose operand is not
    /// finished.
    depth: usize,
}

impl<'a> Parser<'a> {
    fn new(block: NodeId, chars: &'a [char], place: Place) -> Parser<'a> {
        Parser {
            chars,
            tree: OperationTree::new(block),
            operands: Vec::new(),
            signs: Vec::new(),
            frame: Frame {
                bracket: Bracket::None,
                place,
                held: Held::Nothing,
                operands: 0,
                signs: 0,
                commas: Vec::new(),
                bound: Vec::new(),
            },
            outer: Vec::new(),
            expecting: true,
            previous: 0,
            depth: 0,
        }
    }

    /// Reads all tokens and gives the tree.
    fn run(mut self, tokens: &[Token]) -> OperationTree {
        let mut rest = tokens.iter().copied().peekable();
        while let Some(token) = rest.next() {
            let open = match token.kind {
                Kind::Name => rest.next_if(|next| next.kind == Kind::Open),
                _ => None,
            };
            let separating = matches!(token.kind, Kind::Relation(_) | Kind::Equals | Kind::Comma);
            if separating && self.outer.is_empty() {
                self.tree.set_beyond_a_value();
            }
            match (token.kind, open) {
                (_, Some(open)) => self.call(token, open),
                (Kind::Name, None) => self.name(token),
                (Kind::Number { valid }, _) => self.number(token, valid),
                (Kind::Operator(op), _) => self.operator(token, op),
                (Kind::Relation(op), _) => self.relation(token, op),
                (Kind::Equals, _) => self.equals(token),
                (Kind::Comma, _) => self.comma(token),
                (Kind::Open, _) => self.group(token),
                (Kind::Close, _) => self.close(token),
                (Kind::Unreadable, _) => {
                    self.invalid(InvalidKind::UnreadableCharacter, token);
                    self.tree.add_unread(token.start, token.end);
                    // It counts as a space.
                    continue;
                }
            }
            self.previous = open.unwrap_or(token).end;
        }
        let end = self.chars.len();
        if tokens.is_empty() {
            self.tree.add_hole(HoleKind::EmptyLine, end);
            self.miss(end);
        } else {
            while !self.outer.is_empty() {
                self.close_bracket(end, None);
            }
            self.finish_argument(end);
        }
        if let Some(root) = self.operands.pop() {
            self.tree.set_root(root);
        }
        self.tree
    }

    fn number(&mut self, token: Token, valid: bool) {
        if !valid {
            self.invalid(InvalidKind::MalformedNumber, token);
        }
        self.admit(token, Role::Operand);
        self.join(token);
        self.hold();
        let kind = if valid {
            OpKind::Number
        } else {
            OpKind::Invalid
        };
        let leaf = self.tree.leaf(kind, token.start, token.end);
        self.push(leaf);
    }

    /// A name that is not the head of a call.
    fn name(&mut self, token: Token) {
        self.admit(token, Role::Name);
        self.join(token);
        let truth = matches!(
            self.text(token),
            ['t', 'r', 'u', 'e'] | ['f', 'a', 'l', 's', 'e']
        );
        match self.frame.held {
            Held::Nothing if self.frame.place == Place::Condition && truth => {
                self.frame.held = Held::Whole;
            }
            Held::Nothing => self.frame.held = Held::Name(token),
            _ => self.hold(),
        }
        let leaf = self.tree.name_leaf(self.text(token), token.start);
        self.push(leaf);
    }

    fn group(&mut self, open: Token) {
        self.admit(open, Role::Operand);
        self.join(open);
        self.hold();
        self.open(Bracket::Group(open), Place::Value);
    }

    /// A name and the left bracket after it.
    fn call(&mut self, name: Token, open: Token) {
        let text = self.text(name);
        let first = self.frame.held == Held::Nothing;
        let known = if first {
            head(self.frame.place, text)
        } else {
            None
        };
        // A head that makes up the whole of its place.
        let whole = known.filter(|_| self.frame.place != Place::Value);
        let value = head(Place::Value, text);
        let condition = head(Place::Condition, text);
        if whole.is_none() {
            match self.read_as() {
                // The bare name could stand there; its bracket cannot.
                Place::Name | Place::Binding if first => self.admit(open, Role::Operand),
                Place::Value | Place::Condition if value.is_none() && condition.is_some() => {
                    self.invalid(InvalidKind::MisplacedCondition, name);
                }
                _ => self.admit(name, Role::Operand),
            }
        }
        self.join(name);
        self.hold();
        if whole.is_some() {
            self.frame.held = Held::Whole;
        } else if first && self.frame.place == Place::Condition && value.is_none() {
            self.frame.held = Held::Unknown;
        }
        let head = whole.or(value).or(condition).unwrap_or(UNKNOWN);
        self.open(Bracket::Call { name, open, head }, head.place(0));
    }

    fn operator(&mut self, token: Token, op: BinaryOp) {
        self.admit(token, Role::Operand);
        self.hold();
        if self.expecting && op == BinaryOp::Subtract {
            self.sign(SignKind::Negate, token);
            self.deepen();
            return;
        }
        self.operand_before(token);
        self.reduce(match op {
            // The exponent of `^` reaches over the next `^`.
            BinaryOp::Power => binding::POWER + 1,
            _ => SignKind::Binary(op).binding(),
        });
        self.sign(SignKind::Binary(op), token);
    }

    fn relation(&mut self, token: Token, op: RelationOp) {
        self.admit(token, Role::Relation);
        if self.frame.place == Place::Condition && self.frame.held != Held::Whole {
            self.frame.held = Held::Compared;
        } else {
            self.hold();
        }
        self.operand_before(token);
        self.reduce(binding::RELATION);
        self.sign(SignKind::Relation(op), token);
    }

    fn equals(&mut self, token: Token) {
        let name = match (self.frame.place, self.frame.held) {
            (Place::Binding, Held::Nothing) => {
                self.tree.add_hole(HoleKind::MissingOperand, token.start);
                None
            }
            (Place::Binding, Held::Name(name)) => {
                // The binding has the name itself, not a leaf for it.
                self.operands.pop();
                self.bind(name);
                Some(name)
            }
            _ => {
                self.admit(token, Role::Equals);
                self.separate(token);
                return;
            }
        };
        self.frame.held = Held::Bound;
        self.sign(SignKind::Bind(name), token);
    }

    /// Notes the name of a binding, which an earlier one of the call must
    /// not have.
    fn bind(&mut self, name: Token) {
        let text: String = self.text(name).iter().collect();
        match self.frame.bound.binary_search(&text) {
            Ok(_) => self.invalid(InvalidKind::RepeatedName, name),
            Err(place) => self.frame.bound.insert(place, text),
        }
    }

    fn comma(&mut self, token: Token) {
        let Bracket::Call { head, .. } = self.frame.bracket else {
            self.invalid(InvalidKind::SurplusComma, token);
            self.separate(token);
            return;
        };
        self.finish_argument(token.start);
        self.frame
            .commas
            .push(self.tree.part(token.start, token.end));
        let next = self.frame.commas.len();
        if !head.takes(next) {
            self.invalid(InvalidKind::SurplusComma, token);
        }
        self.frame.place = head.place(next);
        self.frame.held = Held::Nothing;
        self.expecting = true;
    }

    fn close(&mut self, token: Token) {
        if self.outer.is_empty() {
            self.operand_before(token);
            self.hold();
            self.invalid(InvalidKind::SurplusRightBracket, token);
            self.tree.add_unread(token.start, token.end);
        } else {
            self.close_bracket(token.start, Some(token));
        }
    }

    /// Ends the innermost bracket at `at`, with its right bracket if the
    /// block has one.
    fn close_bracket(&mut self, at: usize, right: Option<Token>) {
        let head = match self.frame.bracket {
            Bracket::Call { head, .. } => Some(head),
            _ => None,
        };
        let least = head.map_or(0, |head| head.least);
        let none = head.is_some() && least == 0 && self.frame.held == Held::Nothing;
        if !(none && self.frame.commas.is_empty()) {
            self.finish_argument(at);
            for _ in self.frame.commas.len() + 1..least {
                self.tree.add_hole(HoleKind::MissingArgument, at);
                self.miss(at);
            }
        }
        if right.is_none() {
            self.tree.add_hole(HoleKind::MissingRightBracket, at);
        }
        let Some(outer) = self.outer.pop() else {
            return;
        };
        let frame = core::mem::replace(&mut self.frame, outer);
        self.depth -= 1;
        let (kind, name, left) = match frame.bracket {
            Bracket::Call { name, open, .. } => (OpKind::Call, Some(name), open),
            Bracket::Group(open) => (OpKind::Group, None, open),
            Bracket::None => return,
        };
        let children = self.operands.split_off(frame.operands);
        let node = self.tree.node_of(
            kind,
            Parts {
                name: name.map(|name| (self.text(name), name.start)),
                sign: None,
                brackets: Some(Brackets {
                    left: self.tree.part(left.start, left.end),
                    right: right.map(|right| self.tree.part(right.start, right.end)),
                }),
                commas: &frame.commas,
                children: &children,
            },
        );
        self.push(node);
    }

    /// Ends the argument that is being read at `at`, or the block.
    fn finish_argument(&mut self, at: usize) {
        if self.expecting {
            if self.frame.held == Held::Nothing {
                self.tree.add_hole(HoleKind::MissingOperand, at);
                if self.frame.place == Place::Value {
                    self.tree.add_gap(self.previous, at);
                }
                self.miss(at);
                return;
            }
            self.miss_operand(at);
        }
        self.reduce(binding::BIND);
        match (self.frame.place, self.frame.held) {
            // A value stands where a comparison is needed.
            (Place::Condition, Held::Name(_) | Held::Other) => {
                self.tree.add_hole(HoleKind::MissingRelation, at);
                self.miss(at);
                self.build(SignKind::Join, None);
            }
            // A name stands where a binding is needed.
            (Place::Binding, Held::Name(name)) => {
                self.operands.pop();
                self.tree.add_hole(HoleKind::MissingRelation, at);
                self.miss(at);
                self.build(SignKind::Bind(Some(name)), None);
            }
            _ => {}
        }
    }

    /// What the next token is read as: the value of a binding is a value.
    fn read_as(&self) -> Place {
        match self.frame.held {
            Held::Bound => Place::Value,
            _ => self.frame.place,
        }
    }

    /// Notes `token` as invalid when nothing of its role can stand here.
    fn admit(&mut self, token: Token, role: Role) {
        let held = self.frame.held;
        let kind = match (self.read_as(), role) {
            (Place::Condition, _) if held == Held::Whole => InvalidKind::MisplacedCondition,
            (_, Role::Equals) => InvalidKind::MisplacedEquals,
            (Place::Condition, Role::Relation) if held != Held::Compared => return,
            (_, Role::Relation) => InvalidKind::MisplacedCondition,
            (Place::Value | Place::Condition, _) => return,
            (Place::Name | Place::Binding, Role::Name) if held == Held::Nothing => return,
            (Place::Name | Place::Binding, _) => InvalidKind::NotAName,
            _ => InvalidKind::UnexpectedToken,
        };
        self.invalid(kind, token);
    }

    /// Notes that the argument holds something that is not a bare name.
    fn hold(&mut self) {
        if matches!(
            self.frame.held,
            Held::Nothing | Held::Name(_) | Held::Unknown
        ) {
            self.frame.held = Held::Other;
        }
    }

    /// Before an operand: notes the missing operator when it follows
    /// another.
    fn join(&mut self, token: Token) {
        if !self.expecting {
            self.tree.add_hole(HoleKind::MissingOperator, token.start);
            self.reduce(SignKind::Join.binding());
            self.signs.push(Sign {
                kind: SignKind::Join,
                fragment: None,
            });
        }
    }

    /// Before a sign or a bracket that needs an operand on its left: notes
    /// the missing one.
    fn operand_before(&mut self, token: Token) {
        if self.expecting {
            self.miss_operand(token.start);
        }
    }

    /// Notes a missing value, whose hole is at `at`.
    fn miss_operand(&mut self, at: usize) {
        self.tree.add_hole(HoleKind::MissingOperand, at);
        self.tree.add_gap(self.previous, at);
        self.miss(at);
    }

    /// Puts a leaf without items in the place of what is missing.
    fn miss(&mut self, at: usize) {
        let leaf = self.tree.leaf(OpKind::Missing, at, at);
        self.push(leaf);
    }

    /// Separates the content before and after a character that nothing can
    /// read there.
    fn separate(&mut self, token: Token) {
        self.operand_before(token);
        self.hold();
        self.tree.add_unread(token.start, token.end);
        self.reduce(binding::SEPARATE);
        self.signs.push(Sign {
            kind: SignKind::Separate,
            fragment: None,
        });
        self.expecting = true;
    }

    fn sign(&mut self, kind: SignKind, token: Token) {
        self.signs.push(Sign {
            kind,
            fragment: Some(self.tree.part(token.start, token.end)),
        });
        self.expecting = true;
    }

    fn push(&mut self, operand: OpId) {
        self.operands.push(operand);
        self.expecting = false;
    }

    fn open(&mut self, bracket: Bracket, place: Place) {
        let frame = Frame {
            bracket,
            place,
            held: Held::Nothing,
            operands: self.operands.len(),
            signs: self.signs.len(),
            commas: Vec::new(),
            bound: Vec::new(),
        };
        self.outer.push(core::mem::replace(&mut self.frame, frame));
        self.expecting = true;
        self.deepen();
    }

    fn deepen(&mut self) {
        self.depth += 1;
        self.tree.add_depth(self.depth);
    }

    /// Gives the signs of the innermost bracket that bind at least as
    /// tightly as `least` their operands.
    fn reduce(&mut self, least: u8) {
        while self.signs.len() > self.frame.signs {
            let Some(sign) = self.signs.pop_if(|sign| sign.kind.binding() >= least) else {
                return;
            };
            self.build(sign.kind, sign.fragment);
        }
    }

    /// Makes a node of a sign and the operands on top of the stack.
    fn build(&mut self, kind: SignKind, sign: Option<Fragment>) {
        let (kind, name, operands) = match kind {
            SignKind::Bind(name) => (OpKind::Binding, name, 1),
            SignKind::Separate | SignKind::Join => (OpKind::Missing, None, 2),
            SignKind::Relation(op) => (OpKind::Relation(op), None, 2),
            SignKind::Binary(op) => (OpKind::Binary(op), None, 2),
            SignKind::Negate => {
                self.depth -= 1;
                (OpKind::Negate, None, 1)
            }
        };
        let children = self
            .operands
            .split_off(self.operands.len().saturating_sub(operands));
        let node = self.tree.node_of(
            kind,
            Parts {
                name: name.map(|name| (self.text(name), name.start)),
                sign,
                brackets: None,
                commas: &[],
                children: &children,
            },
        );
        self.push(node);
    }

    fn invalid(&mut self, kind: InvalidKind, token: Token) {
        self.tree.add_invalid(kind, token.start, token.end);
    }

    fn text(&self, token: Token) -> &'a [char] {
        self.chars.get(token.start..token.end).unwrap_or_default()
    }
}

/// What a token does in an argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// A bare name.
    Name,
    /// Any other operand, or an operator.
    Operand,
    Relation,
    Equals,
}

#[cfg(test)]
mod tests;
