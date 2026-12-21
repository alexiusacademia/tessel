//! Type checker: resolves names, infers and checks types, and enforces the
//! rules for views, state and bindings. Records the type of every expression
//! for code generation.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::ast::*;
use crate::builtins::{self, Builtins};
use crate::diag::{suggest, Diagnostic, Diagnostics};
use crate::source::Span;
use crate::types::*;

/// Result of checking a program: everything code generation needs.
pub struct Checked {
    pub types: HashMap<ExprId, Ty>,
    pub calls: HashMap<ExprId, CallInfo>,
    pub structs: Vec<StructDef>,
    pub enums: Vec<EnumDef>,
    /// Signatures of top-level functions.
    pub fns: HashMap<String, FnSig>,
    /// Type of each local variable, keyed by the span of its name.
    pub locals: HashMap<Span, Ty>,
    /// `for` loop variables (by name span) that are places in the list,
    /// so changing them changes the list.
    pub loop_places: HashSet<Span>,
    /// Those of `loop_places` that may be changed: by the loop's body, or
    /// through a loop over a list in them (`for k in n.kids { k += 1 }`
    /// changes `n` too). The others are only read, so their loops read the
    /// list where it is rather than make it the loop's own (issue #58).
    pub loop_writes: HashSet<Span>,
    /// The bodies (by span) of functions returning `View` that list several
    /// views: built like a view's body, all of them shown.
    pub view_lists: HashSet<Span>,
    /// Arguments given to `bind` parameters: the caller's variable they
    /// name is shared with the callee (so it lives in a box).
    pub bind_args: HashSet<ExprId>,
    /// The value of each `.tag(…)`, with the type of the selection it
    /// stands for: `.tag(Fruit.apple)` for a `Fruit?` is made a `Fruit?`,
    /// so that it compares with `.tag(nil)` and the selection (issue #90).
    pub tag_types: HashMap<ExprId, Ty>,
    /// The prelude's `SqlValue` enum: an `Int`, `Float`, `String`, `Bool` or
    /// `Data` (or an optional one) converts to it where it's wanted.
    pub sql_value: Option<usize>,
    /// Parameters of each user view.
    pub views: HashMap<String, Vec<ParamSig>>,
    /// Signatures of functions declared inside views: (view, function).
    pub view_fns: HashMap<(String, String), FnSig>,
    /// Functions declared inside functions, by the span of their name: the
    /// signature, and the parameters (for their default values).
    pub local_fns: HashMap<Span, (FnSig, Vec<Param>)>,
    /// The `kernel fn`s, by name (see docs/gpu.md).
    pub kernels: HashMap<String, KernelInfo>,
    pub ifaces: Vec<IfaceDef>,
    /// The type each `is` / `as?` checks for.
    pub cast_targets: HashMap<ExprId, Ty>,
    /// Where each `try` sends a failure.
    pub tries: HashMap<ExprId, TryTarget>,
    /// Which struct or enum conforms to which interface.
    pub conforms: Vec<(Ty, usize)>,
    /// What fits where the completion mark is (see `complete`), if the
    /// checker got there.
    pub completion: Option<Vec<Suggestion>>,
    /// Specialized copies of generic declarations, to compile along with the
    /// program's own items.
    pub instances: Vec<Rc<Item>>,
    /// For a REPL entry: what its statements declare and produce.
    pub repl: Option<ReplChecked>,
    /// The functions (of `fns`) that are constants: `let limit = 100` at the
    /// top of a file, and `static let` members.
    pub consts: HashSet<String>,
    /// The expressions that read a constant (`limit`, `Rect.zero`), and which.
    pub const_refs: HashMap<ExprId, String>,
    /// Each use of a name the program declares, and where it's declared:
    /// (the name where it's used, the name in its declaration). For editors
    /// (see `crate::navigate`).
    pub refs: Vec<(Span, Span)>,
    /// Where the program's functions, types, views and constants are
    /// declared: the name in each declaration.
    pub declared: Vec<Span>,
}

/// What the statements of a REPL entry leave behind.
#[derive(Clone, Debug, Default)]
pub struct ReplChecked {
    /// The variables they declare (name, type, declared with `var`), which
    /// later entries can use.
    pub vars: Vec<(String, Ty, bool)>,
    /// The type of the last statement, if it's an expression (`()` otherwise).
    pub result: Ty,
}

impl Default for Ty {
    fn default() -> Ty {
        Ty::Void
    }
}

/// The identifier `tessel complete` puts where the caret is, so the checker
/// can say what fits there.
pub const COMPLETION_MARK: &str = "__tessel_complete__";

/// Where a failure goes from `try`: returned (as the enclosing function's
/// `Result` type, or as its `Error?`), or, in `fn main`, reported with an
/// exit status of 1.
#[derive(Clone, Debug)]
pub enum TryTarget {
    Result(Ty),
    ErrorOpt(Ty),
    Exit,
}

/// A completion suggestion.
#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub label: String,
    /// A type or signature, shown next to the label.
    pub detail: String,
    pub kind: SuggestionKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionKind {
    Variable,
    Field,
    Method,
    Function,
    View,
    Modifier,
    Type,
    Case,
    Keyword,
}

impl SuggestionKind {
    pub fn name(self) -> &'static str {
        match self {
            SuggestionKind::Variable => "variable",
            SuggestionKind::Field => "field",
            SuggestionKind::Method => "method",
            SuggestionKind::Function => "function",
            SuggestionKind::View => "view",
            SuggestionKind::Modifier => "modifier",
            SuggestionKind::Type => "type",
            SuggestionKind::Case => "case",
            SuggestionKind::Keyword => "keyword",
        }
    }
}

const KEYWORDS: &[&str] = &[
    "let", "var", "state", "bind", "if", "else", "for", "in", "match", "return", "try", "while", "break", "continue", "fn", "struct", "enum", "interface", "view",
    "app", "true", "false", "nil", "async", "await", "static",
];

impl Checked {
    /// A type as written in Tessel, like `[Todo]` or `fn(Int) -> Bool`.
    pub fn show(&self, t: &Ty) -> String {
        match t {
            Ty::Error => "?".into(),
            Ty::Void => "()".into(),
            Ty::Int => "Int".into(),
            Ty::Float => "Float".into(),
            Ty::Float32 => "Float32".into(),
            Ty::Bool => "Bool".into(),
            Ty::Str => "String".into(),
            Ty::Data => "Data".into(),
            Ty::Range => "Range".into(),
            Ty::View => "View".into(),
            Ty::Any => "any value".into(),
            Ty::List(t) => format!("[{}]", self.show(t)),
            Ty::Dict(k, v) => format!("[{}: {}]", self.show(k), self.show(v)),
            Ty::Set(t) => format!("Set<{}>", self.show(t)),
            Ty::GpuBuffer(t) => format!("GPUBuffer<{}>", self.show(t)),
            Ty::Shared(t) => format!("Shared<{}>", self.show(t)),
            Ty::Opt(t) if matches!(**t, Ty::Fn(..)) => format!("({})?", self.show(t)),
            Ty::Opt(t) => format!("{}?", self.show(t)),
            Ty::Fn(ps, r) => {
                let ps: Vec<String> = ps.iter().map(|p| self.show(p)).collect();
                let ret = if **r == Ty::Void { String::new() } else { format!(" -> {}", self.show(r)) };
                format!("fn({}){ret}", ps.join(", "))
            }
            Ty::Struct(id) => self.structs[*id].name.clone(),
            Ty::Enum(id) => self.enums[*id].name.clone(),
            Ty::Iface(id) => self.ifaces[*id].name.clone(),
            Ty::Generic(_) => "T".into(),
        }
    }
}

/// What a block of views is the content of, which decides what may go in it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Content {
    /// A custom view's body (or content it's given): it may be shown anywhere.
    View,
    /// The `app`'s body: it may declare `Window`s.
    App,
    /// A container that lays out views (`VStack`, a popover, …).
    Layout,
    /// A menu's items (`.contextMenu`, `Menu`).
    Menu,
    /// `.menuBar`'s menus.
    MenuBar,
    /// A `Ribbon`'s tabs.
    Ribbon,
    /// A `RibbonTab`'s groups.
    RibbonTab,
    /// A `Table`'s columns.
    Table,
}

/// What a call expression resolved to.
#[derive(Clone, Debug)]
pub enum Callee {
    /// A top-level user function.
    Fn(String),
    /// A struct or enum method; the receiver is the callee's object.
    Method { owner: Ty, name: String },
    /// A method called through an interface value: the interface and the
    /// method's index in it.
    IfaceMethod { iface: usize, index: usize },
    /// A method called by bare name inside another method of the same type.
    SelfMethod { owner: Ty, name: String },
    /// A function declared inside a view.
    ViewFn(String),
    /// A function declared inside a function (`decl` is the span of its name).
    LocalFn { name: String, decl: Span },
    /// A method of a built-in type (`[T]`, `String`, `[K: V]`).
    Builtin { recv: Ty, name: String },
    /// `print`, `fetch`, `after`, `Int(…)`, `Float(…)`, `String(…)`.
    BuiltinFn(String),
    StructInit(usize),
    /// Enum id and case index.
    EnumCase(usize, usize),
    View(String),
    BuiltinView(String),
    Modifier(String),
    /// Calling a value of function type.
    Value,
}

/// Where each parameter's value comes from, in parameter order.
#[derive(Clone, Copy, Debug)]
pub enum ArgRef {
    /// Index into the call's argument list.
    Arg(usize),
    /// The trailing block.
    Trailing,
    /// Arguments `from..from + count`: the values of a variadic parameter.
    Many(usize, usize),
}

/// A `kernel fn`: how many axes its index has (1, 2 or 3), and the types
/// of its other parameters, in order.
#[derive(Clone, Debug)]
pub struct KernelInfo {
    pub dims: usize,
    pub params: Vec<Ty>,
    /// Whether its signature is a kernel's (without errors).
    pub valid: bool,
}

#[derive(Clone, Debug)]
pub struct CallInfo {
    pub callee: Callee,
    /// `None` means the parameter's default value is used.
    pub args: Vec<Option<ArgRef>>,
}

#[derive(Default)]
struct CallFrame {
    callee: Option<Callee>,
    args: Vec<Option<ArgRef>>,
}

/// Checks a whole program. With `require_entry`, it must have an `app` or a `fn main()`.
pub fn check_program(program: &Program, diags: &mut Diagnostics, require_entry: bool) -> Checked {
    check(program, diags, require_entry, None)
}

/// Checks the program of a REPL entry, whose statements are the body of the
/// function `REPL_FN` and whose parameters are the session's variables
/// (those in `mutable` were declared with `var`).
pub fn check_repl(program: &Program, diags: &mut Diagnostics, mutable: HashSet<String>) -> Checked {
    check(program, diags, false, Some(mutable))
}

fn check(program: &Program, diags: &mut Diagnostics, require_entry: bool, repl: Option<HashSet<String>>) -> Checked {
    let enums = builtins::enums();
    let structs = builtins::structs();
    let mut globals = HashMap::new();
    for (i, e) in enums.iter().enumerate() {
        globals.insert(e.name.clone(), Global::Enum(i));
    }
    for (i, s) in structs.iter().enumerate() {
        globals.insert(s.name.clone(), Global::Struct(i));
    }
    let builtins = Builtins::standard();
    let mut c = Checker {
        in_kernel: false,
        diags,
        builtins,
        structs,
        enums,
        fns: Vec::new(),
        views: Vec::new(),
        globals,
        user_spans: HashMap::new(),
        scopes: Vec::new(),
        returns: Vec::new(),
        tag_ty: None,
        content: Content::View,
        next_content: None,
        types: HashMap::new(),
        calls: HashMap::new(),
        frames: Vec::new(),
        locals: HashMap::new(),
        loop_places: HashSet::new(),
        loop_writes: HashSet::new(),
        loop_parent: HashMap::new(),
        loop_consts: HashMap::new(),
        view_lists: HashSet::new(),
        open_view_ifs: HashSet::new(),
        tag_types: HashMap::new(),
        bind_args: HashSet::new(),
        sql_value: None,
        view_fns: HashMap::new(),
        local_fns: HashMap::new(),
        kernels: HashMap::new(),
        completion: None,
        ifaces: Vec::new(),
        cast_targets: HashMap::new(),
        conforms: Vec::new(),
        loops: 0,
        outer_loops: 0,
        view_lets: HashSet::new(),
        in_main: false,
        tries: HashMap::new(),
        templates: Vec::new(),
        type_params: Vec::new(),
        specialized: HashMap::new(),
        instance_of: HashMap::new(),
        pending: std::collections::VecDeque::new(),
        instances: Vec::new(),
        fn_items: Vec::new(),
        template_copy: false,
        next_id: 0,
        private: program.private.clone(),
        public: program.public.clone(),
        repl_mutable: repl,
        repl: None,
        const_decls: HashMap::new(),
        const_state: HashMap::new(),
        const_refs: HashMap::new(),
        refs: Vec::new(),
        waits: Vec::new(),
    };
    c.next_id = program.next_id;
    let ids = c.collect(&program.items, require_entry);
    c.check_templates();
    c.signatures(&program.items, &ids);
    // The prelude's `SqlValue`, which plain values convert to (see `fits`).
    c.sql_value = c.enums.iter().position(|e| e.name == "SqlValue" && e.span.is_some_and(|s| s.file == crate::source::PRELUDE_FILE));
    c.check_main(&program.items, require_entry);
    c.bodies(&program.items, &ids);
    c.check_pending();
    c.check_recursive_structs();
    c.check_conformance();
    let fns = c.fn_items.iter().map(|(name, id)| (name.clone(), c.fns[*id].clone())).collect();
    let consts = c.fn_items.iter().filter(|(_, id)| c.const_decls.contains_key(id)).map(|(name, _)| name.clone()).collect();
    Checked {
        consts,
        const_refs: c.const_refs,
        refs: c.refs,
        declared: c.user_spans.values().copied().collect(),
        types: c.types,
        calls: c.calls,
        structs: c.structs,
        enums: c.enums,
        fns,
        locals: c.locals,
        loop_places: c.loop_places,
        loop_writes: c.loop_writes,
        view_lists: c.view_lists,
        bind_args: c.bind_args,
        tag_types: c.tag_types,
        sql_value: c.sql_value,
        views: program
            .items
            .iter()
            .zip(&ids)
            .filter_map(|(item, id)| match (item, id) {
                (Item::View(v), Some(id)) => Some((v.name.name.clone(), c.views[*id].clone())),
                _ => None,
            })
            .collect(),
        view_fns: c.view_fns,
        local_fns: c.local_fns,
        kernels: c.kernels,
        conforms: c.conforms.iter().map(|(t, i, _)| (t.clone(), *i)).collect(),
        ifaces: c.ifaces,
        cast_targets: c.cast_targets,
        tries: c.tries,
        completion: c.completion,
        instances: c.instances,
        repl: c.repl,
    }
}

/// A generic declaration: its parameters, and whether checking it on its own
/// found errors (then its copies aren't checked again, to not repeat them).
struct Template {
    item: Rc<Item>,
    params: Vec<usize>,
    had_errors: bool,
}

/// A type parameter (`Ty::Generic(index)`).
struct TypeParam {
    name: String,
    /// The interface it must conform to.
    constraint: Option<usize>,
}

/// A specialized copy whose bodies still have to be checked.
struct Pending {
    item: Rc<Item>,
    id: Option<usize>,
    template: usize,
    /// All its type arguments are real types (it's compiled).
    concrete: bool,
    name: String,
    /// Where it was first needed.
    used_at: Span,
}

#[derive(Clone, Copy, Debug)]
enum Global {
    Struct(usize),
    Enum(usize),
    Iface(usize),
    /// A generic declaration (index into the templates).
    GenericFn(usize),
    GenericStruct(usize),
    GenericEnum(usize),
    Fn(usize),
    /// A constant (`let limit = 100` at the top of a file, a `static let`):
    /// the index of the function that works it out.
    Const(usize),
    View(usize),
    App,
}

/// Whether a constant's value has been checked (which gives its type).
#[derive(Clone, Copy, PartialEq)]
enum ConstState {
    Checking,
    Done,
}

/// Whether the code being checked can `await`.
#[derive(Clone, Copy, PartialEq)]
enum Wait {
    No,
    /// The body of an `async fn`.
    Yes,
    /// A block (`{ … }`): it can, if it doesn't produce a value. Whether it
    /// did `await`.
    Block(bool),
}

#[derive(Clone, Debug)]
enum Kind {
    Let,
    Var,
    State,
    Bind,
    Param,
    /// Loop variable over a list that can be changed: itself changeable.
    LoopPlace,
    /// Loop variable over a value that can't be changed.
    LoopLet,
    Field,
    SelfValue,
    Fn(FnSig, FnOrigin),
    /// A computed property of the type whose method is being checked.
    Prop(Ty),
}

#[derive(Clone, Debug)]
enum FnOrigin {
    Method(Ty),
    View,
    /// Declared inside a function; the span of its name.
    Local(Span),
}

#[derive(Clone, Debug)]
struct Local {
    name: String,
    ty: Ty,
    kind: Kind,
    span: Span,
}

enum PlaceErr {
    NotPlace,
    /// `data[i]`: a byte can be set (`data[i] = 7`), but isn't storage of
    /// its own to pass to `bind` or to call a method that changes it on.
    Byte,
    Const { what: String, decl: Span, help: &'static str },
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Value,
    Content,
}

const PRIMITIVES: &[&str] = &["Int", "Float", "Float32", "Bool", "String", "Data", "Range", "View"];
const MUTATING: &[&str] =
    &["append", "insert", "remove", "removeAll", "removeValue", "removeFirst", "removeLast", "appendAll"];

struct Checker<'a> {
    /// Checking a `kernel fn`'s body (see docs/gpu.md): numbers with a point
    /// are `Float32`s, and only the GPU subset is allowed.
    in_kernel: bool,
    /// Checking a REPL entry: the session's variables declared with `var`.
    repl_mutable: Option<HashSet<String>>,
    repl: Option<ReplChecked>,
    diags: &'a mut Diagnostics,
    builtins: Builtins,
    structs: Vec<StructDef>,
    enums: Vec<EnumDef>,
    fns: Vec<FnSig>,
    views: Vec<Vec<ParamSig>>,
    globals: HashMap<String, Global>,
    /// Declaration spans of user-defined globals.
    user_spans: HashMap<String, Span>,
    scopes: Vec<Vec<Local>>,
    /// Return type of each enclosing function or closure.
    returns: Vec<Ty>,
    /// Inside a `Picker`'s content: the type `.tag(…)` expects.
    tag_ty: Option<Ty>,
    /// What the views being checked are the content of.
    content: Content,
    /// What the next content block checked is the content of (set by the
    /// call it's given to).
    next_content: Option<Content>,
    types: HashMap<ExprId, Ty>,
    calls: HashMap<ExprId, CallInfo>,
    /// One frame per call being checked, innermost last.
    frames: Vec<CallFrame>,
    locals: HashMap<Span, Ty>,
    loop_places: HashSet<Span>,
    loop_writes: HashSet<Span>,
    /// A loop variable over a list in another loop variable (`k` in
    /// `for k in n.kids`): changing it changes that one (`n`) too.
    loop_parent: HashMap<Span, Span>,
    /// Loop variables (by name span) over a list in a constant or a
    /// parameter, with why the list can't change: so changing one says so.
    loop_consts: HashMap<Span, (String, Span, &'static str)>,
    view_lists: HashSet<Span>,
    tag_types: HashMap<ExprId, Ty>,
    /// The `if`s without `else` (by their `then` block's span) that end a
    /// function returning `View`: they show their views or nothing, as in
    /// a view's body, and make the function list its views.
    open_view_ifs: HashSet<Span>,
    bind_args: HashSet<ExprId>,
    sql_value: Option<usize>,
    view_fns: HashMap<(String, String), FnSig>,
    local_fns: HashMap<Span, (FnSig, Vec<Param>)>,
    kernels: HashMap<String, KernelInfo>,
    completion: Option<Vec<Suggestion>>,
    ifaces: Vec<IfaceDef>,
    cast_targets: HashMap<ExprId, Ty>,
    /// (type, interface, where the type says it conforms)
    conforms: Vec<(Ty, usize, Span)>,
    /// How many loops enclose the code being checked, within the current
    /// function or closure (`break` and `continue` need one).
    loops: usize,
    /// Loops outside the closures being checked (which `break` can't leave).
    outer_loops: usize,
    /// `let`s declared in view bodies (changing one needs `state`, not `var`).
    view_lets: HashSet<Span>,
    /// Checking `fn main`'s own body (where `try` exits on a failure).
    in_main: bool,
    tries: HashMap<ExprId, TryTarget>,
    templates: Vec<Template>,
    type_params: Vec<TypeParam>,
    /// Specialized copies made so far, by template and type arguments.
    specialized: HashMap<String, String>,
    /// Each copy's template and type arguments, by the copy's name.
    instance_of: HashMap<String, (usize, Vec<Ty>)>,
    pending: std::collections::VecDeque<Pending>,
    instances: Vec<Rc<Item>>,
    /// Functions to compile: the program's, and specialized copies.
    fn_items: Vec<(String, usize)>,
    /// Set while a generic declaration is registered for checking on its own.
    template_copy: bool,
    next_id: ExprId,
    /// Name spans of members marked `private` (usable only in their own file).
    private: HashSet<Span>,
    /// Name spans of declarations marked `public`.
    public: HashSet<Span>,
    /// The program's constants, by function index.
    const_decls: HashMap<usize, Rc<FnDecl>>,
    const_state: HashMap<usize, ConstState>,
    const_refs: HashMap<ExprId, String>,
    refs: Vec<(Span, Span)>,
    /// For each function and block around the code being checked,
    /// innermost last.
    waits: Vec<Wait>,
}

impl Checker<'_> {
    // ===== errors and type display =====

    fn error(&mut self, span: Span, msg: impl Into<String>) -> &mut Diagnostic {
        self.diags.push(Diagnostic::error(span, msg));
        self.diags.list.last_mut().unwrap()
    }

    fn show(&self, t: &Ty) -> String {
        match t {
            Ty::Error => "?".into(),
            Ty::Void => "()".into(),
            Ty::Int => "Int".into(),
            Ty::Float => "Float".into(),
            Ty::Float32 => "Float32".into(),
            Ty::Bool => "Bool".into(),
            Ty::Str => "String".into(),
            Ty::Data => "Data".into(),
            Ty::Range => "Range".into(),
            Ty::View => "View".into(),
            Ty::Any => "any value".into(),
            Ty::List(t) => format!("[{}]", self.show(t)),
            Ty::Dict(k, v) => format!("[{}: {}]", self.show(k), self.show(v)),
            Ty::Set(t) => format!("Set<{}>", self.show(t)),
            Ty::GpuBuffer(t) => format!("GPUBuffer<{}>", self.show(t)),
            Ty::Shared(t) => format!("Shared<{}>", self.show(t)),
            Ty::Opt(t) if matches!(**t, Ty::Fn(..)) => format!("({})?", self.show(t)),
            Ty::Opt(t) => format!("{}?", self.show(t)),
            Ty::Fn(ps, r) => {
                let ps: Vec<String> = ps.iter().map(|p| self.show(p)).collect();
                let ret = if **r == Ty::Void { String::new() } else { format!(" -> {}", self.show(r)) };
                format!("fn({}){ret}", ps.join(", "))
            }
            Ty::Struct(id) => self.structs[*id].name.clone(),
            Ty::Enum(id) => self.enums[*id].name.clone(),
            Ty::Iface(id) => self.ifaces[*id].name.clone(),
            Ty::Generic(k) => self.type_params[*k].name.clone(),
        }
    }

    /// "`Int`", or "no value" for `()`.
    fn a(&self, t: &Ty) -> String {
        if *t == Ty::Void { "no value".into() } else { format!("`{}`", self.show(t)) }
    }

    fn mismatch(&mut self, span: Span, expected: &Ty, found: &Ty) {
        if expected.has_error() || found.has_error() {
            return;
        }
        let msg = format!("expected {}, found {}", self.a(expected), self.a(found));
        let label = if *found == Ty::Void {
            "this doesn't produce a value".to_string()
        } else {
            format!("this is {}", self.a(found))
        };
        let help = match (expected, found) {
            (Ty::Float, Ty::Int) => Some("convert it with `Float(…)`".to_string()),
            (Ty::Int, Ty::Float) => Some("convert it with `Int(…)`, which drops the fraction".to_string()),
            (Ty::Str, Ty::Int | Ty::Float | Ty::Bool) => Some("turn it into text with \"{…}\"".to_string()),
            (e, Ty::Opt(inner)) if self.fits(inner, e) => Some(
                "this value might be `nil`; unwrap it with `if let`, or give a default with `?? …`".to_string(),
            ),
            (Ty::Enum(id), _) if Some(*id) == self.sql_value => {
                Some("a value for SQL is an `Int`, `Float`, `String`, `Bool` or `Data` (or `nil`, for null); give one of its fields".to_string())
            }
            _ => None,
        };
        let d = self.error(span, msg);
        d.label(label);
        if let Some(h) = help {
            d.help(h);
        }
    }

    /// The name at `at` is a use of what's declared at `decl` (see
    /// `Checked::refs`). Not of what the program doesn't declare itself: a
    /// built-in, or something of the prelude.
    fn note(&mut self, at: Span, decl: Span) {
        let mask = crate::source::FILE_MASK;
        // (A specialized copy of generic code is the same code.)
        let plain = |s: Span| Span { file: s.file & mask, ..s };
        let (at, decl) = (plain(at), plain(decl));
        if decl.hi > decl.lo && at.hi > at.lo && decl.file != crate::source::PRELUDE_FILE && at != decl {
            self.refs.push((at, decl));
        }
    }

    /// The name at `at` is a use of the program's `name`: a function, a
    /// type, a view or a constant.
    fn note_global(&mut self, at: Span, name: &str) {
        // (A specialized copy of a generic declaration is known by the
        // declaration's own name.)
        let name = match self.instance_of.get(name) {
            Some((template, _)) => self.template_name(*template),
            None => name.to_string(),
        };
        if let Some(decl) = self.user_spans.get(&name).copied() {
            self.note(at, decl);
        }
    }

    /// A `private` member (declared at `decl`) used at `at`, in another file.
    fn check_private_member(&mut self, what: &str, owner: &str, decl: Span, at: Span) {
        self.note(at, decl);
        let mask = crate::source::FILE_MASK;
        if self.private.contains(&decl) && decl.file & mask != at.file & mask {
            self.error(at, format!("{what} is private to the file that declares `{owner}`"))
                .note_at(decl, "declared here")
                .help("remove `private` from it to use it in other files");
        }
    }

    // ===== scopes =====

    fn lookup(&self, name: &str) -> Option<&Local> {
        self.scopes.iter().rev().flat_map(|s| s.iter().rev()).find(|l| l.name == name)
    }

    fn declare(&mut self, name: &Ident, ty: Ty, kind: Kind) {
        if name.name == "_" {
            return;
        }
        self.locals.insert(name.span, ty.clone());
        if matches!(kind, Kind::LoopPlace) {
            self.loop_places.insert(name.span);
        }
        let scope = self.scopes.last_mut().expect("no scope");
        if let Some(prev) = scope.iter().find(|l| l.name == name.name) {
            let prev = prev.span;
            self.error(name.span, format!("`{}` is already declared here", name.name))
                .label("declared again")
                .note_at(prev, "first declared here")
                .help("use a different name");
        }
        self.scopes.last_mut().unwrap().push(Local { name: name.name.clone(), ty, kind, span: name.span });
    }

    /// A loop over a list in a constant or parameter: see `loop_consts`.
    fn note_loop_const(&mut self, var: &Ident, iter: &Expr) {
        if let Err(PlaceErr::Const { what, decl, help }) = self.place(iter) {
            let what = match iter.kind {
                ExprKind::Name(_) => format!("an item of {what}"),
                _ => format!("an item of a list in {what}"),
            };
            self.loop_consts.insert(var.span, (what, decl, help));
        }
    }

    /// A loop over a list in another loop variable: see `loop_parent`.
    fn note_loop_parent(&mut self, var: &Ident, iter: &Expr) {
        if let Some(l) = root_name(iter).and_then(|n| self.lookup(n))
            && matches!(l.kind, Kind::LoopPlace)
        {
            self.loop_parent.insert(var.span, l.span);
        }
    }

    /// `e` (a place) is changed: if it's in a loop variable, so is the
    /// loop variable (and those it is in).
    fn note_write(&mut self, e: &Expr) {
        let Some(l) = root_name(e).and_then(|n| self.lookup(n)) else { return };
        if !matches!(l.kind, Kind::LoopPlace) {
            return;
        }
        let mut at = Some(l.span);
        while let Some(span) = at {
            self.loop_writes.insert(span);
            at = self.loop_parent.get(&span).copied();
        }
    }

    fn with_scope<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        self.scopes.push(Vec::new());
        let r = f(self);
        self.scopes.pop();
        r
    }

    /// Every name visible here, for "did you mean" suggestions.
    fn visible_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.scopes.iter().flatten().map(|l| l.name.clone()).collect();
        names.extend(self.globals.keys().filter(|n| !n.starts_with('(')).cloned());
        names.extend(builtins::VIEW_NAMES.iter().chain(builtins::FUNCTION_NAMES).map(|s| s.to_string()));
        names
    }

    fn unknown_name(&mut self, name: &str, span: Span) {
        let names = self.visible_names();
        let hint = suggest(name, names.iter().map(String::as_str)).map(|s| format!("did you mean `{s}`?"));
        let d = self.error(span, format!("cannot find `{name}`"));
        d.label("not found");
        if let Some(h) = hint {
            d.help(h);
        }
    }

    // ===== pass 1: collect global names =====

    fn collect(&mut self, items: &[Item], require_entry: bool) -> Vec<Option<usize>> {
        let mut ids = Vec::new();
        let mut app: Option<Span> = None;
        for item in items {
            let name = item.name();
            let builtin = PRIMITIVES.contains(&name.name.as_str())
                || (builtins::VIEW_NAMES.contains(&name.name.as_str()) && !builtins::YIELDING_VIEWS.contains(&name.name.as_str()))
                || builtins::FUNCTION_NAMES.contains(&name.name.as_str())
                || (self.globals.contains_key(&name.name) && !self.user_spans.contains_key(&name.name));
            if builtin {
                self.error(name.span, format!("`{}` is a built-in name and can't be redeclared", name.name))
                    .help("choose a different name");
                ids.push(None);
                continue;
            }
            if let Some(prev) = self.user_spans.get(&name.name).copied() {
                self.error(name.span, format!("`{}` is declared more than once", name.name))
                    .label("declared again")
                    .note_at(prev, "first declared here")
                    .help("names must be unique across all files in the program");
                ids.push(None);
                continue;
            }
            let generics = match item {
                Item::Fn(f) => Some(&f.generics),
                Item::Struct(d) => Some(&d.generics),
                Item::Enum(d) => Some(&d.generics),
                _ => None,
            };
            if let Some(g) = generics.filter(|g| !g.is_empty()) {
                let t = self.templates.len();
                self.templates.push(Template { item: Rc::new(item.clone()), params: Vec::new(), had_errors: false });
                let _ = g;
                let global = match item {
                    Item::Fn(_) => Global::GenericFn(t),
                    Item::Struct(_) => Global::GenericStruct(t),
                    _ => Global::GenericEnum(t),
                };
                self.globals.insert(name.name.clone(), global);
                self.user_spans.insert(name.name.clone(), name.span);
                ids.push(None);
                continue;
            }
            let (global, id) = match item {
                Item::Struct(d) => {
                    let span = d.name.span;
                    self.structs.push(StructDef { name: d.name.name.clone(), span, fields: vec![], methods: vec![] });
                    (Global::Struct(self.structs.len() - 1), Some(self.structs.len() - 1))
                }
                Item::Enum(d) => {
                    let span = Some(d.name.span);
                    self.enums.push(EnumDef { name: d.name.name.clone(), span, cases: vec![], methods: vec![] });
                    (Global::Enum(self.enums.len() - 1), Some(self.enums.len() - 1))
                }
                Item::Interface(d) => {
                    self.ifaces.push(IfaceDef {
                        name: d.name.name.clone(),
                        span: d.name.span,
                        methods: vec![],
                        mutating: vec![],
                        props: vec![],
                    });
                    (Global::Iface(self.ifaces.len() - 1), Some(self.ifaces.len() - 1))
                }
                Item::Fn(f) => {
                    self.fns.push(FnSig { params: vec![], ret: Ty::Void });
                    let id = self.fns.len() - 1;
                    if !self.template_copy {
                        self.fn_items.push((f.name.name.clone(), id));
                    }
                    if f.constant {
                        self.const_decls.insert(id, Rc::new(f.clone()));
                        (Global::Const(id), Some(id))
                    } else {
                        (Global::Fn(id), Some(id))
                    }
                }
                Item::View(_) => {
                    self.views.push(Vec::new());
                    (Global::View(self.views.len() - 1), Some(self.views.len() - 1))
                }
                Item::App(_) => {
                    if let Some(first) = app {
                        self.error(name.span, "a program can only have one `app`")
                            .note_at(first, "the first `app` is here")
                            .help("turn this one into a `view` and show it from the app");
                    }
                    app.get_or_insert(name.span);
                    (Global::App, None)
                }
            };
            self.globals.insert(name.name.clone(), global);
            self.user_spans.insert(name.name.clone(), name.span);
            ids.push(id);
        }
        let has_main = items.iter().any(|i| matches!(i, Item::Fn(f) if f.name.name == "main"));
        if require_entry && app.is_none() && !has_main {
            self.error(Span::default(), "this program has no entry point")
                .help("add an `app`, like `app Hello { Text(\"Hello\") }`, or a `fn main() { … }`");
        }
        if let (Some(app), true) = (app, has_main) {
            self.error(app, "a program can have an `app` or a `fn main()`, but not both")
                .help("remove `fn main()`; the `app` is where the program starts");
        }
        ids
    }

    // ===== pass 2: signatures =====

    /// Records the interfaces in `: A, B` after a struct or enum name.
    fn conformances(&mut self, names: &[Ident], ty: Ty) {
        for n in names {
            self.note_global(n.span, &n.name);
            match self.globals.get(&n.name).copied() {
                Some(Global::Iface(i)) => {
                    if self.conforms.iter().any(|(t, j, _)| *t == ty && *j == i) {
                        self.error(n.span, format!("`{}` is listed twice", n.name));
                    } else {
                        self.conforms.push((ty.clone(), i, n.span));
                    }
                }
                Some(_) => {
                    self.error(n.span, format!("`{}` isn't an interface", n.name))
                        .help("only interfaces can go after `:`, like `struct Circle: Shape`");
                }
                None => {
                    self.error(n.span, format!("unknown interface `{}`", n.name))
                        .help(format!("declare it: `interface {} {{ fn … }}`", n.name));
                }
            }
        }
    }

    /// Each type has every method its interfaces require, with the same
    /// parameters and result, and those methods don't change the value.
    fn check_conformance(&mut self) {
        let conforms = self.conforms.clone();
        for (ty, iface, span) in conforms {
            let (tname, methods) = match &ty {
                Ty::Struct(id) => (self.structs[*id].name.clone(), self.structs[*id].methods.clone()),
                Ty::Enum(id) => (self.enums[*id].name.clone(), self.enums[*id].methods.clone()),
                _ => continue,
            };
            let iname = self.ifaces[iface].name.clone();
            for (mname, want) in self.ifaces[iface].methods.clone() {
                let wanted = format!("fn {mname}{}", self.sig_text(&want.params, &want.ret));
                let Some(m) = methods.iter().find(|m| m.name == mname) else {
                    self.error(span, format!("`{tname}` says it's a `{iname}`, but has no method `{mname}`"))
                        .help(format!("add it to `{tname}`: `{wanted} {{ … }}`"));
                    continue;
                };
                let same_params = m.sig.params.len() == want.params.len()
                    && m.sig.params.iter().zip(&want.params).all(|(a, b)| {
                        a.label == b.label && a.unlabeled == b.unlabeled && a.ty == b.ty && a.bind == b.bind && a.variadic == b.variadic
                    });
                if !same_params || m.sig.ret != want.ret {
                    let have = format!("fn {mname}{}", self.sig_text(&m.sig.params, &m.sig.ret));
                    self.error(m.span, format!("`{mname}` doesn't match what `{iname}` requires"))
                        .label(format!("this is `{have}`"))
                        .help(format!("`{iname}` requires `{wanted}`"));
                }
            }
            for (pname, pty) in self.ifaces[iface].props.clone() {
                let wanted = format!("{pname}: {}", self.show(&pty));
                let field = match &ty {
                    Ty::Struct(id) => self.structs[*id].fields.iter().find(|f| f.name == pname).map(|f| (f.ty.clone(), f.span)),
                    _ => {
                        self.error(span, format!("`{tname}` is an enum, so it can't have the property `{pname}` that `{iname}` requires"))
                            .help("only structs have fields; make it a struct, or require a method in the interface");
                        continue;
                    }
                };
                match field {
                    None if methods.iter().any(|m| m.prop && m.name == pname) => {
                        let at = methods.iter().find(|m| m.name == pname).unwrap().span;
                        self.error(at, format!("`{iname}` requires `{pname}` to be a field, and this is a computed property"))
                            .help(format!("store it in a field (`{wanted}`), or require a method in `{iname}` instead: `fn {pname}() -> …`"));
                    }
                    None => {
                        self.error(span, format!("`{tname}` says it's a `{iname}`, but has no field `{pname}`"))
                            .help(format!("add it to `{tname}`: `{wanted}`"));
                    }
                    Some((ft, fspan)) if ft != pty => {
                        let have = self.show(&ft);
                        self.error(fspan, format!("`{pname}` doesn't match what `{iname}` requires"))
                            .label(format!("this is `{have}`"))
                            .help(format!("`{iname}` requires `{wanted}`"));
                    }
                    Some(_) => {}
                }
            }
        }
    }

    /// Does `found` fit where `expected` is wanted (including a type that
    /// conforms to an expected interface)?
    fn fits(&self, found: &Ty, expected: &Ty) -> bool {
        self.converts_to_sql(found, expected) || fits_with(found, expected, &self.conforms)
    }

    /// An `Int`, `Float`, `String`, `Bool` or `Data` (or an optional one)
    /// where a `SqlValue` is wanted, or a list of them where `[SqlValue]` is.
    fn converts_to_sql(&self, found: &Ty, expected: &Ty) -> bool {
        let Some(id) = self.sql_value else { return false };
        let plain = |t: &Ty| matches!(t, Ty::Int | Ty::Float | Ty::Str | Ty::Bool | Ty::Data);
        let value = |t: &Ty| plain(t) || matches!(t, Ty::Opt(inner) if plain(inner));
        match (found, expected) {
            (_, Ty::Enum(e)) if *e == id => value(found),
            (Ty::List(f), Ty::List(e)) if **e == Ty::Enum(id) => value(f),
            _ => false,
        }
    }

    fn resolve(&mut self, t: &TypeExpr) -> Ty {
        match t {
            TypeExpr::Named(id) => match id.name.as_str() {
                "Int" => Ty::Int,
                "Float" => Ty::Float,
                "Float32" => Ty::Float32,
                "Bool" => Ty::Bool,
                "String" => Ty::Str,
                "Data" => Ty::Data,
                "Range" => Ty::Range,
                "View" => Ty::View,
                "Set" => {
                    self.error(id.span, "`Set` needs the type of its items, like `Set<Int>`");
                    Ty::Error
                }
                "GPUBuffer" => {
                    self.error(id.span, "`GPUBuffer` needs the type of its numbers, like `GPUBuffer<Float32>`");
                    Ty::Error
                }
                "Shared" => {
                    self.error(id.span, "`Shared` needs the type of its value, like `Shared<Int>`");
                    Ty::Error
                }
                "$error" => Ty::Error,
                name if name.starts_with('$') => Ty::Generic(name[1..].parse().unwrap_or(0)),
                name => match {
                    self.note_global(id.span, name);
                    self.globals.get(name)
                } {
                    Some(Global::GenericStruct(t) | Global::GenericEnum(t)) => {
                        let t = *t;
                        let params: Vec<String> =
                            self.templates[t].params.iter().map(|&k| self.type_params[k].name.clone()).collect();
                        self.error(id.span, format!("`{name}` needs its type arguments, like `{name}<{}>`", params.join(", ")))
                            .help("write the types for its parameters, like `Stack<Int>`");
                        Ty::Error
                    }
                    Some(Global::GenericFn(_)) => {
                        self.error(id.span, format!("`{name}` is not a type"));
                        Ty::Error
                    }
                    Some(Global::Struct(i)) => Ty::Struct(*i),
                    Some(Global::Enum(i)) => Ty::Enum(*i),
                    Some(Global::Iface(i)) => Ty::Iface(*i),
                    Some(Global::View(_)) => {
                        self.error(id.span, format!("`{name}` is a view, not a type"))
                            .help("use `View` for a parameter that accepts any view");
                        Ty::Error
                    }
                    Some(Global::Fn(_) | Global::Const(_) | Global::App) => {
                        self.error(id.span, format!("`{name}` is not a type"));
                        Ty::Error
                    }
                    None => {
                        let mut names: Vec<&str> = PRIMITIVES.to_vec();
                        let types: Vec<String> = self
                            .globals
                            .iter()
                            .filter(|(_, g)| matches!(g, Global::Struct(_) | Global::Enum(_) | Global::Iface(_)))
                            .map(|(n, _)| n.clone())
                            .collect();
                        names.extend(types.iter().map(String::as_str));
                        let hint = suggest(name, names).map(|s| format!("did you mean `{s}`?"));
                        let d = self.error(id.span, format!("unknown type `{name}`"));
                        d.label("not a known type");
                        if let Some(h) = hint {
                            d.help(h);
                        }
                        Ty::Error
                    }
                },
            },
            TypeExpr::Generic(id, args, span) if id.name == "Set" => self.set_type(args, *span),
            TypeExpr::Generic(id, args, span) if id.name == "GPUBuffer" => self.gpu_buffer_type(args, *span),
            TypeExpr::Generic(id, args, span) if id.name == "Shared" => self.shared_type(args, *span),
            TypeExpr::Generic(id, args, span) => self.generic_name_ty(&id.name, args, *span),
            TypeExpr::List(t, _) => Ty::list(self.resolve(t)),
            TypeExpr::Dict(kt, v, _) => {
                let k = self.resolve(kt);
                self.check_key(&k, kt.span());
                let v = self.resolve(v);
                Ty::Dict(Box::new(k), Box::new(v))
            }
            TypeExpr::Optional(t, _) => Ty::opt(self.resolve(t)),
            TypeExpr::Fn(ps, r, _) => {
                let ps = ps.iter().map(|p| self.resolve(p)).collect();
                let r = r.as_ref().map_or(Ty::Void, |r| self.resolve(r));
                Ty::Fn(ps, Box::new(r))
            }
        }
    }

    /// Only functions and methods take any number of values.
    fn no_variadic(&mut self, params: &[Param], what: &str) {
        for p in params.iter().filter(|p| p.variadic) {
            self.error(p.span, format!("{what} can't take any number of values"))
                .label("`...` is for functions and methods")
                .help(format!("take a list instead: `{}: [Type]`", p.name.name));
        }
    }

    fn params_sig(&mut self, params: &[Param], allow_bind: bool) -> Vec<ParamSig> {
        let mut seen: HashMap<&str, Span> = HashMap::new();
        let mut out = Vec::new();
        for p in params {
            if let Some(prev) = seen.insert(&p.name.name, p.name.span) {
                self.error(p.name.span, format!("parameter `{}` is declared twice", p.name.name))
                    .note_at(prev, "first declared here");
            }
            if p.bind && !allow_bind {
                self.error(p.span, "`bind` parameters are only allowed on views, top-level functions and methods")
                    .help("remove `bind`; this receives a copy of the value");
            }
            if let (true, true, Some(d)) = (p.bind, allow_bind, &p.default) {
                self.error(d.span, "a `bind` parameter can't have a default value")
                    .label("there's no variable to change when it's left out")
                    .help("remove the default, or the `bind`");
            }
            let mut ty = self.resolve(&p.ty);
            if p.bind && ty == Ty::View {
                self.error(p.span, "a `View` can't be bound").help("remove `bind`");
            }
            if p.variadic {
                if let Some(first) = params.iter().find(|q| q.variadic).filter(|q| !std::ptr::eq(*q, p)) {
                    self.error(p.span, "a function can have only one parameter that takes any number of values")
                        .note_at(first.span, "this one already does")
                        .help("take a list instead: `name: [Type]`");
                }
                if p.bind {
                    self.error(p.span, "a parameter that takes any number of values can't be `bind`")
                        .help("remove `bind`, or take one value");
                }
                if let Some(d) = &p.default {
                    self.error(d.span, "a parameter that takes any number of values can't have a default value")
                        .label("left out, it's an empty list")
                        .help("remove the default");
                }
                ty = Ty::list(ty);
            }
            out.push(ParamSig {
                label: p.name.name.clone(),
                unlabeled: p.unlabeled,
                ty,
                has_default: p.default.is_some(),
                bind: p.bind && allow_bind && !p.variadic,
                variadic: p.variadic,
                sets_tag: false,
                tag_fn: false,
                rows: false,
                span: p.name.span,
            });
        }
        out
    }

    /// `allow_bind`: it's a top-level function or a method, which can
    /// change the caller's values (see `ParamSig::bind`).
    ///
    /// An `async fn` is, to its callers, a function that gives its result
    /// to a block: its last parameter (`DONE_PARAM`), which `await` fills in.
    fn fn_sig(&mut self, f: &FnDecl, allow_bind: bool) -> FnSig {
        let params = self.params_sig(&f.params, allow_bind);
        if f.is_async {
            if let Some(p) = f.params.iter().find(|p| p.bind) {
                self.error(p.span, "an `async` function can't have `bind` parameters")
                    .label("the caller's variable may be gone when the function goes on")
                    .help("take the value, and return the new one");
            }
            return FnSig { params, ret: Ty::Void };
        }
        let ret = f.ret.as_ref().map_or(Ty::Void, |t| self.resolve(t));
        FnSig { params, ret }
    }

    fn methods(&mut self, decls: &[FnDecl], fields: &HashSet<String>, owner: &str) -> Vec<MethodDef> {
        let mut out: Vec<MethodDef> = Vec::new();
        for m in decls {
            if fields.contains(&m.name.name) || out.iter().any(|o| o.name == m.name.name) {
                self.error(m.name.span, format!("`{owner}` already has a member named `{}`", m.name.name));
                continue;
            }
            let sig = self.fn_sig(m, true);
            let mut roots = fields.clone();
            roots.insert("self".into());
            let mutating = block_mutates(&m.body, &roots);
            if mutating && m.prop {
                self.error(m.name.span, format!("the property `{}` changes the value it belongs to", m.name.name))
                    .help(format!("reading a property changes nothing; make it a method: `fn {}() {{ … }}`", m.name.name));
            } else if mutating && m.is_async {
                self.error(m.name.span, format!("`{}` is `async`, so it can't change the value it's called on", m.name.name))
                    .label("it works on a copy: the caller's value may be gone when it goes on")
                    .help("return the new value, and let the caller store it");
            }
            out.push(MethodDef {
                name: m.name.name.clone(),
                sig,
                mutating: mutating && !m.prop && !m.is_async,
                span: m.name.span,
                prop: m.prop,
            });
        }
        out
    }

    fn signatures(&mut self, items: &[Item], ids: &[Option<usize>]) {
        for (item, id) in items.iter().zip(ids) {
            let Some(id) = *id else {
                if let Item::App(_) = item {
                    // Apps have no signature.
                }
                continue;
            };
            match item {
                Item::Struct(d) => {
                    let mut fields: Vec<FieldDef> = Vec::new();
                    for f in &d.fields {
                        if let Some(prev) = fields.iter().find(|x| x.name == f.name.name) {
                            let prev = prev.span;
                            self.error(f.name.span, format!("field `{}` is declared twice", f.name.name))
                                .note_at(prev, "first declared here");
                            continue;
                        }
                        let ty = self.resolve(&f.ty);
                        if ty == Ty::View {
                            self.error(f.ty.span(), "struct fields can't hold views")
                                .help("store the data the view needs, and build the view in a `view`");
                        }
                        fields.push(FieldDef {
                            name: f.name.name.clone(),
                            ty,
                            has_default: f.default.is_some(),
                            span: f.name.span,
                        });
                    }
                    let names = fields.iter().map(|f| f.name.clone()).collect();
                    let methods = self.methods(&d.methods, &names, &d.name.name);
                    self.structs[id].fields = fields;
                    self.structs[id].methods = methods;
                    self.conformances(&d.conforms, Ty::Struct(id));
                }
                Item::Enum(d) => {
                    let mut cases: Vec<CaseDef> = Vec::new();
                    for c in &d.cases {
                        if cases.iter().any(|x| x.name == c.name.name) {
                            self.error(c.name.span, format!("case `{}` is declared twice", c.name.name));
                            continue;
                        }
                        self.no_variadic(&c.fields, "an enum case");
                        let fields = self.params_sig(&c.fields, false);
                        cases.push(CaseDef { name: c.name.name.clone(), fields, span: c.name.span });
                    }
                    let names = cases.iter().map(|c| c.name.clone()).collect();
                    let methods = self.methods(&d.methods, &names, &d.name.name);
                    self.enums[id].cases = cases;
                    self.enums[id].methods = methods;
                    self.conformances(&d.conforms, Ty::Enum(id));
                }
                Item::Interface(d) => {
                    let mut methods: Vec<(String, FnSig)> = Vec::new();
                    for m in &d.methods {
                        if methods.iter().any(|(n, _)| *n == m.name.name) {
                            self.error(m.name.span, format!("`{}` already has a method named `{}`", d.name.name, m.name.name));
                            continue;
                        }
                        for p in &m.params {
                            if let Some(d) = &p.default {
                                self.error(d.span, "interface methods can't have default values")
                                    .help("every type's method takes the value; give the default at the call instead");
                            }
                        }
                        let params = self.params_sig(&m.params, false);
                        let ret = m.ret.as_ref().map_or(Ty::Void, |t| self.resolve(t));
                        methods.push((m.name.name.clone(), FnSig { params, ret }));
                    }
                    let mut props: Vec<(String, Ty)> = Vec::new();
                    for (n, t) in &d.props {
                        if props.iter().any(|(p, _)| *p == n.name) || methods.iter().any(|(m, _)| *m == n.name) {
                            self.error(n.span, format!("`{}` already has a member named `{}`", d.name.name, n.name));
                            continue;
                        }
                        let ty = self.resolve(t);
                        props.push((n.name.clone(), ty));
                    }
                    self.ifaces[id].mutating = vec![false; methods.len()];
                    self.ifaces[id].methods = methods;
                    self.ifaces[id].props = props;
                }
                Item::Fn(f) => {
                    self.fns[id] = self.fn_sig(f, true);
                    if f.kernel {
                        let sig = self.fns[id].clone();
                        let k = self.kernel_sig(f, &sig);
                        self.kernels.insert(f.name.name.clone(), k);
                    }
                }
                Item::View(v) => {
                    self.no_variadic(&v.params, "a view");
                    self.views[id] = self.params_sig(&v.params, true);
                }
                Item::App(_) => {}
            }
        }
        self.propagate_mutation(items, ids);
    }

    /// A method also changes its value if it calls one of its own type's
    /// changing methods (`increment()`, `self.increment()`) or a changing
    /// method of one of its fields (`counter.increment()`), however deep.
    fn propagate_mutation(&mut self, items: &[Item], ids: &[Option<usize>]) {
        // (is a struct, type id, method index, the calls it makes)
        let mut calls: Vec<(bool, usize, usize, Vec<MethodCall>)> = Vec::new();
        for (item, id) in items.iter().zip(ids) {
            let Some(id) = *id else { continue };
            let (is_struct, decls, roots): (bool, &[FnDecl], HashSet<String>) = match item {
                Item::Struct(d) => (true, &d.methods, self.structs[id].fields.iter().map(|f| f.name.clone()).collect()),
                Item::Enum(d) => (false, &d.methods, HashSet::new()),
                _ => continue,
            };
            let methods = if is_struct { &self.structs[id].methods } else { &self.enums[id].methods };
            for decl in decls {
                // Methods rejected as duplicates have no MethodDef.
                let Some(index) = methods.iter().position(|m| m.name == decl.name.name && m.span == decl.name.span) else {
                    continue;
                };
                calls.push((is_struct, id, index, method_calls(&decl.body, &roots)));
            }
        }
        loop {
            let mut changed = false;
            for (is_struct, id, index, made) in &calls {
                let methods = if *is_struct { &self.structs[*id].methods } else { &self.enums[*id].methods };
                if methods[*index].mutating {
                    continue;
                }
                let mutates = made.iter().any(|c| match c {
                    MethodCall::Bind(call, pos) => {
                        self.call_sig(*is_struct, *id, call).is_some_and(|sig| binds(sig, pos))
                    }
                    MethodCall::Own(name) => methods.iter().any(|m| m.name == *name && m.mutating),
                    MethodCall::Field(field, name) => {
                        let ty = self.structs[*id].fields.iter().find(|f| f.name == *field).map(|f| &f.ty);
                        ty.is_some_and(|t| self.ty_method_mutates(t, name))
                    }
                    // A method of something inside a field: follow the path's
                    // types to the receiver and look the method up there.
                    MethodCall::Deep(root, steps, name) => match self.deep_receiver(*is_struct, *id, root, steps) {
                        Some(t) => self.ty_method_mutates(&t, name),
                        // Unknown receiver: any changing method of that name.
                        None => self
                            .structs
                            .iter()
                            .flat_map(|s| &s.methods)
                            .chain(self.enums.iter().flat_map(|e| &e.methods))
                            .any(|m| m.name == *name && m.mutating),
                    },
                });
                if mutates {
                    let methods = if *is_struct { &mut self.structs[*id].methods } else { &mut self.enums[*id].methods };
                    methods[*index].mutating = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for i in 0..self.ifaces.len() {
            let names: Vec<String> = self.ifaces[i].methods.iter().map(|(n, _)| n.clone()).collect();
            self.ifaces[i].mutating = names.iter().map(|n| self.iface_method_mutates(i, n)).collect();
        }
    }

    /// The type of `root` (`self` or a field) followed by `steps`, in a
    /// method of struct or enum `id`.
    fn deep_receiver(&self, is_struct: bool, id: usize, root: &str, steps: &[Step]) -> Option<Ty> {
        let start = if root == "self" {
            Some(if is_struct { Ty::Struct(id) } else { Ty::Enum(id) })
        } else if is_struct {
            self.structs[id].fields.iter().find(|f| f.name == root).map(|f| f.ty.clone())
        } else {
            None
        };
        self.path_ty(start?, steps)
    }

    /// The signature of what a call in a method of struct or enum `id`
    /// calls, when it can be told before bodies are checked.
    fn call_sig(&self, is_struct: bool, id: usize, call: &MethodCall) -> Option<&FnSig> {
        let methods = if is_struct { &self.structs[id].methods } else { &self.enums[id].methods };
        match call {
            MethodCall::Own(name) => methods.iter().find(|m| m.name == *name && !m.prop).map(|m| &m.sig).or_else(|| {
                match self.globals.get(name) {
                    Some(Global::Fn(f)) => self.fns.get(*f),
                    _ => None,
                }
            }),
            MethodCall::Field(field, name) => {
                let t = self.structs[id].fields.iter().find(|f| f.name == *field)?.ty.clone();
                self.ty_method_sig(&t, name)
            }
            MethodCall::Deep(root, steps, name) => {
                let t = self.deep_receiver(is_struct, id, root, steps)?;
                self.ty_method_sig(&t, name)
            }
            MethodCall::Bind(..) => None,
        }
    }

    /// The signature of method `name` of a value of type `t`.
    fn ty_method_sig(&self, t: &Ty, name: &str) -> Option<&FnSig> {
        match t {
            Ty::Struct(s) => self.structs[*s].methods.iter().find(|m| m.name == name && !m.prop).map(|m| &m.sig),
            Ty::Enum(e) => self.enums[*e].methods.iter().find(|m| m.name == name && !m.prop).map(|m| &m.sig),
            Ty::Opt(inner) => self.ty_method_sig(inner, name),
            _ => None,
        }
    }

    /// Does calling method `name` on a value of type `t` change it? Only
    /// declared methods count here; built-in changing methods like `append`
    /// are found by `expr_mutates`.
    fn ty_method_mutates(&self, t: &Ty, name: &str) -> bool {
        match t {
            Ty::Struct(s) => self.structs[*s].methods.iter().any(|m| m.name == name && m.mutating),
            Ty::Enum(e) => self.enums[*e].methods.iter().any(|m| m.name == name && m.mutating),
            Ty::Iface(i) => self.iface_method_mutates(*i, name),
            Ty::Opt(inner) => self.ty_method_mutates(inner, name),
            _ => false,
        }
    }

    /// The type reached from `t` by following `steps`, or `None` when it
    /// can't be told before bodies are checked.
    fn path_ty(&self, mut t: Ty, steps: &[Step]) -> Option<Ty> {
        for step in steps {
            while let Ty::Opt(inner) = t {
                t = *inner;
            }
            t = match (step, &t) {
                (Step::Index, Ty::List(elem)) => (**elem).clone(),
                (Step::Index, Ty::Dict(_, value)) => Ty::opt((**value).clone()),
                (Step::Member(n), Ty::Struct(s)) => {
                    let def = &self.structs[*s];
                    match def.fields.iter().find(|f| f.name == *n) {
                        Some(f) => f.ty.clone(),
                        None => def.methods.iter().find(|m| m.prop && m.name == *n)?.sig.ret.clone(),
                    }
                }
                (Step::Member(n), Ty::Enum(e)) => {
                    self.enums[*e].methods.iter().find(|m| m.prop && m.name == *n)?.sig.ret.clone()
                }
                _ => return None,
            };
        }
        match t {
            Ty::Generic(_) | Ty::Error | Ty::Any => None,
            t => Some(t),
        }
    }

    /// Does method `name` change the value in any type conforming to interface `i`?
    fn iface_method_mutates(&self, i: usize, name: &str) -> bool {
        self.conforms.iter().filter(|(_, j, _)| *j == i).any(|(t, _, _)| {
            let methods = match t {
                Ty::Struct(id) => &self.structs[*id].methods,
                Ty::Enum(id) => &self.enums[*id].methods,
                _ => return false,
            };
            methods.iter().any(|m| m.name == name && m.mutating)
        })
    }

    fn check_main(&mut self, items: &[Item], require_entry: bool) {
        if !require_entry {
            return;
        }
        for item in items {
            if let Item::Fn(f) = item {
                if f.name.name == "main" && (!f.own_params().is_empty() || f.ret.is_some() || f.constant) {
                    self.error(f.name.span, "`main` can't take parameters or return a value")
                        .help("declare it as `fn main() { … }`");
                }
            }
        }
    }

    /// A struct can't contain itself (directly or through other structs or
    /// optionals): its values would be infinitely large. Lists are fine.
    fn check_recursive_structs(&mut self) {
        fn reaches(structs: &[StructDef], from: usize, target: usize, seen: &mut HashSet<usize>) -> bool {
            fn inline_structs(t: &Ty, out: &mut Vec<usize>) {
                match t {
                    Ty::Struct(id) => out.push(*id),
                    Ty::Opt(inner) => inline_structs(inner, out),
                    _ => {}
                }
            }
            let mut next = Vec::new();
            for f in &structs[from].fields {
                inline_structs(&f.ty, &mut next);
            }
            next.into_iter().any(|id| id == target || (seen.insert(id) && reaches(structs, id, target, seen)))
        }
        for id in 0..self.structs.len() {
            if reaches(&self.structs, id, id, &mut HashSet::new()) {
                let (span, name) = (self.structs[id].span, self.structs[id].name.clone());
                self.error(span, format!("`{name}` contains itself, so its values would be infinitely large"))
                    .help("use a list (`[T]`) for nested items, like `children: [Node]`");
            }
        }
    }

    // ===== pass 3: bodies =====

    fn bodies(&mut self, items: &[Item], ids: &[Option<usize>]) {
        for (item, id) in items.iter().zip(ids) {
            match item {
                Item::App(app) => {
                    let params = vec![
                        ParamSig::new("title", Ty::Str).default(),
                        ParamSig::new("width", Ty::Float).default(),
                        ParamSig::new("height", Ty::Float).default(),
                        ParamSig::new("appearance", self.builtins.appearance.clone()).default(),
                        ParamSig::new("documentTypes", Ty::list(Ty::Str)).default(),
                        ParamSig::new("autosave", Ty::Bool).default(),
                    ];
                    self.with_scope(|c| c.args("`app`", &params, &app.args, None, app.args_span));
                    self.document_types(app);
                    self.content = Content::App;
                    self.view_body(&[], &[], &app.body, &app.name);
                    self.content = Content::View;
                }
                _ if id.is_none() => {}
                Item::Interface(_) => {}
                Item::Struct(d) => {
                    let id = id.unwrap();
                    for f in &d.fields {
                        if let Some(default) = &f.default {
                            let ty = self.resolve(&f.ty);
                            self.default_value(default, &ty);
                        }
                    }
                    let fields: Vec<Local> = self.structs[id]
                        .fields
                        .iter()
                        .map(|f| Local { name: f.name.clone(), ty: f.ty.clone(), kind: Kind::Field, span: f.span })
                        .collect();
                    let methods = self.structs[id].methods.clone();
                    self.method_bodies(&d.methods, &methods, Ty::Struct(id), fields);
                }
                Item::Enum(d) => {
                    let id = id.unwrap();
                    for (c, def) in d.cases.iter().zip(self.enums[id].cases.clone()) {
                        for (p, ps) in c.fields.iter().zip(&def.fields) {
                            if let Some(default) = &p.default {
                                self.default_value(default, &ps.ty);
                            }
                        }
                    }
                    let methods = self.enums[id].methods.clone();
                    self.method_bodies(&d.methods, &methods, Ty::Enum(id), Vec::new());
                }
                Item::Fn(f) if self.repl_mutable.is_some() && f.name.name == crate::REPL_FN => {
                    let sig = self.fns[id.unwrap()].clone();
                    self.repl_body(f, &sig);
                }
                Item::Fn(f) if f.constant => {
                    self.const_type(id.unwrap(), f.name.span);
                }
                Item::Fn(f) => {
                    let sig = self.fns[id.unwrap()].clone();
                    self.in_main = f.name.name == "main";
                    self.fn_body(f, &sig);
                    self.in_main = false;
                }
                Item::View(v) => {
                    let sig = self.views[id.unwrap()].clone();
                    self.view_body(&v.params, &sig, &v.body, &v.name);
                }
            }
        }
    }

    fn method_bodies(&mut self, decls: &[FnDecl], methods: &[MethodDef], self_ty: Ty, fields: Vec<Local>) {
        for decl in decls {
            let Some(m) = methods.iter().find(|m| m.name == decl.name.name) else { continue };
            self.scopes.push(fields.clone());
            let scope = self.scopes.last_mut().unwrap();
            scope.push(Local { name: "self".into(), ty: self_ty.clone(), kind: Kind::SelfValue, span: decl.name.span });
            for other in methods {
                let (ty, kind) = match other.prop {
                    true => (other.sig.ret.clone(), Kind::Prop(self_ty.clone())),
                    false => (fn_type(&other.sig), Kind::Fn(other.sig.clone(), FnOrigin::Method(self_ty.clone()))),
                };
                scope.push(Local { name: other.name.clone(), ty, kind, span: other.span });
            }
            self.fn_body(decl, &m.sig);
            self.scopes.pop();
        }
    }

    fn fn_body(&mut self, f: &FnDecl, sig: &FnSig) {
        if f.kernel {
            self.in_kernel = true;
            self.fn_body_inner(f, sig);
            self.in_kernel = false;
            if self.kernels.contains_key(&f.name.name) {
                let mut names: Vec<String> = f.params.iter().map(|p| p.name.name.clone()).collect();
                self.kernel_block(&f.body, &mut names);
            }
            return;
        }
        self.fn_body_inner(f, sig);
    }

    fn fn_body_inner(&mut self, f: &FnDecl, sig: &FnSig) {
        // What an `async fn` returns goes to its completion block.
        let ret = match (f.is_async, sig.params.last().map(|p| &p.ty)) {
            (true, Some(Ty::Fn(ps, _))) => ps.first().cloned().unwrap_or(Ty::Void),
            _ => sig.ret.clone(),
        };
        if ret == Ty::View && !f.is_async {
            open_ifs_at_end(&f.body, &mut self.open_view_ifs);
        }
        self.with_scope(|c| {
            for (p, ps) in f.params.iter().zip(&sig.params) {
                if let Some(default) = &p.default {
                    c.default_value(default, &ps.ty);
                }
                let kind = if ps.bind { Kind::Bind } else { Kind::Param };
                c.declare(&p.name, ps.ty.clone(), kind);
            }
            c.returns.push(ret.clone());
            c.waits.push(if f.is_async { Wait::Yes } else { Wait::No });
            let loops = std::mem::take(&mut c.loops);
            c.block(&f.body, Some(&ret));
            c.loops = loops;
            c.waits.pop();
            c.returns.pop();
        });
        // A function returning `View` that lists several views shows them
        // all, as a view's body does.
        if ret == Ty::View && !f.is_async && self.drops_views(&f.body, true) {
            self.view_list_rules(&f.body);
            self.view_lists.insert(f.body.span);
        }
    }

    /// Does block `b` have a view that isn't its value (with `tail`, the
    /// value of the block is the function's)?
    fn drops_views(&self, b: &Block, tail: bool) -> bool {
        let n = b.stmts.len();
        b.stmts.iter().enumerate().any(|(i, s)| match s {
            Stmt::Expr(e) => self.expr_drops_views(e, tail && i + 1 == n),
            Stmt::For { body, .. } | Stmt::While { body, .. } => self.drops_views(body, false),
            _ => false,
        })
    }

    fn expr_drops_views(&self, e: &Expr, tail: bool) -> bool {
        match &e.kind {
            ExprKind::If { then, otherwise, .. } => {
                self.drops_views(then, tail)
                    || match otherwise {
                        Some(Else::Block(b)) => self.drops_views(b, tail),
                        Some(Else::If(x)) => self.expr_drops_views(x, tail),
                        // (One that ends the function shows nothing when its
                        // condition is false, so the function lists views.)
                        None => tail && self.open_view_ifs.contains(&then.span),
                    }
            }
            ExprKind::Match { arms, .. } => arms.iter().any(|a| self.expr_drops_views(&a.body, tail)),
            ExprKind::Block(b) => self.drops_views(b, tail),
            _ => !tail && self.types.get(&e.id) == Some(&Ty::View),
        }
    }

    /// A function that lists several views is built like a view's body, so
    /// it can only hold what a view's body can.
    fn view_list_rules(&mut self, b: &Block) {
        for s in &b.stmts {
            let (span, what) = match s {
                Stmt::Let(_) => continue,
                Stmt::Expr(e) => {
                    self.view_list_expr_rules(e);
                    continue;
                }
                Stmt::For { body, .. } => {
                    self.view_list_rules(body);
                    continue;
                }
                Stmt::Var(d) | Stmt::State(d) => (d.span, "`var` and `state`"),
                Stmt::Fn(f) => (f.name.span, "functions"),
                Stmt::Assign { span, .. } => (*span, "changing values"),
                Stmt::Return { span, .. } => (*span, "`return`"),
                Stmt::While { span, .. } => (*span, "`while`"),
                Stmt::Break(span) | Stmt::Continue(span) => (*span, "`break` and `continue`"),
            };
            self.error(span, format!("{what} can't be used in a function that shows several views"))
                .help("show its views in one stack instead, like `VStack { … }`, and return that");
        }
    }

    fn view_list_expr_rules(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::If { then, otherwise, .. } => {
                self.view_list_rules(then);
                match otherwise {
                    Some(Else::Block(b)) => self.view_list_rules(b),
                    Some(Else::If(x)) => self.view_list_expr_rules(x),
                    None => {}
                }
            }
            ExprKind::Match { arms, .. } => {
                for a in arms {
                    self.view_list_expr_rules(&a.body);
                }
            }
            ExprKind::Block(b) => self.view_list_rules(b),
            _ => {}
        }
    }

    /// The type of constant `i` (a function index). The first time, its
    /// value is checked: on its own, whatever is being checked around the
    /// place that uses it.
    fn const_type(&mut self, i: usize, used_at: Span) -> Ty {
        match self.const_state.get(&i) {
            Some(ConstState::Done) => return self.fns[i].ret.clone(),
            Some(ConstState::Checking) => {
                let name = self.const_decls[&i].name.name.clone();
                self.error(used_at, format!("the constant `{name}` is defined in terms of itself"))
                    .help("give it a value that doesn't use it");
                return Ty::Error;
            }
            None => {}
        }
        self.const_state.insert(i, ConstState::Checking);
        let decl = self.const_decls[&i].clone();
        let scopes = std::mem::replace(&mut self.scopes, vec![Vec::new()]);
        let returns = std::mem::take(&mut self.returns);
        let waits = std::mem::replace(&mut self.waits, vec![Wait::No]);
        let (loops, outer_loops, in_main) =
            (std::mem::take(&mut self.loops), std::mem::take(&mut self.outer_loops), std::mem::take(&mut self.in_main));
        let (content, tag_ty) = (std::mem::replace(&mut self.content, Content::View), self.tag_ty.take());
        let frames = std::mem::take(&mut self.frames);
        if let Some(Stmt::Expr(value)) = decl.body.stmts.first() {
            if decl.ret.is_some() {
                let declared = self.fns[i].ret.clone();
                self.expect(value, &declared);
            } else {
                let t = self.expr(value, None);
                self.fns[i].ret = if t == Ty::Void {
                    self.error(value.span, format!("`{}` can't be set to this, because it produces no value", decl.name.name))
                        .label("produces no value");
                    Ty::Error
                } else {
                    t
                };
            }
            if self.fns[i].ret == Ty::View {
                self.error(decl.name.span, "a constant can't hold a view").help("declare a `view` instead");
                self.fns[i].ret = Ty::Error;
            }
        }
        self.scopes = scopes;
        self.returns = returns;
        self.waits = waits;
        (self.loops, self.outer_loops, self.in_main) = (loops, outer_loops, in_main);
        (self.content, self.tag_ty) = (content, tag_ty);
        self.frames = frames;
        self.const_state.insert(i, ConstState::Done);
        self.fns[i].ret.clone()
    }

    /// The statements of a REPL entry. The session's variables are in scope
    /// (as the function's parameters); the variables declared here join
    /// them, and the value of a last expression is shown, not thrown away.
    fn repl_body(&mut self, f: &FnDecl, sig: &FnSig) {
        let mutable = self.repl_mutable.clone().unwrap_or_default();
        self.with_scope(|c| {
            for (p, ps) in f.params.iter().zip(&sig.params) {
                let kind = if mutable.contains(&p.name.name) { Kind::Var } else { Kind::Let };
                c.declare(&p.name, ps.ty.clone(), kind);
            }
            let loops = std::mem::take(&mut c.loops);
            c.with_scope(|c| {
                let n = f.body.stmts.len();
                let mut result = Ty::Void;
                for (i, s) in f.body.stmts.iter().enumerate() {
                    match s {
                        Stmt::Expr(e) if i + 1 == n => result = c.expr(e, None),
                        s => c.stmt(s),
                    }
                }
                let vars = c
                    .scopes
                    .last()
                    .unwrap()
                    .iter()
                    .filter(|l| matches!(l.kind, Kind::Let | Kind::Var) && !l.name.starts_with('$'))
                    .map(|l| (l.name.clone(), l.ty.clone(), matches!(l.kind, Kind::Var)))
                    .collect();
                c.repl = Some(ReplChecked { vars, result });
            });
            c.loops = loops;
        });
    }

    /// Default values are evaluated where the call is made, so they can only
    /// use global names, not other parameters or local variables.
    fn default_value(&mut self, e: &Expr, ty: &Ty) {
        let saved = std::mem::take(&mut self.scopes);
        self.scopes.push(Vec::new());
        self.waits.push(Wait::No);
        self.expect(e, ty);
        self.waits.pop();
        self.scopes = saved;
    }

    /// `app Name(documentTypes: ["txt"])`: `tessel build --bundle` reads the
    /// list from the source, so it must be written out there.
    fn document_types(&mut self, app: &AppDecl) {
        let Some(arg) = app.args.iter().find(|a| a.label.as_ref().is_some_and(|l| l.name == "documentTypes")) else { return };
        let ExprKind::List(items) = &arg.value.kind else {
            self.error(arg.value.span, "`documentTypes` must be a list written out in the app, like `[\"txt\", \"md\"]`")
                .help("`tessel build --bundle` reads it from the source, to tell the system which files the app opens");
            return;
        };
        for item in items {
            let plain = match &item.kind {
                ExprKind::Str(parts) => match parts.as_slice() {
                    [StrPart::Text(t)] => Some(t.clone()),
                    [] => Some(String::new()),
                    _ => None,
                },
                _ => None,
            };
            match plain {
                None => {
                    self.error(item.span, "each document type must be written out as a string, like `\"txt\"`")
                        .help("`tessel build --bundle` reads the list from the source");
                }
                Some(t) if t.is_empty() || t.starts_with('.') || t.contains(['/', ' ']) => {
                    self.error(item.span, format!("`{t}` isn't a file extension"))
                        .help("write extensions without the dot, like `\"txt\"`");
                }
                Some(_) => {}
            }
        }
    }

    fn view_body(&mut self, params: &[Param], sig: &[ParamSig], body: &Block, name: &Ident) {
        self.with_scope(|c| {
            for (p, ps) in params.iter().zip(sig) {
                if let Some(default) = &p.default {
                    c.default_value(default, &ps.ty);
                }
                let kind = if ps.bind { Kind::Bind } else { Kind::Param };
                c.declare(&p.name, ps.ty.clone(), kind);
            }
            for s in &body.stmts {
                if let Stmt::State(d) = s {
                    c.local_decl(d, Kind::State);
                }
            }
            let mut fns = Vec::new();
            for s in &body.stmts {
                if let Stmt::Fn(f) = s {
                    let sig = c.fn_sig(f, false);
                    c.view_fns.insert((name.name.clone(), f.name.name.clone()), sig.clone());
                    c.declare(&f.name, fn_type(&sig), Kind::Fn(sig.clone(), FnOrigin::View));
                    fns.push((f, sig));
                }
            }
            for (f, sig) in fns {
                c.fn_body(f, &sig);
            }
            let shows_something = body.stmts.iter().any(|s| !matches!(s, Stmt::State(_) | Stmt::Fn(_)));
            if !shows_something {
                c.error(name.span, format!("`{}` doesn't show anything", name.name))
                    .help("add a view to its body, like `Text(\"Hello\")`");
            }
            c.content_block(body, true);
        });
    }

    // ===== statements =====

    fn local_decl(&mut self, d: &LocalDecl, kind: Kind) {
        let declared = d.ty.as_ref().map(|t| self.resolve(t));
        let ty = match declared {
            Some(t) => {
                self.expect(&d.value, &t);
                t
            }
            None => {
                let t = self.expr(&d.value, None);
                if t == Ty::Void {
                    self.error(d.value.span, format!("`{}` can't be set to this, because it produces no value", d.name.name))
                        .label("produces no value");
                    Ty::Error
                } else {
                    t
                }
            }
        };
        let ty = self.tuple_to_take_apart(&d.name, ty, d.value.span);
        self.declare(&d.name, ty, kind);
    }

    /// For `let (a, b) = value` (and `if let (a, b) = …`), the value is kept
    /// in a hidden name, which must hold a tuple.
    fn tuple_to_take_apart(&mut self, name: &Ident, t: Ty, span: Span) -> Ty {
        if !name.name.starts_with("$tuple") || t.has_error() {
            return t;
        }
        if let Ty::Struct(id) = &t
            && is_tuple_name(&self.structs[*id].name)
        {
            return t;
        }
        let what = self.a(&t);
        self.error(span, format!("only a tuple can be taken apart into names, but this is {what}"))
            .help("name the whole value instead: `let value = …`");
        Ty::Error
    }

    /// Checks a block. With `expected = Some(t)` the last line must produce a
    /// `t` (unless `t` is `()`, which discards it); with `None` the block's
    /// type is inferred from its last line.
    fn block(&mut self, b: &Block, expected: Option<&Ty>) -> Ty {
        self.with_scope(|c| {
            let n = b.stmts.len();
            let mut result = Ty::Void;
            for (i, s) in b.stmts.iter().enumerate() {
                match s {
                    Stmt::Expr(e) if i + 1 == n => {
                        result = match expected {
                            Some(t) => {
                                c.expect_or_discard(e, t);
                                if *t == Ty::Void {
                                    c.unused_result(e);
                                }
                                t.clone()
                            }
                            None => c.expr(e, None),
                        }
                    }
                    s => c.stmt(s),
                }
            }
            if let Some(t) = expected {
                let ends_ok = matches!(b.stmts.last(), Some(Stmt::Expr(_))) || diverges(b);
                if *t != Ty::Void && !t.has_error() && !ends_ok {
                    let brace = Span { lo: b.span.hi.saturating_sub(1), ..b.span };
                    let what = c.a(t);
                    c.error(brace, format!("this block must end with {what}"))
                        .label(format!("expected {what} before this"))
                        .help("put the value on the last line, or use `return …`");
                }
                result = t.clone();
            }
            result
        })
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let(d) => self.local_decl(d, Kind::Let),
            Stmt::Var(d) => self.local_decl(d, Kind::Var),
            Stmt::State(d) => {
                self.error(d.span, "`state` can only be declared directly inside a `view` or `app`")
                    .help("use `var` for a local variable");
                self.local_decl(d, Kind::Var);
            }
            Stmt::Fn(f) => self.local_fn(f),
            Stmt::Assign { target, op, value, span } => self.assign(target, *op, value, *span),
            Stmt::Return { value, span } => {
                let Some(ret) = self.returns.last().cloned() else {
                    self.error(*span, "`return` can only be used inside a function");
                    return;
                };
                match value {
                    Some(v) if ret == Ty::Void => {
                        self.expr(v, None);
                        self.error(v.span, "this function doesn't return a value")
                            .help("remove the value, or declare a return type like `-> Int`");
                    }
                    Some(v) => {
                        self.expect(v, &ret);
                    }
                    None if ret != Ty::Void && !ret.has_error() => {
                        let what = self.a(&ret);
                        self.error(*span, format!("this function must return {what}"))
                            .help(format!("write `return` followed by {what}"));
                    }
                    None => {}
                }
            }
            Stmt::For { var, iter, body, .. } => {
                let (elem, place) = self.iter_type(iter);
                if place {
                    self.note_loop_parent(var, iter);
                } else if matches!(self.types.get(&iter.id), Some(Ty::List(_))) {
                    self.note_loop_const(var, iter);
                }
                self.with_scope(|c| {
                    c.declare(var, elem, if place { Kind::LoopPlace } else { Kind::LoopLet });
                    c.loops += 1;
                    c.block(body, Some(&Ty::Void));
                    c.loops -= 1;
                });
            }
            Stmt::While { cond, body, .. } => {
                self.with_scope(|c| {
                    c.cond(cond);
                    c.loops += 1;
                    c.block(body, Some(&Ty::Void));
                    c.loops -= 1;
                });
            }
            Stmt::Break(span) | Stmt::Continue(span) if self.loops == 0 => {
                let word = if matches!(s, Stmt::Break(_)) { "break" } else { "continue" };
                let in_block = self.outer_loops > 0;
                let d = self.error(*span, format!("`{word}` can only be used inside a `for` or `while` loop"));
                if in_block {
                    d.help("this block (`{ x in … }`) runs on its own, so it can't leave the loop around it; use `return` to leave the block");
                }
            }
            Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::Expr(e) => {
                self.expect_or_discard(e, &Ty::Void);
                self.unused_result(e);
            }
        }
    }

    /// A function declared inside a function (or method, or a view's
    /// function). It can be used after its declaration, and in its own body
    /// (so it can call itself). Like a closure, it uses the variables around
    /// it: `let`s as they were, `var`s as they are when it runs.
    fn local_fn(&mut self, f: &FnDecl) {
        if f.kernel {
            self.error(f.name.span, "a `kernel fn` must be at the top level of a file")
                .help("move it out of this function");
            return;
        }
        if let Some(g) = f.generics.first() {
            self.error(g.name.span, "a function declared inside another function can't be generic")
                .help("declare it at the top level of the file");
            return;
        }
        let sig = self.fn_sig(f, false);
        self.local_fns.insert(f.name.span, (sig.clone(), f.params.clone()));
        self.declare(&f.name, fn_type(&sig), Kind::Fn(sig.clone(), FnOrigin::Local(f.name.span)));
        // `break` can't leave a loop around it, and `try` returns from it.
        let (in_main, outer_loops) = (std::mem::take(&mut self.in_main), std::mem::take(&mut self.outer_loops));
        self.fn_body(f, &sig);
        self.in_main = in_main;
        self.outer_loops = outer_loops;
    }

    /// A line that only works out `-b`, `a + b`, `x == 1`, … and throws the
    /// value away does nothing. Usually it was meant to continue the line
    /// above (`let y = a` then `- b` on the next line), which a line end
    /// doesn't do.
    fn unused_operator(&mut self, e: &Expr) {
        if self.types.get(&e.id).is_none_or(|t| t.has_error()) {
            return;
        }
        // `ok || retry()`, `x ?? fallback()`: the right side may run for its effect.
        if let ExprKind::Binary(BinOp::And | BinOp::Or | BinOp::Coalesce, _, rhs) = &e.kind
            && !no_effect(rhs)
        {
            return;
        }
        // The leftmost operand: `- b * c` starts with `-b`.
        let mut first = e;
        while let ExprKind::Binary(_, lhs, _) = &first.kind {
            first = lhs;
        }
        let d = self.error(e.span, "this line's value isn't used");
        d.label("this works out a value, and then throws it away");
        match (&first.kind, &e.kind) {
            (ExprKind::Unary(UnaryOp::Neg, _), _) => {
                d.help(
                    "a line ends its statement, so this line is a new one; to subtract it from the expression above, end that line with `-`",
                );
            }
            (_, ExprKind::Binary(BinOp::Eq, ..)) => {
                d.help("to change a value, use `=`; to test one, use `if`");
            }
            _ => {
                d.help("store it in a variable, or pass it on");
            }
        }
    }

    /// A built-in method or property whose result is thrown away does
    /// nothing: text and lists don't change themselves.
    fn unused_result(&mut self, e: &Expr) {
        if matches!(e.kind, ExprKind::Unary(..) | ExprKind::Binary(..)) {
            self.unused_operator(e);
            return;
        }
        let (recv, name, call) = match &e.kind {
            ExprKind::Call { .. } => match self.calls.get(&e.id).map(|c| &c.callee) {
                Some(Callee::Builtin { recv, name }) => (recv.clone(), name.clone(), true),
                _ => return,
            },
            ExprKind::Member { object, name, .. } => {
                let t = self.types.get(&object.id).cloned().unwrap_or(Ty::Error);
                (strip_opt(&t).clone(), name.name.clone(), false)
            }
            _ => return,
        };
        // (The methods of `Graphics` draw: what `image` returns may be ignored.)
        if recv.has_error() || matches!(recv, Ty::View) || recv == builtins::GRAPHICS || recv == builtins::SCENE {
            return;
        }
        // (`shared.update { … }` changes the shared value: what it gives back may be ignored.)
        if matches!(recv, Ty::Shared(_)) && name == "update" {
            return;
        }
        let returns_value = match builtins::method_of(&recv, &name) {
            Some(m) if call => !m.mutating && m.sig.ret != Ty::Void,
            _ if !call => builtins::property(&recv, &name).is_some(),
            _ => false,
        };
        if !returns_value {
            return;
        }
        let no_args = matches!(&e.kind, ExprKind::Call { args, trailing: None, .. } if args.is_empty());
        let shown = match (call, no_args) {
            (true, true) => format!("{name}()"),
            (true, false) => format!("{name}(…)"),
            _ => name.clone(),
        };
        let d = self.error(e.span, format!("the result of `{shown}` isn't used"));
        d.label("this makes a new value, and then throws it away");
        match &e.kind {
            ExprKind::Call { callee, .. } if matches!(recv, Ty::Str | Ty::List(_) | Ty::Dict(..) | Ty::Set(_)) => {
                if let ExprKind::Member { object, .. } = &callee.kind
                    && let ExprKind::Name(v) = &object.kind
                {
                    let what = match recv {
                        Ty::Str => "text doesn't change by itself",
                        Ty::List(_) => "a list doesn't change by itself",
                        Ty::Set(_) => "a set doesn't change by itself",
                        _ => "a dictionary doesn't change by itself",
                    };
                    d.help(format!("{what}; store the result: `{v} = {v}.{shown}`"));
                } else {
                    d.help("store the result in a variable, or pass it on");
                }
            }
            _ => {
                d.help("store the result in a variable, or pass it on");
            }
        }
    }

    fn assign(&mut self, target: &Expr, op: AssignOp, value: &Expr, span: Span) {
        if let ExprKind::Name(n) = &target.kind
            && self.lookup(n).is_none()
            && !self.globals.contains_key(n)
            && n != COMPLETION_MARK
        {
            let what = if op == AssignOp::Set { "set" } else { "change" };
            self.error(target.span, format!("can't {what} `{n}`: it hasn't been created"))
                .label("not created yet")
                .help(format!("create it first with `var`, like `var {n} = …`"));
            // Created here as if with `var`, so its later uses aren't reported too.
            let t = self.expr(value, None);
            let t = if op == AssignOp::Set { t } else { Ty::Error };
            self.declare(&Ident { name: n.clone(), span: target.span }, t, Kind::Var);
            return;
        }
        let tt = self.expr(target, None);
        // (A GPU buffer is a handle: its elements change on the GPU.)
        let gpu_element = matches!(&target.kind, ExprKind::Index(object, _) if matches!(self.types.get(&object.id), Some(Ty::GpuBuffer(_))));
        if !gpu_element {
            // (`data[i] = byte` sets a byte of a `Data` that can be changed.)
            let place = match &target.kind {
                ExprKind::Index(object, _) if matches!(self.types.get(&object.id), Some(Ty::Data)) => self.place(object),
                _ => self.place(target),
            };
            self.note_write(target);
            if !tt.has_error()
                && let Err(err) = place {
                    self.report_place(err, target.span, "change");
                }
        }
        match op {
            // `ages["Bob"] = …`: the entry is optional (`= nil` removes it),
            // but a mismatch is about the value type.
            AssignOp::Set if matches!(&target.kind, ExprKind::Index(o, _) if matches!(self.types.get(&o.id), Some(Ty::Dict(..)))) => {
                let found = self.expr(value, Some(&tt));
                if !self.fits(&found, &tt) {
                    let inner = strip_opt(&tt).clone();
                    self.mismatch(value.span, &inner, &found);
                }
            }
            AssignOp::Set => {
                self.expect(value, &tt);
            }
            AssignOp::Op(BinOp::Add) if matches!(tt, Ty::Int | Ty::Float | Ty::Float32 | Ty::Str | Ty::List(_) | Ty::Data | Ty::Error) => {
                self.expect(value, &tt);
            }
            AssignOp::Op(op) if op.is_bitwise() && matches!(tt, Ty::Int | Ty::Error) => {
                self.expect(value, &tt);
            }
            AssignOp::Op(op) if !op.is_bitwise() && tt.is_numeric() => {
                self.expect(value, &tt);
            }
            AssignOp::Op(bop) => {
                let sym = op.symbol();
                let what = self.a(&tt);
                let help = match bop {
                    BinOp::Add => "`+=` works on numbers, text, lists and `Data`".to_string(),
                    BinOp::BitAnd | BinOp::BitOr if tt == Ty::Bool => {
                        let logic = if bop == BinOp::BitAnd { "&&" } else { "||" };
                        format!("for `Bool`s, write it out: `x = x {logic} y`")
                    }
                    _ if bop.is_bitwise() => format!("`{sym}` works on `Int`s"),
                    _ => "this works on numbers".to_string(),
                };
                self.error(span, format!("`{sym}` can't be used on {what}")).help(help);
                self.expr(value, None);
            }
        }
    }

    /// Can `e` be written to? Also used for `bind` arguments and mutating calls.
    fn place(&self, e: &Expr) -> Result<(), PlaceErr> {
        match &e.kind {
            ExprKind::Name(n) => match self.lookup(n) {
                Some(l) => match l.kind {
                    Kind::Var | Kind::State | Kind::Bind | Kind::LoopPlace | Kind::Field | Kind::SelfValue => Ok(()),
                    Kind::Let if self.view_lets.contains(&l.span) => Err(PlaceErr::Const {
                        what: format!("`{n}`, which is a constant"),
                        decl: l.span,
                        help: "in a view or app, values that change are declared with `state`, at its top: `state count = 0`",
                    }),
                    Kind::Let => Err(PlaceErr::Const {
                        what: format!("`{n}`, which is a constant"),
                        decl: l.span,
                        help: "declare it with `var` to be able to change it",
                    }),
                    Kind::Param => Err(PlaceErr::Const {
                        what: format!("`{n}`, which is a parameter"),
                        decl: l.span,
                        help: "parameters are copies and can't be changed; copy it into a `var`, or declare the parameter `bind` to change the caller's value",
                    }),
                    Kind::LoopLet if l.ty == Ty::Int => Err(PlaceErr::Const {
                        what: format!("`{n}`, which is a loop variable"),
                        decl: l.span,
                        help: "the loop sets it for each round; to change the number, copy it into a `var` first: `var x = i`",
                    }),
                    Kind::LoopLet if let Some((what, decl, help)) = self.loop_consts.get(&l.span) => Err(PlaceErr::Const {
                        what: format!("`{n}`, {what}"),
                        decl: *decl,
                        help,
                    }),
                    Kind::LoopLet => Err(PlaceErr::Const {
                        what: format!("`{n}`, which is a loop variable"),
                        decl: l.span,
                        help: "loop over a `var` or `state` list to be able to change its items (a list made by `filter` or `sorted` is a new copy)",
                    }),
                    Kind::Fn(..) => Err(PlaceErr::NotPlace),
                    Kind::Prop(_) => Err(PlaceErr::Const {
                        what: format!("`{n}`, which is a computed property"),
                        decl: l.span,
                        help: "its value is worked out each time it's read; change what it's worked out from",
                    }),
                },
                None => match (self.globals.get(n), self.user_spans.get(n)) {
                    (Some(Global::Const(_)), Some(decl)) => Err(PlaceErr::Const {
                        what: format!("`{n}`, which is a constant"),
                        decl: *decl,
                        help: "a constant keeps its value; values that change go in `state` (in a view or app) or in a `var` (in a function)",
                    }),
                    _ => Err(PlaceErr::NotPlace),
                },
            },
            // (A computed property, or a `static let`.)
            ExprKind::Member { name, .. } if self.calls.contains_key(&e.id) || self.const_refs.contains_key(&e.id) => {
                Err(PlaceErr::Const {
                    what: format!("`{}`, which is {}", name.name, if self.calls.contains_key(&e.id) { "a computed property" } else { "a constant" }),
                    decl: name.span,
                    help: "its value can't be set",
                })
            }
            ExprKind::Member { object, optional: false, .. } => self.place(object),
            ExprKind::Index(object, _) if matches!(self.types.get(&object.id), Some(Ty::Data)) => Err(PlaceErr::Byte),
            ExprKind::Index(object, _) => self.place(object),
            _ => Err(PlaceErr::NotPlace),
        }
    }

    fn report_place(&mut self, err: PlaceErr, span: Span, action: &str) {
        match err {
            PlaceErr::Byte => {
                self.error(span, format!("a byte of a `Data` can't {action} this way"))
                    .help("set it with `data[i] = byte`");
            }
            PlaceErr::NotPlace => {
                self.error(span, format!("this can't {action}"))
                    .label("this is a value, not a variable")
                    .help("only variables, `state`, and their fields and items can be changed");
            }
            PlaceErr::Const { what, decl, help } => {
                self.error(span, format!("can't {action} {what}")).note_at(decl, "declared here").help(help);
            }
        }
    }

    /// Element type of a `for` loop, and whether the loop variable is a place.
    fn iter_type(&mut self, iter: &Expr) -> (Ty, bool) {
        let t = self.expr(iter, None);
        match t {
            Ty::List(el) => (*el, self.place(iter).is_ok()),
            Ty::Range => (Ty::Int, false),
            Ty::Set(el) => (*el, false),
            Ty::Error => (Ty::Error, false),
            // Each entry as a `(key, value)` tuple: `for (name, age) in ages`.
            Ty::Dict(k, v) => (self.tuple_ty(vec![*k, *v], iter.span), false),
            Ty::Opt(_) => {
                self.error(iter.span, "this might be `nil`, so it can't be looped over")
                    .help("unwrap it first with `if let`, or give a default with `?? []`");
                (Ty::Error, false)
            }
            t => {
                let what = self.a(&t);
                self.error(iter.span, format!("can't loop over {what}"))
                    .help("loop over a list like `todos`, or a range like `0..10`");
                (Ty::Error, false)
            }
        }
    }

    // ===== view content =====

    fn content_block(&mut self, b: &Block, top: bool) {
        self.with_scope(|c| {
            for s in &b.stmts {
                match s {
                    Stmt::Expr(e) => c.content_expr(e),
                    Stmt::For { var, iter, body, .. } => {
                        let (elem, place) = c.iter_type(iter);
                        if !place && matches!(c.types.get(&iter.id), Some(Ty::List(_))) {
                            c.note_loop_const(var, iter);
                        }
                        // (A view's loops always work on the list itself.)
                        c.loop_writes.insert(var.span);
                        c.with_scope(|c| {
                            c.declare(var, elem, if place { Kind::LoopPlace } else { Kind::LoopLet });
                            c.content_block(body, false);
                        });
                    }
                    Stmt::Let(d) => {
                        c.view_lets.insert(d.name.span);
                        c.local_decl(d, Kind::Let);
                    }
                    Stmt::Var(d) => {
                        c.error(d.span, "`var` can't be used while building a view")
                            .help("use `let` here, or `state` at the top of the view for values that change");
                        // (Declared as a `var`, so changing it isn't reported again.)
                        c.local_decl(d, Kind::Var);
                    }
                    Stmt::State(_) | Stmt::Fn(_) if top => {}
                    Stmt::State(d) => {
                        c.error(d.span, "`state` must be declared directly inside the view, not in a nested block")
                            .help("move it to the top of the view");
                    }
                    Stmt::Fn(f) => {
                        c.error(f.name.span, "functions must be declared directly inside the view, not in a nested block");
                    }
                    Stmt::Assign { span, .. } => {
                        c.error(*span, "views can't change values while they're being built")
                            .help("change values in an action instead, like `Button(\"Add\") { count += 1 }`");
                    }
                    Stmt::Return { span, .. } => {
                        c.error(*span, "`return` can't be used in a view body")
                            .help("use `if` to choose which views to show");
                    }
                    Stmt::While { span, .. } => {
                        c.error(*span, "`while` can't be used in a view body")
                            .help("show views for each item with `for item in list { … }`");
                    }
                    Stmt::Break(span) | Stmt::Continue(span) => {
                        c.error(*span, "`break` and `continue` can't be used in a view body")
                            .help("choose what to show with `if`, or filter the list first: `for x in items.filter { … }`");
                    }
                }
            }
        });
    }

    fn content_expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::If { cond, then, otherwise } => {
                self.with_scope(|c| {
                    c.cond(cond);
                    c.content_block(then, false);
                });
                match otherwise {
                    Some(Else::Block(b)) => self.content_block(b, false),
                    Some(Else::If(e)) => self.content_expr(e),
                    None => {}
                }
                self.types.insert(e.id, Ty::View);
            }
            ExprKind::Match { subject, arms } => {
                self.match_expr(subject, arms, None, e.span, Mode::Content);
                self.types.insert(e.id, Ty::View);
            }
            ExprKind::Block(b) => self.content_block(b, false),
            _ => {
                let t = self.expr(e, Some(&Ty::View));
                if t != Ty::View && !t.has_error() {
                    let msg = if t == Ty::Void {
                        "only views can appear here".to_string()
                    } else {
                        format!("expected a view, found {}", self.a(&t))
                    };
                    let help = match t {
                        Ty::Str => "show text with `Text(…)`",
                        Ty::Void => "to run code when something happens, use an action like `Button(\"Go\") { … }`",
                        _ => "only views like `Text(…)` or `Button(…)` can go in a view body",
                    };
                    self.error(e.span, msg).help(help);
                } else if t == Ty::View {
                    self.check_placement(e);
                }
            }
        }
    }

    /// The built-in view `e` shows (under its modifiers): its name, or
    /// `None` for a custom view or a view value, which may hold anything.
    fn built_in_view(&self, e: &Expr) -> Option<String> {
        match (&e.kind, self.calls.get(&e.id).map(|c| &c.callee)) {
            (_, Some(Callee::BuiltinView(n))) => Some(n.clone()),
            (ExprKind::Call { callee, .. }, Some(Callee::Modifier(_))) => match &callee.kind {
                ExprKind::Member { object, .. } => self.built_in_view(object),
                _ => None,
            },
            _ => None,
        }
    }

    /// Menus' items go only in menus, menus hold only those, and windows
    /// are declared in the app.
    fn check_placement(&mut self, e: &Expr) {
        let Some(name) = self.built_in_view(e) else { return };
        let item = builtins::MENU_VIEWS.contains(&name.as_str());
        match self.content {
            Content::Menu | Content::MenuBar if !item => {
                self.error(e.span, "only `MenuItem`, `MenuDivider` and `Menu` can go in a menu")
                    .help("a menu's items are `MenuItem(\"Title\") { … }`, with `MenuDivider()` between groups and `Menu(\"More\") { … }` for a submenu");
            }
            Content::MenuBar if name != "Menu" => {
                self.error(e.span, format!("the menu bar holds menus, so `{name}` can't go there"))
                    .help("put it in a menu: `Menu(\"File\") { … }`");
            }
            Content::Layout | Content::App if item => {
                self.error(e.span, format!("`{name}` can only be used in a menu"))
                    .help("put it in `.contextMenu { … }`, `.menuBar { … }` or a `Menu(\"…\") { … }`");
            }
            Content::Ribbon if name != "RibbonTab" => {
                self.error(e.span, format!("a `Ribbon` holds tabs, so `{name}` can't go there"))
                    .help("put it in a group of a tab: `RibbonTab(\"Home\") { RibbonGroup(\"Edit\") { … } }`");
            }
            Content::RibbonTab if name != "RibbonGroup" => {
                self.error(e.span, format!("a `RibbonTab` holds groups, so `{name}` can't go there"))
                    .help("put it in a group: `RibbonGroup(\"Edit\") { … }`");
            }
            _ if name == "RibbonTab" && !matches!(self.content, Content::Ribbon | Content::View) => {
                self.error(e.span, "a `RibbonTab` can only go in a `Ribbon`");
            }
            _ if name == "RibbonGroup" && !matches!(self.content, Content::RibbonTab | Content::View) => {
                self.error(e.span, "a `RibbonGroup` can only go in a `RibbonTab`");
            }
            Content::Table if name != "TableColumn" => {
                self.error(e.span, format!("a `Table` holds columns, so `{name}` can't go there"))
                    .help("put it in a column's cells: `TableColumn(\"Name\") { i in … }`");
            }
            _ if name == "TableColumn" && !matches!(self.content, Content::Table | Content::View) => {
                self.error(e.span, "a `TableColumn` can only go in a `Table`");
            }
            Content::View | Content::Layout if name == "Window" => {
                self.error(e.span, "a `Window` can only be declared in the `app`")
                    .help("declare it in the app's body, next to the main window's views");
            }
            _ => {}
        }
    }

    fn content_closure(&mut self, e: &Expr) {
        let content = self.next_content.take().unwrap_or(Content::Layout);
        match &e.kind {
            ExprKind::Closure { params, body } => {
                if let Some(p) = params.first() {
                    self.error(p.span, "a view's content block doesn't take parameters")
                        .help("remove the names before `in`");
                }
                let outer = std::mem::replace(&mut self.content, content);
                self.content_block(body, false);
                self.content = outer;
                self.types.insert(e.id, Ty::View);
            }
            _ => {
                self.expect(e, &Ty::View);
            }
        }
    }

    // ===== expressions =====

    fn expr(&mut self, e: &Expr, expected: Option<&Ty>) -> Ty {
        let t = self.expr_inner(e, expected);
        self.types.insert(e.id, t.clone());
        t
    }

    /// Checks `e` against `expected`, reporting a mismatch.
    fn expect(&mut self, e: &Expr, expected: &Ty) -> Ty {
        let t = self.expr(e, Some(expected));
        if !self.fits(&t, expected) {
            self.mismatch(e.span, expected, &t);
        }
        t
    }

    /// Like `expect`, but `()` means "any value, ignored".
    fn expect_or_discard(&mut self, e: &Expr, expected: &Ty) {
        if *expected == Ty::Void {
            let passes_down = matches!(e.kind, ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Block(_));
            self.expr(e, if passes_down { Some(&Ty::Void) } else { None });
        } else {
            self.expect(e, expected);
        }
    }

    fn expr_inner(&mut self, e: &Expr, expected: Option<&Ty>) -> Ty {
        match &e.kind {
            ExprKind::GenericName(n, _) => {
                self.error(e.span, format!("`{n}<…>` is a type; to create one, call it: `{n}<…>(…)`"));
                Ty::Error
            }
            ExprKind::Int(_) => match expected.map(strip_opt) {
                Some(Ty::Float) => Ty::Float,
                Some(Ty::Float32) => Ty::Float32,
                _ => Ty::Int,
            },
            // (Inside a kernel, a number with a point is a `Float32`: see `in_kernel`.)
            ExprKind::Float(_) => match expected.map(strip_opt) {
                Some(Ty::Float32) => Ty::Float32,
                Some(Ty::Float) => Ty::Float,
                _ if self.in_kernel => Ty::Float32,
                _ => Ty::Float,
            },
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Nil => match expected {
                Some(t @ Ty::Opt(_)) => t.clone(),
                // For SQL, `nil` is null (it converts as an `Int?` that's nil).
                Some(Ty::Enum(id)) if Some(*id) == self.sql_value => Ty::opt(Ty::Int),
                Some(t) if !t.has_error() && *t != Ty::Any => {
                    let what = self.show(t);
                    self.error(e.span, format!("`nil` can't be used as `{what}`"))
                        .label(format!("expected `{what}`"))
                        .help(format!("only optional values can be `nil`; make the type optional: `{what}?`"));
                    Ty::Error
                }
                Some(_) => Ty::Error,
                None => {
                    self.error(e.span, "can't tell what type `nil` is here")
                        .help("give it a type, like `var name: String? = nil`");
                    Ty::Error
                }
            },
            ExprKind::Str(parts) => {
                for p in parts {
                    if let StrPart::Expr(x) = p {
                        let t = self.expr(x, None);
                        self.showable(&t, x.span);
                    }
                }
                Ty::Str
            }
            ExprKind::Name(n) => self.name_expr(n, e.id, e.span),
            ExprKind::DotName(n) => self.dot_name(n, e.span, expected, false),
            // `let seen: Set<Int> = [1, 2]`: a set, written like a list.
            ExprKind::List(items) if matches!(expected.map(strip_opt), Some(Ty::Set(_))) => {
                let Some(Ty::Set(t)) = expected.map(strip_opt) else { unreachable!() };
                let t = (**t).clone();
                for item in items {
                    self.expect(item, &t);
                }
                Ty::set(t)
            }
            ExprKind::List(items) => {
                let elem = match expected.map(strip_opt) {
                    Some(Ty::List(t)) => Some((**t).clone()),
                    _ => None,
                };
                match (elem, items.first()) {
                    (Some(t), _) => {
                        for item in items {
                            self.expect(item, &t);
                        }
                        Ty::list(t)
                    }
                    // A type that's already wrong: no more errors.
                    (None, None) if expected.is_some_and(Ty::has_error) => Ty::Error,
                    (None, None) => {
                        self.error(e.span, "can't tell what type this empty list is")
                            .help("give it a type, like `var names: [String] = []`");
                        Ty::Error
                    }
                    (None, Some(first)) => {
                        let t = self.expr(first, None);
                        for item in &items[1..] {
                            self.expect(item, &t);
                        }
                        Ty::list(t)
                    }
                }
            }
            ExprKind::Dict(pairs) => {
                let kv = match expected.map(strip_opt) {
                    Some(Ty::Dict(k, v)) => Some(((**k).clone(), (**v).clone())),
                    _ => None,
                };
                let (k, v) = match (kv, pairs.first()) {
                    (Some(kv), _) => kv,
                    (None, None) if expected.is_some_and(Ty::has_error) => return Ty::Error,
                    (None, None) => {
                        self.error(e.span, "can't tell what type this empty dictionary is")
                            .help("give it a type, like `var ages: [String: Int] = [:]`");
                        return Ty::Error;
                    }
                    (None, Some((k, v))) => {
                        let kt = self.expr(k, None);
                        self.check_key(&kt, k.span);
                        (kt, self.expr(v, None))
                    }
                };
                let skip = if expected.is_some() { 0 } else { 1 };
                for (pk, pv) in &pairs[skip..] {
                    self.expect(pk, &k);
                    self.expect(pv, &v);
                }
                // The same literal key twice: the first value would be lost.
                let literal = |e: &Expr| match &e.kind {
                    ExprKind::Int(n) => Some(n.to_string()),
                    ExprKind::Bool(b) => Some(b.to_string()),
                    ExprKind::Str(parts) => match parts.as_slice() {
                        [StrPart::Text(t)] => Some(format!("{t:?}")),
                        [] => Some("\"\"".into()),
                        _ => None,
                    },
                    ExprKind::DotName(n) => Some(format!(".{n}")),
                    _ => None,
                };
                let mut seen: HashMap<String, Span> = HashMap::new();
                for (pk, _) in pairs {
                    if let Some(key) = literal(pk) {
                        if let Some(first) = seen.get(&key).copied() {
                            self.error(pk.span, format!("the key {key} appears twice"))
                                .label("repeated here")
                                .note_at(first, "first here")
                                .help("each key can have one value; remove one of them");
                        } else {
                            seen.insert(key, pk.span);
                        }
                    }
                }
                Ty::Dict(Box::new(k), Box::new(v))
            }
            ExprKind::Try(inner) => self.try_expr(e, inner, expected),
            ExprKind::Await(call) => self.await_expr(e, call),
            // (A spread that a variadic parameter takes is checked there.)
            ExprKind::Spread(list) => {
                self.error(e.span, "`...` only passes a list to a parameter that takes any number of values")
                    .help("remove `...`");
                self.expr(list, expected)
            }
            // (Its type is the block the call it's given to expects.)
            ExprKind::Continuation => expected.cloned().unwrap_or(Ty::Error),
            ExprKind::Cast { value, ty, test } => {
                let vt = self.expr(value, None);
                let target = self.resolve(ty);
                self.cast_targets.insert(e.id, target.clone());
                let word = if *test { "is" } else { "as?" };
                match (&vt, &target) {
                    (Ty::Error, _) | (_, Ty::Error) => {}
                    (Ty::Iface(i), Ty::Struct(_) | Ty::Enum(_)) => {
                        if !self.conforms.iter().any(|(t, j, _)| t == &target && j == i) {
                            let (iname, tname) = (self.ifaces[*i].name.clone(), self.show(&target));
                            self.error(ty.span(), format!("a `{iname}` is never a `{tname}`"))
                                .help(format!("`{tname}` doesn't conform to `{iname}`"));
                        }
                    }
                    (Ty::Iface(_), _) => {
                        self.error(ty.span(), format!("`{word}` checks for a struct or enum type"));
                    }
                    _ => {
                        let what = self.a(&vt);
                        self.error(value.span, format!("`{word}` works on interface values, and this is {what}"))
                            .help("its type is already known");
                    }
                }
                if *test { Ty::Bool } else { Ty::opt(target) }
            }
            ExprKind::Unary(UnaryOp::Not, x) => {
                self.expect(x, &Ty::Bool);
                Ty::Bool
            }
            ExprKind::Unary(UnaryOp::BitNot, x) => {
                let t = self.expr(x, None);
                match t {
                    Ty::Int | Ty::Error => {}
                    Ty::Bool => {
                        self.error(e.span, "`~` flips the bits of an `Int`; to negate a `Bool`, use `!`")
                            .help("write `!value`");
                    }
                    t => {
                        let what = self.a(&t);
                        self.error(x.span, format!("`~` needs an `Int`, found {what}"));
                    }
                }
                Ty::Int
            }
            ExprKind::Unary(UnaryOp::Neg, x) => {
                let t = self.expr(x, expected.filter(|t| matches!(strip_opt(t), Ty::Float | Ty::Float32)));
                if !t.is_numeric() {
                    let what = self.a(&t);
                    self.error(x.span, format!("`-` needs a number, found {what}"));
                    return Ty::Error;
                }
                t
            }
            ExprKind::Binary(op, l, r) => self.binary(*op, l, r, expected),
            ExprKind::Call { callee, args, trailing } => {
                self.frames.push(CallFrame::default());
                let t = self.call(callee, args, trailing.as_deref(), e.span, expected);
                let frame = self.frames.pop().unwrap();
                if let Some(callee) = frame.callee {
                    self.calls.insert(e.id, CallInfo { callee, args: frame.args });
                }
                t
            }
            ExprKind::Member { object, name, optional } => self.member(e.id, object, name, *optional),
            ExprKind::Index(object, index) => {
                let t = self.expr(object, None);
                match t {
                    Ty::List(el) => {
                        self.expect(index, &Ty::Int);
                        *el
                    }
                    Ty::Dict(k, v) => {
                        self.expect(index, &k);
                        Ty::opt(*v)
                    }
                    // A byte, 0–255.
                    Ty::Data => {
                        self.expect(index, &Ty::Int);
                        Ty::Int
                    }
                    // In a kernel, an element; elsewhere it's on the GPU.
                    Ty::GpuBuffer(el) if self.in_kernel => {
                        self.expect(index, &Ty::Int);
                        *el
                    }
                    Ty::GpuBuffer(_) => {
                        self.expect(index, &Ty::Int);
                        self.error(e.span, "a GPU buffer's numbers are on the GPU: only a kernel can use them one by one")
                            .help("`buffer.read()` gives them all as a list; `buffer.write(list)` sets them");
                        Ty::Error
                    }
                    Ty::Error => Ty::Error,
                    Ty::Opt(_) => {
                        self.error(object.span, "this might be `nil`, so it can't be indexed")
                            .help("unwrap it first with `if let`");
                        Ty::Error
                    }
                    Ty::Str => {
                        self.error(e.span, "text can't be indexed by number")
                            .help("get one character with `text.character(at: 0)`, or all of them as a list with `text.characters`");
                        Ty::Error
                    }
                    t => {
                        let what = self.a(&t);
                        self.error(object.span, format!("{what} can't be indexed with `[…]`"));
                        Ty::Error
                    }
                }
            }
            ExprKind::Closure { params, body } => self.closure(params, body, expected, e.span),
            ExprKind::If { cond, then, otherwise } => self.if_expr(cond, then, otherwise.as_ref(), expected),
            ExprKind::Match { subject, arms } => self.match_expr(subject, arms, expected, e.span, Mode::Value),
            ExprKind::Block(b) => self.block(b, expected),
            ExprKind::Error => Ty::Error,
        }
    }

    /// Can values of `t` be dictionary keys (and set items)?
    fn is_key(&self, t: &Ty) -> bool {
        match t {
            Ty::Int | Ty::Str | Ty::Bool | Ty::Error | Ty::Generic(_) => true,
            Ty::Enum(id) => self.enums[*id].cases.iter().all(|c| c.fields.is_empty()),
            Ty::Struct(id) => self.structs[*id].fields.iter().all(|f| self.is_key(&f.ty)),
            _ => false,
        }
    }

    fn check_key(&mut self, t: &Ty, span: Span) {
        if !self.is_key(t) {
            let what = self.a(t);
            self.error(span, format!("{what} can't be used as a dictionary key"))
                .help("keys can be `Int`, `String`, `Bool`, an enum whose cases have no values, or a tuple or struct of those");
        }
    }

    /// Can a value of `t` be shown inside a list, dictionary, set or tuple?
    fn shows_inside(&self, t: &Ty) -> bool {
        match t {
            Ty::Int | Ty::Float | Ty::Float32 | Ty::Bool | Ty::Str | Ty::Range | Ty::Enum(_) | Ty::Error | Ty::Generic(_) => true,
            Ty::Opt(x) | Ty::List(x) | Ty::Set(x) => self.shows_inside(x),
            Ty::Dict(k, v) => self.shows_inside(k) && self.shows_inside(v),
            Ty::Struct(id) if is_tuple_name(&self.structs[*id].name) => {
                self.structs[*id].fields.iter().all(|f| self.shows_inside(&f.ty))
            }
            _ => false,
        }
    }

    fn not_shown_inside(&mut self, t: &Ty, span: Span) {
        let what = self.a(t);
        self.error(span, format!("{what} can't be shown as text directly, because of what it holds"))
            .help("lists, dictionaries, sets and tuples of numbers, text, `Bool`s and enums can be shown; for structs, show their fields, like `items.map { x in x.name }`");
    }

    fn showable(&mut self, t: &Ty, span: Span) {
        match t {
            Ty::Int | Ty::Float | Ty::Float32 | Ty::Bool | Ty::Str | Ty::Range | Ty::Enum(_) | Ty::Error | Ty::Generic(_) => {}
            Ty::Opt(_) => {
                self.error(span, "this might be `nil`, so it can't be shown as text directly")
                    .help("give it a default with `??`, like \"{name ?? \"none\"}\"");
            }
            Ty::List(_) | Ty::Dict(..) | Ty::Set(_) if self.shows_inside(t) => {}
            Ty::Struct(id) if is_tuple_name(&self.structs[*id].name) && self.shows_inside(t) => {}
            // (A collection or tuple of something that can't be shown.)
            Ty::List(_) | Ty::Dict(..) | Ty::Set(_) => self.not_shown_inside(t, span),
            Ty::Struct(id) if is_tuple_name(&self.structs[*id].name) => self.not_shown_inside(t, span),
            Ty::Struct(id) => {
                let (name, field) = (self.structs[*id].name.clone(), self.structs[*id].fields.first().map(|f| f.name.clone()));
                let d = self.error(span, format!("`{name}` can't be shown as text directly"));
                if let Some(f) = field {
                    d.help(format!("show its fields, like \"{{value.{f}}}\", or add a method that describes it"));
                }
            }
            t => {
                let what = self.a(t);
                self.error(span, format!("{what} can't be shown as text"));
            }
        }
    }

    /// A function with `bind` parameters used as a value: a function type
    /// can't say which parameters change the caller's values.
    fn bind_fn_value(&mut self, n: &str, span: Span) -> Ty {
        self.error(span, format!("`{n}` changes values it's given (it has `bind` parameters), so it can't be used as a value; call it"))
            .help(format!("wrap the call in a block, like `{{ {n}(…) }}`"));
        Ty::Error
    }

    /// `await call(…)`: the value the call gives its completion block.
    fn await_expr(&mut self, e: &Expr, call: &Expr) -> Ty {
        match self.waits.last_mut() {
            Some(Wait::Yes) => {}
            Some(Wait::Block(waited)) => *waited = true,
            _ => {
                self.error(e.span, "`await` can only be used in an `async` function, or in a block that doesn't produce a value")
                    .help("mark the function: `async fn …`");
            }
        }
        if call.in_optional_chain() {
            self.error(call.span, "`await` can't be used with `?.`: the call may not happen, and then nothing would go on")
                .help("unwrap the value first with `if let`");
        }
        let before = self.diags.list.len();
        let ct = self.expr(call, None);
        let done = call.continuation().and_then(|c| self.types.get(&c.id).cloned());
        match done {
            Some(Ty::Fn(ps, _)) => ps.first().cloned().unwrap_or(Ty::Void),
            Some(_) => Ty::Error,
            None => {
                if !ct.has_error() && self.diags.list.len() == before {
                    self.not_awaitable(call.span, "this");
                }
                Ty::Error
            }
        }
    }

    fn not_awaitable(&mut self, span: Span, what: &str) {
        self.error(span, format!("{what} can't be awaited: it has no block that gets its result"))
            .label("finishes right away")
            .help("`await` is for `async` functions, and for functions that end with a completion block, like `fetch`; remove `await` here");
    }

    fn name_expr(&mut self, n: &str, id: ExprId, span: Span) -> Ty {
        if n == COMPLETION_MARK {
            self.complete_names();
            return Ty::Error;
        }
        if let Some(module) = n.strip_suffix(COMPLETION_MARK).and_then(|m| m.strip_suffix('.')) {
            self.complete_module(module);
            return Ty::Error;
        }
        // (`self` isn't declared anywhere.)
        match self.lookup(n).filter(|l| !matches!(l.kind, Kind::SelfValue)).map(|l| l.span) {
            Some(decl) => self.note(span, decl),
            None => self.note_global(span, n),
        }
        if let Some(l) = self.lookup(n) {
            if let Kind::Fn(sig, _) = &l.kind {
                if sig.params.iter().any(|p| p.bind) {
                    return self.bind_fn_value(n, span);
                }
            }
            // A property of the same type, by its bare name.
            if let Kind::Prop(owner) = &l.kind {
                let callee = Callee::SelfMethod { owner: owner.clone(), name: n.to_string() };
                let t = l.ty.clone();
                self.calls.insert(id, CallInfo { callee, args: Vec::new() });
                return t;
            }
            return l.ty.clone();
        }
        match self.globals.get(n).copied() {
            Some(Global::Const(i)) => {
                self.const_refs.insert(id, n.to_string());
                self.const_type(i, span)
            }
            Some(Global::Fn(i)) if self.fns[i].params.iter().any(|p| p.bind) => self.bind_fn_value(n, span),
            Some(Global::Fn(i)) => fn_type(&self.fns[i]),
            Some(Global::GenericFn(_)) => {
                self.error(span, format!("`{n}` is generic, so it can't be used as a value; call it"))
                    .help(format!("wrap it in a block with the types you need, like `{{ x in {n}(x) }}`"));
                Ty::Error
            }
            Some(Global::GenericStruct(_) | Global::GenericEnum(_)) => {
                self.error(span, format!("`{n}` is a generic type; to create one, call it: `{n}(…)` or `{n}<Int>(…)`"));
                Ty::Error
            }
            Some(Global::Struct(_)) => {
                self.error(span, format!("`{n}` is a struct; to create one, call it: `{n}(…)`"));
                Ty::Error
            }
            Some(Global::Enum(id)) => {
                let example = self.enums[id].cases.first().map_or("case".to_string(), |c| c.name.clone());
                self.error(span, format!("`{n}` is an enum; pick one of its cases, like `{n}.{example}`"));
                Ty::Error
            }
            Some(Global::View(_)) => {
                self.error(span, format!("`{n}` is a view; to show it, call it: `{n}(…)`"));
                Ty::Error
            }
            Some(Global::Iface(_)) => {
                self.error(span, format!("`{n}` is an interface, a type rather than a value"))
                    .help(format!("use it in a type, like `let shapes: [{n}] = […]`"));
                Ty::Error
            }
            Some(Global::App) => {
                self.error(span, format!("`{n}` is the app and can't be used as a value"));
                Ty::Error
            }
            // The one built-in constant.
            None if n == "pi" => Ty::Float,
            None if builtins::VIEW_NAMES.contains(&n) || builtins::FUNCTION_NAMES.contains(&n) => {
                self.error(span, format!("`{n}` must be called: `{n}(…)`"));
                Ty::Error
            }
            None => {
                self.unknown_name(n, span);
                Ty::Error
            }
        }
    }

    /// `.name` resolved against the expected enum type.
    fn dot_name(&mut self, n: &str, span: Span, expected: Option<&Ty>, called: bool) -> Ty {
        if n == COMPLETION_MARK {
            self.complete_dot(expected);
            return Ty::Error;
        }
        match expected.map(strip_opt) {
            Some(Ty::Enum(id)) => {
                let id = *id;
                self.enum_case(id, n, span, called);
                Ty::Enum(id)
            }
            Some(Ty::Float) if n == "infinity" => Ty::Float,
            Some(t) if t.has_error() => Ty::Error,
            Some(Ty::Float) => {
                self.error(span, format!("`Float` has no `.{n}`")).help("the only `Float` shorthand is `.infinity`");
                Ty::Error
            }
            Some(t) if *t != Ty::Any && *t != Ty::Void => {
                let what = self.a(t);
                self.error(span, format!("`.{n}` is an enum case, but {what} is expected here"));
                Ty::Error
            }
            _ => {
                self.error(span, format!("can't tell which type `.{n}` belongs to"))
                    .help(format!("write the type in front, like `Filter.{n}`"));
                Ty::Error
            }
        }
    }

    /// Checks that enum `id` has case `n`; reports missing values if `!called`.
    fn enum_case(&mut self, id: usize, n: &str, span: Span, called: bool) -> Option<CaseDef> {
        if let Some(decl) = self.enums[id].case(n).map(|c| c.span) {
            self.note(span, decl);
        }
        let def = &self.enums[id];
        match def.case(n) {
            Some(case) => {
                let case = case.clone();
                if !called && !case.fields.is_empty() {
                    let labels: Vec<String> = case.fields.iter().map(|f| format!("{}: …", f.label)).collect();
                    self.error(span, format!("`.{n}` needs values"))
                        .help(format!("write `.{n}({})`", labels.join(", ")));
                }
                Some(case)
            }
            None => {
                let enum_name = def.name.clone();
                let hint = suggest(n, def.cases.iter().map(|c| c.name.as_str())).map(|s| format!("did you mean `.{s}`?"));
                let cases: Vec<String> = def.cases.iter().map(|c| format!("`.{}`", c.name)).collect();
                let d = self.error(span, format!("`{enum_name}` has no case `.{n}`"));
                d.label("unknown case");
                d.help(hint.unwrap_or_else(|| format!("its cases are {}", cases.join(", "))));
                None
            }
        }
    }

    fn binary(&mut self, op: BinOp, l: &Expr, r: &Expr, expected: Option<&Ty>) -> Ty {
        match op {
            BinOp::And | BinOp::Or => {
                self.expect(l, &Ty::Bool);
                self.expect(r, &Ty::Bool);
                Ty::Bool
            }
            BinOp::Eq | BinOp::Ne => {
                let (lt, rt) = self.operand_pair(l, r, None);
                if !(self.fits(&rt, &lt) || self.fits(&lt, &rt)) {
                    let (a, b) = (self.a(&lt), self.a(&rt));
                    self.error(l.span.to(r.span), format!("can't compare {a} with {b}"))
                        .help("both sides of `==` must have the same type");
                } else if !equatable(&lt) && !is_nil(l) && !is_nil(r) {
                    // (Anything optional can be compared with `nil`.)
                    let a = self.a(&lt);
                    self.error(l.span, format!("{a} values can't be compared with `{}`", op.symbol()));
                }
                Ty::Bool
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let (lt, rt) = self.operand_pair(l, r, None);
                if lt.has_error() || rt.has_error() {
                    return Ty::Bool;
                }
                if lt != rt {
                    let (a, b) = (self.a(&lt), self.a(&rt));
                    self.error(l.span.to(r.span), format!("can't compare {a} with {b}"))
                        .help("convert one side with `Float(…)` or `Int(…)`");
                } else if !matches!(lt, Ty::Int | Ty::Float | Ty::Float32 | Ty::Str) {
                    let a = self.a(&lt);
                    self.error(l.span, format!("`{}` works on numbers and text, not {a}", op.symbol()));
                }
                Ty::Bool
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                let hint = expected.map(strip_opt).filter(|t| t.is_numeric() || **t == Ty::Str);
                let (lt, rt) = self.operand_pair(l, r, hint);
                if lt.has_error() || rt.has_error() {
                    return Ty::Error;
                }
                let ok = lt == rt
                    && (lt.is_numeric() || (op == BinOp::Add && matches!(lt, Ty::Str | Ty::List(_) | Ty::Data)));
                if ok {
                    return lt;
                }
                let (a, b) = (self.a(&lt), self.a(&rt));
                let help = match (&lt, &rt) {
                    (Ty::Opt(_), _) | (_, Ty::Opt(_)) => {
                        "one side might be `nil`: give it a default with `??` (like `count ?? 0`), or unwrap it with `if let`"
                    }
                    (Ty::Str, _) | (_, Ty::Str) => "to put a value into text, use \"{…}\", like \"Total: {total}\"",
                    (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int) => "convert one side with `Float(…)` or `Int(…)`",
                    (Ty::Float32, _) | (_, Ty::Float32) => "convert one side with `Float32(…)` (or `Float(…)`)",
                    _ => "arithmetic works on two numbers of the same type",
                };
                self.error(l.span.to(r.span), format!("can't use `{}` on {a} and {b}", op.symbol())).help(help);
                Ty::Error
            }
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
                let (lt, rt) = self.operand_pair(l, r, Some(&Ty::Int));
                if lt.has_error() || rt.has_error() || (lt == Ty::Int && rt == Ty::Int) {
                    return Ty::Int;
                }
                let sym = op.symbol();
                if lt == Ty::Bool && rt == Ty::Bool && op != BinOp::Shl && op != BinOp::Shr {
                    let (logic, help) = match op {
                        BinOp::BitAnd => ("&&", "write `a && b` for \"and\""),
                        BinOp::BitOr => ("||", "write `a || b` for \"or\""),
                        _ => ("!=", "for \"one or the other, but not both\", write `a != b`"),
                    };
                    self.error(l.span.to(r.span), format!("`{sym}` works on the bits of `Int`s; for `Bool`s, use `{logic}`"))
                        .help(help);
                    return Ty::Bool;
                }
                let (a, b) = (self.a(&lt), self.a(&rt));
                self.error(l.span.to(r.span), format!("can't use `{sym}` on {a} and {b}"))
                    .help("bit operations work on two `Int`s");
                Ty::Error
            }
            BinOp::Coalesce => {
                let lt = self.expr(l, expected.map(|t| Ty::opt(t.clone())).as_ref());
                match lt {
                    Ty::Opt(inner) => {
                        let rt = self.expr(r, Some(&inner));
                        if self.fits(&rt, &inner) {
                            *inner
                        } else if rt == Ty::Opt(inner.clone()) {
                            rt
                        } else {
                            self.mismatch(r.span, &inner, &rt);
                            *inner
                        }
                    }
                    Ty::Error => {
                        self.expr(r, None);
                        Ty::Error
                    }
                    t => {
                        self.error(l.span, "the left side of `??` is never `nil`")
                            .help("remove `?? …`; it only applies to optional values");
                        self.expr(r, Some(&t));
                        t
                    }
                }
            }
            BinOp::Range => {
                self.expect(l, &Ty::Int);
                self.expect(r, &Ty::Int);
                Ty::Range
            }
        }
    }

    /// Checks two operands so a literal (`1`, `nil`, `.all`) takes its type from the other side.
    fn operand_pair(&mut self, l: &Expr, r: &Expr, hint: Option<&Ty>) -> (Ty, Ty) {
        // (`1 + 2.5`: the number with a point says it's a `Float`.)
        let int_then_float = matches!(l.kind, ExprKind::Int(_)) && matches!(r.kind, ExprKind::Float(_));
        if needs_context(l) && (!needs_context(r) || int_then_float) {
            let rt = self.expr(r, hint);
            let lt = self.expr(l, Some(&rt));
            (lt, rt)
        } else {
            let lt = self.expr(l, hint);
            let rt = self.expr(r, Some(&lt));
            (lt, rt)
        }
    }

    fn cond(&mut self, cond: &Cond) {
        match cond {
            Cond::Expr(e) => {
                let t = self.expr(e, Some(&Ty::Bool));
                if let Ty::Opt(_) = t {
                    let what = self.a(&t);
                    self.error(e.span, format!("a condition must be `true` or `false`, but this is {what}"))
                        .help("to check that it has a value, write `x != nil`; to use the value, `if let value = x { … }`");
                } else if !self.fits(&t, &Ty::Bool) {
                    self.mismatch(e.span, &Ty::Bool, &t);
                }
            }
            Cond::Let(name, ty, value) => {
                // `if let x: T = value`: value is a `T?`.
                let declared = ty.as_ref().map(|t| self.resolve(t));
                let t = match &declared {
                    Some(d) => {
                        let want = Ty::opt(d.clone());
                        self.expect(value, &want)
                    }
                    None => self.expr(value, None),
                };
                let inner = match t {
                    Ty::Opt(inner) => *inner,
                    Ty::Error => Ty::Error,
                    t => {
                        let what = self.a(&t);
                        self.error(value.span, format!("`let` in a condition needs an optional value, but this is {what}"))
                            .help("use a plain `if`, or `let` to name the value");
                        t
                    }
                };
                let inner = self.tuple_to_take_apart(name, inner, value.span);
                self.declare(name, inner, Kind::Let);
            }
        }
    }

    fn if_expr(&mut self, cond: &Cond, then: &Block, otherwise: Option<&Else>, expected: Option<&Ty>) -> Ty {
        // `if c { continue } else { value }`: the value's type comes from `else`.
        if let (None, true, Some(Else::Block(b))) = (expected, diverges(then), otherwise)
            && !diverges(b)
        {
            let t = self.block(b, None);
            self.with_scope(|c| {
                c.cond(cond);
                c.block(then, Some(&t))
            });
            return t;
        }
        let then_t = self.with_scope(|c| {
            c.cond(cond);
            c.block(then, expected)
        });
        let t = expected.cloned().unwrap_or(then_t);
        match otherwise {
            Some(Else::Block(b)) => {
                self.block(b, Some(&t));
            }
            Some(Else::If(e)) => {
                self.expr(e, Some(&t));
            }
            None if t == Ty::View && self.open_view_ifs.contains(&then.span) => {}
            None if t != Ty::Void && !t.has_error() => {
                let what = self.a(&t);
                let span = then.span;
                self.error(span, format!("this `if` has no `else`, so it doesn't always produce {what}"))
                    .help("add an `else { … }` branch");
            }
            None => {}
        }
        t
    }

    fn match_expr(&mut self, subject: &Expr, arms: &[Arm], expected: Option<&Ty>, span: Span, mode: Mode) -> Ty {
        let st = self.expr(subject, None);
        let mut covered: HashSet<String> = HashSet::new();
        let mut wildcard: Option<Span> = None;
        let mut had_error = false;
        let mut result = expected.cloned();
        for arm in arms {
            if let Some(w) = wildcard {
                self.error(arm.patterns[0].span(), "this arm can never run")
                    .note_at(w, "`_` above already matches everything")
                    .help("move `_` to the last arm");
            }
            // Several patterns: the arm can't know which one matched, so it
            // can't name values.
            let named = arm.patterns.iter().flat_map(|p| match p {
                Pattern::Case { bindings, .. } => bindings.as_slice(),
                _ => &[],
            });
            if arm.patterns.len() > 1
                && let Some(b) = named.into_iter().find(|b| b.name != "_")
            {
                self.error(b.span, format!("an arm with several patterns can't name values, like `{}` here", b.name))
                    .help("give each case its own arm to use its values, or write `_` in place of the name");
            }
            let single = arm.patterns.len() == 1;
            self.with_scope(|c| {
                // (Names given in an arm with several patterns were reported
                // above; they're declared once, with no type, to say no more.)
                let declare = |c: &mut Self, b: &Ident, t: Ty| {
                    if single {
                        c.declare(b, t, Kind::Let);
                    } else if b.name != "_" && c.scopes.last().unwrap().iter().all(|l| l.name != b.name) {
                        c.declare(b, Ty::Error, Kind::Let);
                    }
                };
                for pattern in &arm.patterns {
                    match pattern {
                        Pattern::Case { name, bindings, span } => match &st {
                            Ty::Enum(id) => {
                                if let Some(case) = c.enum_case(*id, &name.name, name.span, true) {
                                    if !covered.insert(name.name.clone()) {
                                        c.error(*span, format!("`.{}` is already handled above", name.name));
                                    }
                                    if !bindings.is_empty() && bindings.len() != case.fields.len() {
                                        c.error(
                                            *span,
                                            format!(
                                                "`.{}` has {} value(s), but {} name(s) are given",
                                                name.name,
                                                case.fields.len(),
                                                bindings.len()
                                            ),
                                        );
                                    }
                                    for (b, f) in bindings.iter().zip(&case.fields) {
                                        declare(c, b, f.ty.clone());
                                    }
                                }
                                for b in bindings.iter().skip(case_field_count(c, *id, &name.name)) {
                                    declare(c, b, Ty::Error);
                                }
                            }
                            Ty::Error => {
                                for b in bindings {
                                    declare(c, b, Ty::Error);
                                }
                            }
                            t => {
                                let what = c.a(t);
                                c.error(*span, format!("`.{}` patterns only work on enums, but this is {what}", name.name));
                            }
                        },
                        Pattern::Wildcard(s) => wildcard = Some(*s),
                        Pattern::Error(_) => had_error = true,
                        Pattern::Literal(e) => {
                            c.expect(e, &st);
                            if let ExprKind::Bool(b) = e.kind {
                                covered.insert(b.to_string());
                            }
                        }
                    }
                }
                match mode {
                    Mode::Content => match &arm.body.kind {
                        ExprKind::Block(b) => c.content_block(b, false),
                        _ => c.content_expr(&arm.body),
                    },
                    Mode::Value => match &result {
                        Some(t) => {
                            let t = t.clone();
                            c.expect_or_discard(&arm.body, &t);
                        }
                        None => result = Some(c.expr(&arm.body, None)),
                    },
                }
            });
        }
        if wildcard.is_none() && !had_error && !st.has_error() {
            let missing: Vec<String> = match &st {
                Ty::Enum(id) => self.enums[*id]
                    .cases
                    .iter()
                    .filter(|c| !covered.contains(&c.name))
                    .map(|c| format!("`.{}`", c.name))
                    .collect(),
                Ty::Bool => ["true", "false"].iter().filter(|b| !covered.contains(**b)).map(|b| format!("`{b}`")).collect(),
                _ => vec!["_".into()],
            };
            if missing == ["_"] {
                let what = self.a(&st);
                self.error(subject.span, format!("this `match` must handle every possible {what}"))
                    .help("add a `_ -> …` arm for all other values");
            } else if !missing.is_empty() {
                let _ = span;
                self.error(subject.span, format!("this `match` doesn't handle {}", missing.join(", ")))
                    .help("add arms for them, or `_ -> …` to handle the rest");
            }
        }
        if mode == Mode::Content { Ty::View } else { result.unwrap_or(Ty::Void) }
    }

    fn closure(&mut self, params: &[Ident], body: &Block, expected: Option<&Ty>, span: Span) -> Ty {
        let (ptys, ret) = match expected.map(strip_opt) {
            Some(Ty::Fn(ps, r)) => (ps.clone(), Some((**r).clone())),
            _ if params.is_empty() => (Vec::new(), None),
            _ => {
                self.error(span, "can't tell the types of this block's parameters")
                    .help("pass it where a function is expected, or give it a type: `let f: fn(Int) -> Int = { x in … }`");
                (vec![Ty::Error; params.len()], None)
            }
        };
        if params.len() != ptys.len() {
            if params.is_empty() {
                self.error(span, format!("this block receives {} value(s); name them at the start, like `{{ x in … }}`", ptys.len()));
            } else {
                self.error(span, format!("this block should take {} parameter(s), but {} are named", ptys.len(), params.len()));
            }
        }
        let loops = std::mem::take(&mut self.loops);
        let in_main = std::mem::take(&mut self.in_main);
        self.outer_loops += loops;
        self.waits.push(Wait::Block(false));
        let t = self.with_scope(|c| {
            for (i, p) in params.iter().enumerate() {
                c.declare(p, ptys.get(i).cloned().unwrap_or(Ty::Error), Kind::Let);
            }
            let ret = match ret {
                Some(r) if r != Ty::Any => {
                    c.returns.push(r.clone());
                    c.block(body, Some(&r));
                    r
                }
                _ => {
                    c.returns.push(Ty::Error);
                    
                    c.block(body, None)
                }
            };
            c.returns.pop();
            Ty::Fn(ptys.clone(), Box::new(ret))
        });
        if let (Some(Wait::Block(true)), Ty::Fn(_, ret)) = (self.waits.pop(), &t) {
            // A block that waits has nothing to give the code that called
            // it: that code went on long before.
            if **ret != Ty::Void && !ret.has_error() {
                let what = self.a(ret);
                self.error(span, format!("this block must produce {what} right away, so it can't `await`"))
                    .help("do the waiting in an `async fn` that returns the value, and `await` that");
            }
            // In a method, it works on a copy of the value (whose owner may
            // be gone when the block goes on): changes would be lost.
            let own: HashSet<String> = self
                .scopes
                .iter()
                .flatten()
                .filter(|l| matches!(l.kind, Kind::Field | Kind::SelfValue))
                .map(|l| l.name.clone())
                .collect();
            if !own.is_empty() && block_mutates(body, &own) {
                self.error(span, "a block that waits (`await`) can't change the value its method was called on")
                    .label("it works on a copy: the value may be gone when the block goes on")
                    .help("keep what changes in the app's `state`, or return the new value from an `async fn`");
            }
        }
        self.outer_loops -= loops;
        self.loops = loops;
        self.in_main = in_main;
        t
    }

    /// The `static` member `name` of the type `object` names, if it names
    /// one that has it: the member's function, and whether it's a constant.
    fn static_member(&mut self, object: &Expr, name: &Ident) -> Option<(String, Global)> {
        let ExprKind::Name(tn) = &object.kind else { return None };
        if self.lookup(tn).is_some() {
            return None;
        }
        match self.globals.get(tn) {
            Some(Global::Struct(_)) => {}
            // (A case of that name comes first.)
            Some(Global::Enum(id)) if self.enums[*id].case(&name.name).is_none() => {}
            _ => return None,
        }
        let full = static_name(tn, &name.name);
        let global = self.globals.get(&full).copied()?;
        self.note_global(object.span, tn);
        if let Some(decl) = self.user_spans.get(&full).copied() {
            self.check_private_member(&format!("`{}`", name.name), tn, decl, name.span);
        }
        Some((full, global))
    }

    fn member(&mut self, id: ExprId, object: &Expr, name: &Ident, optional: bool) -> Ty {
        if name.name == COMPLETION_MARK {
            self.complete_member(object);
            return Ty::Error;
        }
        if let ExprKind::Name(g) = &object.kind
            && g == "gpu"
            && self.lookup(g).is_none()
            && !self.globals.contains_key(g)
        {
            return match name.name.as_str() {
                "device" => Ty::Str,
                "isCPU" => Ty::Bool,
                n => {
                    self.error(name.span, format!("`gpu` has no `{n}`"))
                        .help("it has `device` and `isCPU`, and `run`, `wait`, `sum`, `min`, `max` and `dot`");
                    Ty::Error
                }
            };
        }
        // `Rect.zero`: a `static let` of a type.
        match self.static_member(object, name) {
            Some((full, Global::Const(i))) => {
                self.const_refs.insert(id, full);
                return self.const_type(i, name.span);
            }
            Some(_) => {
                let ExprKind::Name(tn) = &object.kind else { unreachable!() };
                self.error(name.span, format!("`{}` is a function; call it: `{tn}.{}(…)`", name.name, name.name));
                return Ty::Error;
            }
            None => {}
        }
        // `Result<Int>.none`
        if let ExprKind::GenericName(tn, targs) = &object.kind {
            return match self.generic_name_ty(tn, targs, object.span) {
                Ty::Enum(id) => {
                    self.enum_case(id, &name.name, name.span, false);
                    Ty::Enum(id)
                }
                Ty::Error => Ty::Error,
                _ => {
                    self.error(name.span, format!("`{tn}` is a struct, so it has no cases"));
                    Ty::Error
                }
            };
        }
        if let ExprKind::Name(tn) = &object.kind
            && self.lookup(tn).is_none()
            && let Some(Global::GenericEnum(t)) = self.globals.get(tn).copied()
        {
            let params: Vec<String> = self.templates[t].params.iter().map(|&k| self.type_params[k].name.clone()).collect();
            self.error(object.span, format!("can't tell `{tn}`'s type arguments here"))
                .help(format!("write them, like `{tn}<{}>.{}`, or use `.{}` where the type is known", params.join(", "), name.name, name.name));
            return Ty::Error;
        }
        // `Filter.all`: a case through its enum's name.
        if let ExprKind::Name(tn) = &object.kind
            && self.lookup(tn).is_none() {
                match self.globals.get(tn).copied() {
                    Some(Global::Enum(id)) => {
                        self.note_global(object.span, tn);
                        self.enum_case(id, &name.name, name.span, false);
                        return Ty::Enum(id);
                    }
                    Some(Global::Struct(_)) => {
                        self.error(object.span, format!("`{tn}` is a type; create a value with `{tn}(…)` first"))
                            .help(format!("only its `static` members are used through the type's name, and it has no `static` member `{}`", name.name));
                        return Ty::Error;
                    }
                    _ => {}
                }
            }
        let ot = self.expr(object, None);
        let optional = optional || object.in_optional_chain();
        let Some((recv, wrap)) = self.receiver(ot, object.span, optional, &name.name) else { return Ty::Error };
        let n = name.name.as_str();
        // A computed property: its method, called without parentheses.
        let prop = match &recv {
            Ty::Struct(sid) => {
                let d = &self.structs[*sid];
                d.methods.iter().find(|m| m.prop && m.name == n).map(|m| (m.sig.ret.clone(), m.span, d.name.clone()))
            }
            Ty::Enum(eid) => {
                let d = &self.enums[*eid];
                d.methods.iter().find(|m| m.prop && m.name == n).map(|m| (m.sig.ret.clone(), m.span, d.name.clone()))
            }
            _ => None,
        };
        if let Some((t, decl, owner)) = prop {
            self.check_private_member(&format!("property `{n}`"), &owner, decl, name.span);
            self.calls.insert(id, CallInfo { callee: Callee::Method { owner: recv.clone(), name: n.to_string() }, args: Vec::new() });
            return if wrap { Ty::opt(t) } else { t };
        }
        if recv == Ty::Void {
            self.leading_dot(name);
            return Ty::Error;
        }
        let t = match &recv {
            Ty::Error => Ty::Error,
            Ty::Struct(id) => {
                let def = &self.structs[*id];
                if let Some(f) = def.fields.iter().find(|f| f.name == n) {
                    let (t, decl, owner) = (f.ty.clone(), f.span, def.name.clone());
                    self.check_private_member(&format!("field `{n}`"), &owner, decl, name.span);
                    t
                } else if def.methods.iter().any(|m| m.name == n) || builtins::method_of(&recv, n).is_some() {
                    self.error(name.span, format!("`{n}` is a method; call it with `{n}()`"));
                    Ty::Error
                } else if is_tuple_name(&def.name) {
                    let (sname, count) = (def.name.clone(), def.fields.len());
                    self.error(name.span, format!("`{sname}` has {count} items, so it has no `.{n}`"))
                        .label("no such item")
                        .help(format!("its items are `.0` to `.{}`, counting from 0", count - 1));
                    Ty::Error
                } else {
                    let sname = def.name.clone();
                    let names: Vec<String> = def.fields.iter().map(|f| f.name.clone()).collect();
                    self.no_member(name, &format!("`{sname}` has no field `{n}`"), names);
                    Ty::Error
                }
            }
            Ty::List(_) | Ty::Str | Ty::Dict(..) | Ty::Set(_) | Ty::Float | Ty::Int | Ty::Data | Ty::Range | Ty::GpuBuffer(_) => match builtins::property(&recv, n) {
                Some(t) => t,
                None if builtins::method_of(&recv, n).is_some() => {
                    self.error(name.span, format!("`{n}` is a method; call it with `{n}(…)`"));
                    Ty::Error
                }
                None => {
                    let what = self.a(&recv);
                    let names = builtins::member_names(&recv).iter().map(|s| s.to_string()).collect();
                    self.no_member(name, &format!("{what} has no property `{n}`"), names);
                    Ty::Error
                }
            },
            Ty::Generic(k) => {
                let prop = self.type_params[*k]
                    .constraint
                    .and_then(|i| self.ifaces[i].props.iter().find(|(p, _)| p == n).map(|(_, t)| t.clone()));
                match prop {
                    Some(t) => t,
                    None => {
                        let pname = self.type_params[*k].name.clone();
                        self.error(name.span, format!("`{pname}` has no property `{n}` that every type has"))
                            .help(format!("require an interface with it, like `<{pname}: Named>` for `name: String`"));
                        Ty::Error
                    }
                }
            }
            Ty::Iface(id) => match self.ifaces[*id].props.iter().find(|(p, _)| p == n) {
                Some((_, t)) => t.clone(),
                None if self.ifaces[*id].methods.iter().any(|(m, _)| m == n) => {
                    self.error(name.span, format!("`{n}` is a method; call it with `{n}(…)`"));
                    Ty::Error
                }
                None => {
                    let def = &self.ifaces[*id];
                    let iname = def.name.clone();
                    let names = def.props.iter().map(|(p, _)| p.clone()).collect();
                    self.no_member(name, &format!("`{iname}` has no property `{n}`"), names);
                    Ty::Error
                }
            },
            Ty::View if self.builtins.modifier(n).is_some() => {
                self.error(name.span, format!("`{n}` is a modifier; call it with `.{n}(…)`"));
                Ty::Error
            }
            Ty::Enum(id) if self.enums[*id].methods.iter().any(|m| m.name == n) => {
                self.error(name.span, format!("`{n}` is a method; call it with `{n}()`"));
                Ty::Error
            }
            t => {
                let what = self.a(t);
                self.error(name.span, format!("{what} has no property `{n}`"));
                Ty::Error
            }
        };
        if wrap { Ty::opt(t) } else { t }
    }

    /// `.name` on something with no value: almost always a line starting
    /// with `.` that was meant as an enum case, but continues the line before.
    fn leading_dot(&mut self, name: &Ident) {
        let n = &name.name;
        self.error(name.span, format!("`.{n}` continues the line before it, which has no value"))
            .help(format!("a line starting with `.` continues the previous line (like a modifier); for an enum case, write the enum's name first, like `Light.{n}` for an enum called `Light`"));
    }

    fn no_member(&mut self, name: &Ident, msg: &str, candidates: Vec<String>) {
        let hint = suggest(&name.name, candidates.iter().map(String::as_str)).map(|s| format!("did you mean `{s}`?"));
        let d = self.error(name.span, msg);
        d.label("unknown");
        if let Some(h) = hint {
            d.help(h);
        }
    }

    /// Handles `?.` on a member access or call. Returns (receiver type, wrap result in `?`).
    fn receiver(&mut self, ot: Ty, span: Span, optional: bool, member: &str) -> Option<(Ty, bool)> {
        match (ot, optional) {
            (Ty::Opt(inner), true) => Some((*inner, true)),
            (Ty::Opt(_), false) => {
                self.error(span, "this might be `nil`")
                    .label("optional value")
                    .help(format!("use `?.{member}` to use it only when there is a value, or unwrap it with `if let`"));
                None
            }
            (Ty::Error, _) => Some((Ty::Error, false)),
            (t, true) => Some((t, false)),
            (t, false) => Some((t, false)),
        }
    }

    // ===== calls =====

    fn set_callee(&mut self, callee: Callee) {
        if let Some(frame) = self.frames.last_mut() {
            frame.callee = Some(callee);
        }
    }

    fn call(&mut self, callee: &Expr, args: &[Arg], trailing: Option<&Expr>, span: Span, expected: Option<&Ty>) -> Ty {
        match &callee.kind {
            ExprKind::Name(n) => self.call_name(n, callee.span, args, trailing, span, expected),
            ExprKind::DotName(n) => {
                let t = self.dot_name(n, callee.span, expected, true);
                if let Ty::Enum(id) = t {
                    self.case_call(id, n, callee.span, args, trailing, span);
                }
                t
            }
            ExprKind::Member { object, name, .. } if name.name == COMPLETION_MARK => {
                self.complete_member(object);
                Ty::Error
            }
            ExprKind::Member { object, name, optional } => {
                self.method_call(callee.id, object, name, *optional, args, trailing, span, expected)
            }
            ExprKind::GenericName(n, targs) => match self.generic_name_ty(n, targs, callee.span) {
                Ty::Set(t) if n == "Set" => self.set_init(Some(*t), args, trailing, span, expected),
                Ty::GpuBuffer(t) if n == "GPUBuffer" => self.gpu_buffer_init(Some(*t), args, trailing, span, expected),
                Ty::Shared(t) if n == "Shared" => self.shared_init(Some(*t), args, trailing, span, expected),
                Ty::Struct(id) => {
                    let name = self.structs[id].name.clone();
                    self.call_name(&name, callee.span, args, trailing, span, expected)
                }
                Ty::Enum(_) => {
                    self.error(callee.span, format!("enums can't be called; pick a case, like `{n}<…>.someCase(…)`"));
                    Ty::Error
                }
                _ => {
                    self.args_unchecked(args, trailing);
                    Ty::Error
                }
            },
            _ => {
                let t = self.expr(callee, None);
                self.set_callee(Callee::Value);
                self.call_value(&t, "this", args, trailing, span)
            }
        }
    }

    fn call_name(
        &mut self,
        n: &str,
        name_span: Span,
        args: &[Arg],
        trailing: Option<&Expr>,
        span: Span,
        expected: Option<&Ty>,
    ) -> Ty {
        if n == COMPLETION_MARK {
            self.complete_names();
            return Ty::Error;
        }
        if let Some(module) = n.strip_suffix(COMPLETION_MARK).and_then(|m| m.strip_suffix('.')) {
            self.args_unchecked(args, trailing);
            self.complete_module(module);
            return Ty::Error;
        }
        match self.lookup(n).map(|l| l.span) {
            Some(decl) => self.note(name_span, decl),
            None => self.note_global(name_span, n),
        }
        if self.lookup(n).is_none() {
            match self.globals.get(n).copied() {
                Some(Global::GenericFn(t) | Global::GenericStruct(t)) => {
                    let (params, ret) = self.template_sig(t);
                    let Some(targs) = self.infer(t, &params, ret.as_ref(), args, trailing, expected, span) else {
                        self.args_unchecked(args, trailing);
                        return Ty::Error;
                    };
                    return match self.specialize(t, targs, name_span) {
                        Some(name) => self.call_name(&name, name_span, args, trailing, span, expected),
                        None => {
                            self.args_unchecked(args, trailing);
                            Ty::Error
                        }
                    };
                }
                Some(Global::GenericEnum(_)) => {
                    self.error(name_span, format!("enums can't be called; pick a case, like `{n}.someCase(…)`"));
                    return Ty::Error;
                }
                _ => {}
            }
        }
        let what = format!("`{n}`");
        // A constant that holds a function.
        if self.lookup(n).is_none()
            && let Some(Global::Const(i)) = self.globals.get(n).copied()
        {
            let t = self.const_type(i, name_span);
            if !matches!(t, Ty::Fn(..)) && !t.has_error() {
                self.args_unchecked(args, trailing);
                self.error(name_span, format!("`{n}` is a constant, not a function")).help("remove the parentheses");
                return Ty::Error;
            }
            self.set_callee(Callee::Value);
            return self.call_value(&t, &what, args, trailing, span);
        }
        if let Some(l) = self.lookup(n).cloned() {
            return match l.kind {
                Kind::Fn(sig, origin) => {
                    self.set_callee(match origin {
                        FnOrigin::Method(owner) => Callee::SelfMethod { owner, name: n.to_string() },
                        FnOrigin::View => Callee::ViewFn(n.to_string()),
                        FnOrigin::Local(decl) => Callee::LocalFn { name: n.to_string(), decl },
                    });
                    self.args(&what, &sig.params, args, trailing, span);
                    sig.ret
                }
                _ => {
                    self.set_callee(Callee::Value);
                    self.call_value(&l.ty, &what, args, trailing, span)
                }
            };
        }
        match self.globals.get(n).copied() {
            Some(Global::GenericFn(_) | Global::GenericStruct(_) | Global::GenericEnum(_) | Global::Const(_)) => {
                unreachable!("handled above")
            }
            Some(Global::Fn(_)) if self.kernels.contains_key(n) => {
                self.error(span, format!("`{n}` is a kernel: run it with `gpu.run({n}, over: …)`"));
                self.args_unchecked(args, trailing);
                Ty::Error
            }
            Some(Global::Fn(i)) => {
                let sig = self.fns[i].clone();
                self.set_callee(Callee::Fn(n.to_string()));
                self.args(&what, &sig.params, args, trailing, span);
                sig.ret
            }
            Some(Global::Struct(id)) => {
                self.set_callee(Callee::StructInit(id));
                let mut params: Vec<ParamSig> = self.structs[id]
                    .fields
                    .iter()
                    .map(|f| ParamSig { has_default: f.has_default, ..ParamSig::new(&f.name, f.ty.clone()) })
                    .collect();
                // The prelude's `Error("reason")` and `RichText("text")` need no label.
                let unlabeled = Some(id) == self.prelude_error()
                    || self.structs[id].name == "RichText" && self.structs[id].span.file == crate::source::PRELUDE_FILE;
                if unlabeled && args.first().is_some_and(|a| a.label.is_none()) {
                    params[0].unlabeled = true;
                }
                for a in args {
                    let Some(l) = &a.label else { continue };
                    let field = self.structs[id].fields.iter().find(|f| f.name == l.name).map(|f| f.span);
                    if let Some(decl) = field {
                        let owner = self.structs[id].name.clone();
                        self.check_private_member(&format!("field `{}`", l.name), &owner, decl, l.span);
                    }
                }
                self.args(&what, &params, args, trailing, span);
                Ty::Struct(id)
            }
            Some(Global::View(i)) => {
                let params = self.views[i].clone();
                self.set_callee(Callee::View(n.to_string()));
                self.next_content = Some(Content::View);
                self.args(&what, &params, args, trailing, span);
                self.next_content = None;
                Ty::View
            }
            Some(Global::Enum(id)) => {
                let example = self.enums[id].cases.first().map_or("case".to_string(), |c| c.name.clone());
                self.error(name_span, format!("enums can't be called; pick a case, like `{n}.{example}`"));
                Ty::Error
            }
            Some(Global::Iface(_)) => {
                self.error(name_span, format!("`{n}` is an interface, so it can't be created directly"))
                    .help(format!("create a value of a type that conforms to it, like `struct Circle: {n}`"));
                Ty::Error
            }
            Some(Global::App) => {
                self.error(name_span, "the app can't be shown inside a view")
                    .help("move its content into a `view` and show that");
                Ty::Error
            }
            None => {
                if let Some(params) = self.builtins.view(n) {
                    self.set_callee(Callee::BuiltinView(n.to_string()));
                    let saved = self.tag_ty.take();
                    self.next_content = Some(match n {
                        "Menu" | "RibbonMenu" => Content::Menu,
                        "Ribbon" => Content::Ribbon,
                        "RibbonTab" => Content::RibbonTab,
                        "Table" => Content::Table,
                        _ => Content::Layout,
                    });
                    self.args(&what, &params, args, trailing, span);
                    self.next_content = None;
                    if n == "MenuItem" {
                        self.menu_shortcut(args);
                    }
                    self.tag_ty = saved;
                    // A stepper counts in `Int`s or `Float`s.
                    if n == "Stepper" {
                        if let Some(a) = args.iter().find(|a| a.label.as_ref().is_some_and(|l| l.name == "value")) {
                            let t = self.types.get(&a.value.id).cloned().unwrap_or(Ty::Error);
                            if !matches!(t, Ty::Int | Ty::Float) && !t.has_error() {
                                let what = self.a(&t);
                                self.error(a.value.span, format!("a `Stepper` changes an `Int` or a `Float`, not {what}"));
                            }
                        }
                    }
                    return Ty::View;
                }
                if builtins::FUNCTION_NAMES.contains(&n) {
                    self.set_callee(Callee::BuiltinFn(n.to_string()));
                }
                match n {
                    "Int" | "Float" | "Float32" | "String" => return self.conversion(n, args, trailing, span),
                    "sqrt" | "exp" | "log" | "log10" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "floor" | "ceil"
                    | "round" | "pow" | "atan2"
                        if trailing.is_none() && args.len() == math_arity(n) && args.iter().all(|a| a.label.is_none()) =>
                    {
                        return self.math_fn(n, args);
                    }
                    "Data" => return self.data_init(args, trailing, span),
                    "Set" => return self.set_init(None, args, trailing, span, expected),
                    "GPUBuffer" => return self.gpu_buffer_init(None, args, trailing, span, expected),
                    "Shared" => return self.shared_init(None, args, trailing, span, expected),
                    "background" => return self.background(args, trailing, span),
                    "serveHTTP" if args.iter().any(|a| a.label.as_ref().is_some_and(|l| l.name == "workers")) => {
                        return self.serve_workers(args, trailing, span);
                    }
                    "toJson" | "toBinary" | "fromJson" | "fromBinary" => {
                        return self.codec_call(n, args, trailing, span, expected);
                    }
                    "abs" | "min" | "max" => return self.numeric_fn(n, args, trailing, span),
                    "zip" => return self.zip(args, trailing, span),
                    "scrollTo" => {
                        let sig = self.builtins.function(n).unwrap();
                        self.args(&what, &sig.params, args, trailing, span);
                        let id = args.first().filter(|a| a.label.is_none());
                        let within = args.iter().find(|a| a.label.as_ref().is_some_and(|l| l.name == "in"));
                        let helps = [
                            (id, "give it the `.id(…)` of the view to scroll to"),
                            (within, "give `in:` the `.id(…)` of the list (or other view) to scroll in"),
                        ];
                        for (a, help) in helps {
                            let Some(a) = a else { continue };
                            let t = self.types.get(&a.value.id).cloned().unwrap_or(Ty::Error);
                            if !matches!(t, Ty::Int | Ty::Str | Ty::Error) {
                                let what = self.a(&t);
                                self.error(a.value.span, format!("`scrollTo` needs an `Int` or `String`, found {what}")).help(help);
                            }
                        }
                        return Ty::Void;
                    }
                    "request" => {
                        let sig = self.builtins.function(n).unwrap();
                        let ret = sig.ret.clone();
                        self.args(&what, &sig.params, args, trailing, span);
                        let labeled = |name: &str| args.iter().find(|a| a.label.as_ref().is_some_and(|l| l.name == name));
                        if let (Some(_), Some(data)) = (labeled("body"), labeled("bodyData")) {
                            self.error(data.value.span, "a request sends `body:` or `bodyData:`, not both")
                                .help("give text as `body:` and bytes as `bodyData:`");
                        }
                        return ret;
                    }
                    "runJavaScript" => {
                        let sig = self.builtins.function(n).unwrap();
                        self.args(&what, &sig.params, args, trailing, span);
                        if let Some(a) = args.iter().find(|a| a.label.as_ref().is_some_and(|l| l.name == "in")) {
                            let t = self.types.get(&a.value.id).cloned().unwrap_or(Ty::Error);
                            if !matches!(t, Ty::Int | Ty::Str | Ty::Error) {
                                let what = self.a(&t);
                                self.error(a.value.span, format!("`runJavaScript` needs an `Int` or `String`, found {what}"))
                                    .help("give `in:` the `.id(…)` of the web view");
                            }
                        }
                        return Ty::Void;
                    }
                    "startEditing" => {
                        let sig = self.builtins.function(n).unwrap();
                        self.args(&what, &sig.params, args, trailing, span);
                        if let Some(a) = args.first().filter(|a| a.label.is_none()) {
                            let t = self.types.get(&a.value.id).cloned().unwrap_or(Ty::Error);
                            if !matches!(t, Ty::Int | Ty::Str | Ty::Error) {
                                let what = self.a(&t);
                                self.error(a.value.span, format!("`startEditing` needs an `Int` or `String`, found {what}"))
                                    .help("give it the `.id(…)` of the text field or code editor to edit");
                            }
                        }
                        return Ty::Void;
                    }
                    "print" | "printError" => {
                        if let Some(a) = args.iter().find(|a| matches!(a.value.kind, ExprKind::Spread(_))) {
                            self.error(a.value.span, format!("`{n}` takes its values one by one"))
                                .help("print the list itself, without `...`, or join its items into one string");
                            for a in args {
                                self.expr(spread_list(&a.value), None);
                            }
                            return Ty::Void;
                        }
                        let sig = self.builtins.function(n).unwrap();
                        self.args(&what, &sig.params, args, trailing, span);
                        if let Some(Some(ArgRef::Many(from, count))) = self.frames.last().and_then(|f| f.args.first().copied()) {
                            for arg in &args[from..from + count] {
                                let t = self.types.get(&arg.value.id).cloned().unwrap_or(Ty::Error);
                                self.showable(&t, arg.value.span);
                            }
                        }
                        return Ty::Void;
                    }
                    _ => {}
                }
                if let Some(sig) = self.builtins.function(n) {
                    self.args(&what, &sig.params, args, trailing, span);
                    return sig.ret;
                }
                self.unknown_name(n, name_span);
                Ty::Error
            }
        }
    }

    /// `background(work: { … }) { result in … }`: `work` runs on another
    /// thread with copies of the values it uses, and `done` gets a copy of
    /// its result on the UI thread. So `work` may only use values that can be
    /// copied that way (not `state`, bindings, or the app's functions), and
    /// its result must be something `toBinary` could save.
    ///
    /// `work` may take the job (`work: { job in … }`), to report progress
    /// (`job.progress(0.5)`, to the `progress:` block) and see whether it was
    /// cancelled (`job.isCancelled()`). `background` returns the job.
    fn background(&mut self, args: &[Arg], trailing: Option<&Expr>, span: Span) -> Ty {
        // `await background(work: { … })`: the result goes on from the `await`.
        let awaited = args.last().map(|a| &a.value).filter(|v| matches!(v.kind, ExprKind::Continuation));
        let args = &args[..args.len() - awaited.is_some() as usize];
        let (work_block, trailing) = match (awaited, trailing) {
            // (`await background { … }`: the block is the work.)
            (Some(_), Some(t)) if !args.iter().any(|a| a.label.as_ref().is_some_and(|x| x.name == "work")) => (Some(t), None),
            _ => (None, trailing),
        };
        let labeled = |l: &str| args.iter().find(|a| a.label.as_ref().is_some_and(|x| x.name == l));
        let work = labeled("work").map(|a| &a.value).or(work_block);
        let progress = labeled("progress");
        let done = awaited.or(trailing).or_else(|| labeled("done").map(|a| &a.value));
        let (Some(work), Some(done)) = (work, done) else {
            self.error(span, "write it as `background(work: { … }) { result in … }`");
            return builtins::JOB;
        };
        for a in args {
            match &a.label {
                Some(l) if matches!(l.name.as_str(), "work" | "progress" | "done") => {}
                Some(l) => {
                    self.error(l.span, format!("`background` has no `{}:`", l.name))
                        .help("it takes `work:`, `progress:` and the block for the result");
                }
                None => {
                    self.error(a.value.span, "`background`'s values need their labels")
                        .help("write it as `background(work: { … }) { result in … }`");
                }
            }
        }
        if let Some(p) = progress {
            self.expect(&p.value, &Ty::func(vec![Ty::Float, Ty::Str], Ty::Void));
        }
        let ExprKind::Closure { params, body } = &work.kind else {
            self.error(work.span, "`work:` must be a block, like `work: { compute(input) }`");
            return builtins::JOB;
        };
        if params.len() > 1 {
            self.error(work.span, "the `work:` block takes at most one value: the job")
                .help("it uses the values around it: `let input = x` then `background(work: { job in compute(input) }) { … }`");
            return builtins::JOB;
        }
        let expected = (!params.is_empty()).then(|| Ty::func(vec![builtins::JOB], Ty::Any));
        let wt = self.expr(work, expected.as_ref());
        let result = match wt {
            Ty::Fn(_, r) => *r,
            _ => Ty::Error,
        };
        if result == Ty::Void {
            self.error(work.span, "the `work:` block must end with the value it computes")
                .help("the result goes to the block after it: `background(work: { total(items) }) { sum in … }`");
        } else if let Err(why) = self.saveable(&result) {
            let what = self.a(&result);
            self.error(work.span, format!("background work can't return {what}")).help(why);
        }
        self.thread_captures(body, params, work.span, "background work");
        if result != Ty::Void && !result.has_error() {
            self.expect(done, &Ty::func(vec![result], Ty::Void));
        }
        builtins::JOB
    }

    /// `serveHTTP(port:host:workers:start:)`: `start` runs on each of the
    /// worker threads and makes that thread's block for requests.
    fn serve_workers(&mut self, args: &[Arg], trailing: Option<&Expr>, span: Span) -> Ty {
        self.set_callee(Callee::BuiltinFn("serveHTTP workers".into()));
        let labeled = |l: &str| args.iter().find(|a| a.label.as_ref().is_some_and(|x| x.name == l)).map(|a| &a.value);
        for a in args {
            match &a.label {
                Some(l) if matches!(l.name.as_str(), "port" | "host" | "workers" | "start") => {}
                Some(l) => {
                    self.error(l.span, format!("`serveHTTP` with workers has no `{}:`", l.name))
                        .help("it takes `port:`, `host:`, `workers:` and `start:`");
                }
                None => {
                    self.error(a.value.span, "`serveHTTP`'s values need their labels");
                }
            }
        }
        match labeled("port") {
            Some(p) => {
                self.expect(p, &Ty::Int);
            }
            None => {
                self.error(span, "`serveHTTP` needs a `port:`");
            }
        }
        if let Some(h) = labeled("host") {
            self.expect(h, &Ty::Str);
        }
        if let Some(w) = labeled("workers") {
            self.expect(w, &Ty::Int);
        }
        let Some(start) = labeled("start").or(trailing) else {
            self.error(span, "with `workers:`, each worker makes its own block for requests: add `start: { … }`")
                .help("`serveHTTP(port: 8080, workers: 4, start: { { r in respondHTTP(r.id, body: Data(text: \"hi\")) } })`");
            return Ty::Int;
        };
        let ExprKind::Closure { body, params } = &start.kind else {
            self.error(start.span, "`start:` must be a block, like `start: { makeHandler() }`");
            return Ty::Int;
        };
        if !params.is_empty() {
            self.error(start.span, "the `start:` block takes no values");
            return Ty::Int;
        }
        let handler = Ty::func(vec![builtins::SERVER_REQUEST], Ty::Void);
        self.expect(start, &Ty::func(vec![], handler));
        self.thread_captures(body, params, start.span, "a worker's `start:` block");
        Ty::Int
    }

    /// What a block run on another thread (`what`: "background work") uses
    /// from outside: copied in, so it must be plain values (or functions
    /// that use none, or `Shared` values).
    fn thread_captures(&mut self, body: &Block, params: &[Ident], span: Span, what: &str) {
        let mut free = std::collections::BTreeSet::new();
        crate::codegen::free_block(body, &mut params.iter().map(|p| p.name.clone()).collect(), &mut free);
        for name in &free {
            let Some(local) = self.lookup(name).cloned() else { continue };
            let problem = match &local.kind {
                Kind::State => Some(format!("`{name}` is `state`, which the app keeps changing")),
                Kind::Bind => Some(format!("`{name}` is a binding to the app's data")),
                Kind::Field | Kind::SelfValue => Some(format!("`{name}` belongs to `self`")),
                Kind::Fn(_, FnOrigin::Local(_)) => Some(format!("`{name}` is declared inside a function")),
                Kind::Fn(..) => Some(format!("`{name}` is a function of the app or view")),
                _ => None,
            };
            if let Some(problem) = problem {
                let help = if matches!(local.kind, Kind::Fn(_, FnOrigin::Local(_))) {
                    "move the function to the top level of the file, and pass it what it needs".to_string()
                } else if matches!(local.kind, Kind::Fn(..)) {
                    "move the function out of the `app` or `view` to the top level, and pass it what it needs".to_string()
                } else {
                    format!("copy what it needs first, like `let input = {name}`, and use that")
                };
                self.error(span, format!("{what} can't use `{name}`: {problem}")).help(help);
            } else if let Err(why) = self.sendable(&local.ty) {
                let kind = self.a(&local.ty);
                self.error(span, format!("{what} can't use `{name}`, which is {kind}")).help(why);
            }
        }
    }

    /// `Data()`, `Data(bytes: [Int])`, `Data(text: String)`, `Data(float32s:)`
    /// and `Data(float64s:)` (with `bigEndian:`).
    fn data_init(&mut self, args: &[Arg], trailing: Option<&Expr>, span: Span) -> Ty {
        let label = args.first().and_then(|a| a.label.as_ref()).map(|l| l.name.as_str());
        match (args, label) {
            ([], _) if trailing.is_none() => {}
            ([a], Some("bytes")) => {
                self.expect(&a.value, &Ty::list(Ty::Int));
            }
            ([a], Some("text")) => {
                self.expect(&a.value, &Ty::Str);
            }
            ([a, rest @ ..], Some(l @ ("float32s" | "float64s"))) if rest.len() <= 1 && trailing.is_none() => {
                if let [b] = rest {
                    if b.label.as_ref().map(|x| x.name.as_str()) != Some("bigEndian") {
                        self.error(b.value.span, "the second value is `bigEndian: Bool`");
                    }
                    self.expect(&b.value, &Ty::Bool);
                }
                // `[Float32]` or `[Float]` for 32-bit floats; `[Float]` for 64-bit.
                let want32 = l == "float32s";
                let t = self.expr(&a.value, Some(&Ty::list(if want32 { Ty::Float32 } else { Ty::Float })));
                let ok = match &t {
                    Ty::List(e) => **e == Ty::Float || (want32 && **e == Ty::Float32) || e.is_error(),
                    Ty::Error => true,
                    _ => false,
                };
                if !ok {
                    let what = self.a(&t);
                    let want = if want32 { "a `[Float32]` or a `[Float]`" } else { "a `[Float]`" };
                    self.error(a.value.span, format!("`{l}:` takes {want}, not {what}"));
                }
            }
            _ => {
                for a in args {
                    self.expr(&a.value, None);
                }
                self.error(span, "make Data with `Data()`, `Data(bytes: [Int])`, `Data(text: String)`, `Data(float32s: […])` or `Data(float64s: [Float])`");
            }
        }
        Ty::Data
    }

    /// `toJson(value, pretty:)`, `toBinary(value)`: any value that can be
    /// saved. `fromJson(text)`, `fromBinary(data)`: the type comes from where
    /// the result goes (`let p: Project? = fromJson(text)`).
    fn codec_call(&mut self, n: &str, args: &[Arg], trailing: Option<&Expr>, span: Span, expected: Option<&Ty>) -> Ty {
        let encode = n.starts_with("to");
        let input = if n == "fromBinary" { Ty::Data } else { Ty::Str };
        let Some(first) = args.first().filter(|a| a.label.is_none() && trailing.is_none()) else {
            self.error(span, format!("write it as `{n}(value)`"));
            return Ty::Error;
        };
        if encode {
            let t = self.expr(&first.value, None);
            if let Err(why) = self.saveable(&t) {
                let what = self.a(&t);
                self.error(first.value.span, format!("{what} can't be saved with `{n}`")).help(why);
            }
            match &args[1..] {
                [] => {}
                [p] if n == "toJson" && p.label.as_ref().is_some_and(|l| l.name == "pretty") => {
                    self.expect(&p.value, &Ty::Bool);
                }
                _ => {
                    self.error(span, if n == "toJson" { "write it as `toJson(value)` or `toJson(value, pretty: true)`" } else { "write it as `toBinary(value)`" });
                }
            }
            return if n == "toJson" { Ty::Str } else { Ty::Data };
        }
        self.expect(&first.value, &input);
        if args.len() > 1 {
            self.error(span, format!("write it as `{n}(value)`"));
        }
        match expected.map(strip_opt) {
            Some(t) if !t.has_error() && *t != Ty::Any && *t != Ty::Void => {
                let t = t.clone();
                if let Err(why) = self.saveable(&t) {
                    let what = self.a(&t);
                    self.error(span, format!("{what} can't be read with `{n}`")).help(why);
                }
                Ty::opt(t)
            }
            Some(t) if t.has_error() => Ty::Error,
            _ => {
                self.error(span, format!("can't tell what type `{n}` should read"))
                    .help(format!("give the result a type, like `let project: Project? = {n}(…)`"));
                Ty::Error
            }
        }
    }

    /// Can values of `t` be written as JSON or binary? Err says why not.
    fn saveable(&self, t: &Ty) -> Result<(), String> {
        self.saveable_in(t, &mut Vec::new())
    }

    /// `saveable`, with the structs, enums and interfaces being looked into
    /// (`open`): a type that contains itself (an enum of lists of itself, a
    /// tree) is saveable if the rest of it is.
    fn saveable_in(&self, t: &Ty, open: &mut Vec<Ty>) -> Result<(), String> {
        if matches!(t, Ty::Struct(_) | Ty::Enum(_) | Ty::Iface(_)) {
            if open.contains(t) {
                return Ok(());
            }
            open.push(t.clone());
            let result = self.saveable_parts(t, open);
            open.pop();
            return result;
        }
        self.saveable_parts(t, open)
    }

    fn saveable_parts(&self, t: &Ty, open: &mut Vec<Ty>) -> Result<(), String> {
        match t {
            Ty::Int | Ty::Float | Ty::Float32 | Ty::Bool | Ty::Str | Ty::Data | Ty::Range | Ty::Error | Ty::Generic(_) => Ok(()),
            Ty::List(e) | Ty::Opt(e) | Ty::Set(e) => self.saveable_in(e, open),
            Ty::Dict(k, v) => {
                if !matches!(**k, Ty::Str | Ty::Int | Ty::Bool) && !matches!(**k, Ty::Enum(_)) {
                    return Err("dictionary keys must be String, Int, Bool or an enum".into());
                }
                self.saveable_in(v, open)
            }
            Ty::Struct(id) => {
                for f in &self.structs[*id].fields {
                    self.saveable_in(&f.ty, open).map_err(|e| format!("field `{}`: {e}", f.name))?;
                }
                Ok(())
            }
            Ty::Enum(id) => {
                for c in &self.enums[*id].cases {
                    for f in &c.fields {
                        self.saveable_in(&f.ty, open).map_err(|e| format!("case `{}`: {e}", c.name))?;
                    }
                }
                Ok(())
            }
            Ty::Fn(..) => Err("functions can't be saved".into()),
            Ty::GpuBuffer(_) => Err("GPU buffers can't be saved; save what `read()` gives".into()),
            Ty::Shared(_) => Err("a `Shared` value can't be saved; save what `get()` gives".into()),
            Ty::Iface(i) => {
                // Saved with its type's name, so any conforming type can be loaded back.
                for (t, _, _) in self.conforms.iter().filter(|(_, j, _)| j == i) {
                    self.saveable_in(t, open).map_err(|e| format!("`{}` (a `{}`): {e}", self.show(t), self.ifaces[*i].name))?;
                }
                Ok(())
            }
            Ty::View => Err("views can't be saved".into()),
            Ty::Void | Ty::Any => Err("this has no value to save".into()),
        }
    }

    /// `abs(x)`, `min(a, b, …)`, `max(a, b, …)`: on `Int`s or `Float`s.
    /// `sqrt(x)`, `pow(x, p)` and the other math functions: on `Float`s, or
    /// on `Float32`s (a `Float32` gives a `Float32`; literals go along with
    /// the other argument). Inside a kernel, on `Float32`s.
    fn math_fn(&mut self, n: &str, args: &[Arg]) -> Ty {
        let literal = |e: &Expr| matches!(e.kind, ExprKind::Int(_) | ExprKind::Float(_));
        let lead = args.iter().position(|a| !literal(&a.value)).unwrap_or(0);
        let hint = if self.in_kernel { Ty::Float32 } else { Ty::Float };
        let t = self.expr(&args[lead].value, Some(&hint));
        let ty = match t {
            Ty::Float32 => Ty::Float32,
            Ty::Error => Ty::Error,
            _ if self.in_kernel => {
                self.mismatch(args[lead].value.span, &Ty::Float32, &t);
                Ty::Float32
            }
            Ty::Float => Ty::Float,
            _ => {
                self.mismatch(args[lead].value.span, &Ty::Float, &t);
                Ty::Float
            }
        };
        for (i, a) in args.iter().enumerate() {
            if i != lead {
                self.expect(&a.value, &ty);
            }
        }
        let _ = n;
        ty
    }

    fn numeric_fn(&mut self, n: &str, args: &[Arg], trailing: Option<&Expr>, span: Span) -> Ty {
        if let Some(a) = args.iter().find(|a| matches!(a.value.kind, ExprKind::Spread(_))) {
            let e = self.error(a.value.span, format!("`{n}` takes its values one by one"));
            if n != "abs" {
                let word = if n == "min" { "smallest" } else { "largest" };
                e.help(format!("for the {word} item of a list, write `list.{n}()`"));
            }
            for a in args {
                self.expr(spread_list(&a.value), None);
            }
            return Ty::Error;
        }
        let fits = if n == "abs" { args.len() == 1 } else { args.len() >= 2 };
        if !fits || trailing.is_some() || args.iter().any(|a| a.label.is_some()) {
            let shape = if n == "abs" { "abs(x)" } else { &format!("{n}(a, b, …)") };
            self.error(span, format!("write it as `{shape}`"));
            for a in args {
                self.expr(&a.value, None);
            }
            return Ty::Error;
        }
        // The type comes from the first value that isn't a plain number, so
        // `max(0, x)` with a Float `x` is a Float (and `0` is taken as `0.0`).
        let literal = |e: &Expr| matches!(e.kind, ExprKind::Int(_) | ExprKind::Float(_));
        let lead = args.iter().position(|a| !literal(&a.value)).unwrap_or(0);
        let hint = args.iter().any(|a| matches!(a.value.kind, ExprKind::Float(_))).then_some(Ty::Float);
        let t = self.expr(&args[lead].value, hint.as_ref());
        if !t.is_numeric() {
            let what = self.a(&t);
            self.error(args[lead].value.span, format!("`{n}` works on numbers, not {what}"));
            return Ty::Error;
        }
        for (i, a) in args.iter().enumerate() {
            if i != lead {
                self.expect(&a.value, &t);
            }
        }
        t
    }

    /// `Int(x)`, `Float(x)`, `String(x)`.
    fn conversion(&mut self, n: &str, args: &[Arg], trailing: Option<&Expr>, span: Span) -> Ty {
        let [arg] = args else {
            self.error(span, format!("`{n}(…)` takes exactly one value"));
            return Ty::Error;
        };
        if trailing.is_some() || arg.label.is_some() {
            self.error(span, format!("write the conversion as `{n}(value)`"));
        }
        let t = self.expr(&arg.value, None);
        let (target, from_text) = match n {
            "Int" => (Ty::Int, Ty::opt(Ty::Int)),
            "Float" => (Ty::Float, Ty::opt(Ty::Float)),
            "Float32" => (Ty::Float32, Ty::opt(Ty::Float32)),
            _ => {
                self.showable(&t, arg.value.span);
                return Ty::Str;
            }
        };
        match t {
            Ty::Int | Ty::Float | Ty::Float32 => target,
            // Parsing text can fail, so it gives an optional.
            Ty::Str => from_text,
            Ty::Error => target,
            t => {
                let what = self.a(&t);
                self.error(arg.value.span, format!("can't convert {what} to `{n}`"));
                target
            }
        }
    }

    /// Calling a value of function type: arguments have no labels.
    fn call_value(&mut self, t: &Ty, what: &str, args: &[Arg], trailing: Option<&Expr>, span: Span) -> Ty {
        let Ty::Fn(ps, ret) = t else {
            if !t.has_error() {
                let ty = self.a(t);
                self.error(span, format!("{what} is {ty}, not a function"));
            }
            return Ty::Error;
        };
        // (An awaited call's completion block is the last value.)
        let done = args.last().map(|a| &a.value).filter(|v| matches!(v.kind, ExprKind::Continuation));
        if let (Some(_), false) = (done, ps.last().is_some_and(awaitable)) {
            self.not_awaitable(span, what);
        }
        let given = &args[..args.len() - done.is_some() as usize];
        let values: Vec<&Expr> = given.iter().map(|a| &a.value).chain(trailing).chain(done).collect();
        if let Some(label) = args.iter().find_map(|a| a.label.as_ref()) {
            self.error(label.span, "function values take their arguments without labels")
                .help(format!("remove `{}:`", label.name));
        }
        if values.len() != ps.len() {
            let (want, got) = (ps.len() - done.is_some() as usize, values.len() - done.is_some() as usize);
            self.error(span, format!("{what} takes {want} argument(s), but {got} were given"));
        }
        for (v, p) in values.iter().zip(ps) {
            self.expect(v, p);
        }
        for v in values.iter().skip(ps.len()) {
            self.expr(v, None);
        }
        (**ret).clone()
    }

    fn case_call(&mut self, id: usize, n: &str, name_span: Span, args: &[Arg], trailing: Option<&Expr>, span: Span) {
        let Some(case) = self.enum_case(id, n, name_span, true) else { return };
        let index = self.enums[id].cases.iter().position(|c| c.name == n).unwrap();
        self.set_callee(Callee::EnumCase(id, index));
        if case.fields.is_empty() {
            self.error(span, format!("`.{n}` doesn't take values")).help(format!("write `.{n}` without parentheses"));
            return;
        }
        self.args(&format!("`.{n}`"), &case.fields, args, trailing, span);
    }

    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    fn method_call(
        &mut self,
        callee: crate::ast::ExprId,
        object: &Expr,
        name: &Ident,
        optional: bool,
        args: &[Arg],
        trailing: Option<&Expr>,
        span: Span,
        expected: Option<&Ty>,
    ) -> Ty {
        let n = name.name.as_str();
        // `Rect.square(side: 2)`: a `static fn` of a type.
        match self.static_member(object, name) {
            Some((full, Global::Fn(_))) => return self.call_name(&full, name.span, args, trailing, span, expected),
            Some((full, _)) => {
                // (A constant that holds a function: read it, then call that.)
                let t = self.member(callee, object, name, optional);
                self.types.insert(callee, t.clone());
                let _ = full;
                self.set_callee(Callee::Value);
                return self.call_value(&t, &format!("`{n}`"), args, trailing, span);
            }
            None => {}
        }
        // `Shape.circle(radius: 1)`
        if let ExprKind::Name(tn) = &object.kind
            && self.lookup(tn).is_none()
                && let Some(Global::Enum(id)) = self.globals.get(tn).copied() {
                    self.note_global(object.span, tn);
                    self.case_call(id, n, name.span, args, trailing, span);
                    return Ty::Enum(id);
                }
        // `Result<Int>.ok(value: 1)`
        if let ExprKind::GenericName(tn, targs) = &object.kind {
            return match self.generic_name_ty(tn, targs, object.span) {
                Ty::Enum(id) => {
                    self.case_call(id, n, name.span, args, trailing, span);
                    Ty::Enum(id)
                }
                Ty::Error => Ty::Error,
                _ => {
                    self.error(name.span, format!("`{tn}` is a struct, so it has no cases"));
                    Ty::Error
                }
            };
        }
        // `Result.ok(value: 1)`: the type arguments from the case's values.
        if let ExprKind::Name(tn) = &object.kind
            && self.lookup(tn).is_none()
            && let Some(Global::GenericEnum(t)) = self.globals.get(tn).copied()
        {
            self.note_global(object.span, tn);
            let Some((fields, ret)) = self.template_case(t, n) else {
                self.error(name.span, format!("`{tn}` has no case `.{n}`"));
                return Ty::Error;
            };
            let Some(targs) = self.infer(t, &fields, Some(&ret), args, trailing, expected, span) else {
                self.args_unchecked(args, trailing);
                return Ty::Error;
            };
            return match self.specialize(t, targs, object.span).and_then(|nm| self.globals.get(&nm).copied()) {
                Some(Global::Enum(id)) => {
                    self.case_call(id, n, name.span, args, trailing, span);
                    Ty::Enum(id)
                }
                _ => Ty::Error,
            };
        }
        // `gpu.run(…)`, `gpu.sum(…)`…: the GPU (see docs/gpu.md).
        if let ExprKind::Name(g) = &object.kind
            && g == "gpu"
            && self.lookup(g).is_none()
            && !self.globals.contains_key(g)
        {
            return self.gpu_call(name, args, trailing, span);
        }
        let ot = self.expr(object, None);
        let optional = optional || object.in_optional_chain();
        let Some((recv, wrap)) = self.receiver(ot, object.span, optional, n) else { return Ty::Error };
        if recv == Ty::Void {
            self.leading_dot(name);
            return Ty::Error;
        }
        let what = format!("`{n}`");
        let ret = match &recv {
            Ty::Error => Ty::Error,
            Ty::View => {
                self.set_callee(Callee::Modifier(n.to_string()));
                self.modifier_call(name, args, trailing, span)
            }
            // `Graphics`: a built-in struct whose methods are the runtime's.
            t if *t == builtins::GRAPHICS => match builtins::method_of(&recv, n) {
                Some(_) => {
                    // (`g.image(pixels: …)` is another method than `g.image(path, …)`.)
                    let first = args.first().and_then(|a| a.label.as_ref()).map(|l| l.name.as_str());
                    let variant = builtins::graphics_variant(n, first);
                    let m = builtins::method_of(&recv, variant).expect("a variant of a Graphics method");
                    self.set_callee(Callee::Builtin { recv: recv.clone(), name: variant.to_string() });
                    self.args(&what, &m.sig.params, args, trailing, span);
                    m.sig.ret
                }
                None if n == "width" || n == "height" => {
                    self.error(name.span, format!("`{n}` is a field, not a method")).help("remove the parentheses");
                    Ty::Error
                }
                None => {
                    let names = builtins::member_names(&recv).iter().map(|s| s.to_string()).collect();
                    self.no_member(name, &format!("`Graphics` has no method `{n}`"), names);
                    Ty::Error
                }
            },
            // `Scene`: the same, for a `Scene3D`.
            t if *t == builtins::SCENE => match builtins::method_of(&recv, n) {
                Some(m) => {
                    self.set_callee(Callee::Builtin { recv: recv.clone(), name: n.to_string() });
                    self.args(&what, &m.sig.params, args, trailing, span);
                    m.sig.ret
                }
                None if n == "width" || n == "height" => {
                    self.error(name.span, format!("`{n}` is a field, not a method")).help("remove the parentheses");
                    Ty::Error
                }
                None => {
                    let names = builtins::member_names(&recv).iter().map(|s| s.to_string()).collect();
                    self.no_member(name, &format!("`Scene` has no method `{n}`"), names);
                    Ty::Error
                }
            },
            // `BackgroundJob`: its methods are the runtime's too.
            t if *t == builtins::JOB || *t == builtins::SOUND => match builtins::method_of(&recv, n) {
                Some(m) => {
                    self.set_callee(Callee::Builtin { recv: recv.clone(), name: n.to_string() });
                    self.args(&what, &m.sig.params, args, trailing, span);
                    m.sig.ret
                }
                None if n == "id" => {
                    self.error(name.span, format!("`{n}` is a field, not a method")).help("remove the parentheses");
                    Ty::Error
                }
                None => {
                    let names = builtins::member_names(&recv).iter().map(|s| s.to_string()).collect();
                    let ty = if recv == builtins::SOUND { "Sound" } else { "BackgroundJob" };
                    self.no_member(name, &format!("`{ty}` has no method `{n}`"), names);
                    Ty::Error
                }
            },
            Ty::Struct(_) | Ty::Enum(_) => {
                // A field that holds a function is called like a method:
                // `box.host(5)` calls the function in `box.host`.
                let held = match &recv {
                    Ty::Struct(id) => self.structs[*id].fields.iter().find(|f| f.name == n).map(|f| f.ty.clone()),
                    _ => None,
                };
                if let (Some(ft @ Ty::Fn(..)), false) = (held, optional) {
                    self.types.insert(callee, ft.clone());
                    self.set_callee(Callee::Value);
                    return self.call_value(&ft, &what, args, trailing, span);
                }
                let (methods, owner, fields) = match &recv {
                    Ty::Struct(id) => {
                        let d = &self.structs[*id];
                        (d.methods.clone(), d.name.clone(), d.fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>())
                    }
                    Ty::Enum(id) => {
                        let d = &self.enums[*id];
                        (d.methods.clone(), d.name.clone(), Vec::new())
                    }
                    _ => unreachable!(),
                };
                match methods.iter().find(|m| m.name == n) {
                    Some(m) if m.prop => {
                        self.args_unchecked(args, trailing);
                        self.error(name.span, format!("`{n}` is a property, not a method")).help("remove the parentheses");
                        Ty::Error
                    }
                    Some(m) => {
                        self.check_private_member(&format!("method `{n}`"), &owner, m.span, name.span);
                        self.set_callee(Callee::Method { owner: recv.clone(), name: n.to_string() });
                        if m.mutating && !optional {
                            self.mutating_receiver(object, n);
                        } else {
                            // (`x?.change()` changes the value in `x`; and a
                            // method may change its value's items in a loop
                            // without counting as changing.)
                            self.note_write(object);
                        }
                        self.args(&what, &m.sig.params, args, trailing, span);
                        m.sig.ret.clone()
                    }
                    None if fields.iter().any(|f| f == n) => {
                        self.error(name.span, format!("`{n}` is a field, not a method"))
                            .help("remove the parentheses");
                        Ty::Error
                    }
                    None => {
                        let mut names: Vec<String> = methods.iter().map(|m| m.name.clone()).collect();
                        names.extend(fields);
                        self.no_member(name, &format!("`{owner}` has no method `{n}`"), names);
                        Ty::Error
                    }
                }
            }
            // A method of `T: Shape`: one of the interface's (checked for real in each copy).
            Ty::Generic(k) => match self.type_params[*k].constraint {
                Some(i) => match self.ifaces[i].methods.iter().find(|(m, _)| m == n).map(|(_, s)| s.clone()) {
                    Some(sig) => {
                        self.set_callee(Callee::Value);
                        self.args(&what, &sig.params, args, trailing, span);
                        sig.ret
                    }
                    None => {
                        let (pname, iname) = (self.type_params[*k].name.clone(), self.ifaces[i].name.clone());
                        let names = self.ifaces[i].methods.iter().map(|(m, _)| m.clone()).collect();
                        self.no_member(name, &format!("`{pname}` is a `{iname}`, which has no method `{n}`"), names);
                        Ty::Error
                    }
                },
                None => {
                    let pname = self.type_params[*k].name.clone();
                    self.error(name.span, format!("`{pname}` could be any type, so it has no method `{n}`"))
                        .help(format!("require an interface that has it, like `<{pname}: Shape>`"));
                    Ty::Error
                }
            },
            Ty::Iface(id) => {
                let def = &self.ifaces[*id];
                match def.methods.iter().position(|(m, _)| m == n) {
                    Some(index) => {
                        let sig = def.methods[index].1.clone();
                        let mutating = def.mutating[index];
                        self.set_callee(Callee::IfaceMethod { iface: *id, index });
                        if mutating && !optional {
                            self.mutating_receiver(object, n);
                        } else {
                            self.note_write(object);
                        }
                        self.args(&what, &sig.params, args, trailing, span);
                        sig.ret
                    }
                    None => {
                        let (iname, names) = (def.name.clone(), def.methods.iter().map(|(m, _)| m.clone()).collect());
                        self.no_member(name, &format!("`{iname}` has no method `{n}`"), names);
                        Ty::Error
                    }
                }
            }
            Ty::List(elem) if n == "map" => {
                self.set_callee(Callee::Builtin { recv: recv.clone(), name: n.to_string() });
                self.map_call(elem, args, trailing, span)
            }
            // `list.enumerated()`: each item with its position, `[(Int, T)]`.
            Ty::List(elem) if n == "enumerated" => {
                self.set_callee(Callee::Builtin { recv: recv.clone(), name: n.to_string() });
                if !args.is_empty() || trailing.is_some() {
                    self.args_unchecked(args, trailing);
                    self.error(span, "`enumerated()` takes nothing");
                }
                let pair = self.tuple_ty(vec![Ty::Int, (**elem).clone()], span);
                Ty::list(pair)
            }
            // `data.append(other)`, or one byte: `data.append(byte: 255)`.
            Ty::Data if n == "append" => {
                self.set_callee(Callee::Builtin { recv: recv.clone(), name: n.to_string() });
                self.mutating_receiver(object, n);
                let byte = args.first().and_then(|a| a.label.as_ref()).is_some_and(|l| l.name == "byte");
                let p = if byte { ParamSig::new("byte", Ty::Int) } else { ParamSig::unlabeled("data", Ty::Data) };
                self.args(&what, &[p], args, trailing, span);
                Ty::Void
            }
            Ty::List(_) | Ty::Str | Ty::Dict(..) | Ty::Set(_) | Ty::Float | Ty::Int | Ty::Data | Ty::GpuBuffer(_) | Ty::Shared(_) => match builtins::method_of(&recv, n) {
                Some(m) => {
                    self.set_callee(Callee::Builtin { recv: recv.clone(), name: n.to_string() });
                    if m.mutating {
                        self.mutating_receiver(object, n);
                    }
                    self.args(&what, &m.sig.params, args, trailing, span);
                    if let (Ty::List(elem) | Ty::Set(elem), "sorted") = (&recv, n) {
                        let by_given = trailing.is_some() || args.iter().any(|a| a.label.is_some());
                        if !by_given && !matches!(**elem, Ty::Int | Ty::Float | Ty::Float32 | Ty::Str | Ty::Error) {
                            let el = self.a(elem);
                            self.error(span, format!("{el} values have no natural order, so `sorted()` needs a rule"))
                                .help("pass one, like `sorted(by: { a, b in a.title < b.title })`");
                        }
                    }
                    m.sig.ret
                }
                None if builtins::property(&recv, n).is_some() => {
                    self.error(name.span, format!("`{n}` is a property, not a method"))
                        .help("remove the parentheses");
                    Ty::Error
                }
                None => {
                    let ty = self.a(&recv);
                    let names = builtins::member_names(&recv).iter().map(|s| s.to_string()).collect();
                    if recv == Ty::Int && builtins::method_of(&Ty::Float, n).is_some() {
                        let d = self.error(name.span, format!("{ty} has no method `{n}`; it's a `Float` method"));
                        d.help(format!("convert it first: `Float(value).{n}(…)`"));
                        return Ty::Error;
                    }
                    self.no_member(name, &format!("{ty} has no method `{n}`"), names);
                    Ty::Error
                }
            },
            t => {
                let ty = self.a(t);
                self.error(name.span, format!("{ty} has no method `{n}`"));
                Ty::Error
            }
        };
        if wrap && ret != Ty::Void { Ty::opt(ret) } else { ret }
    }

    /// Methods like `append` change their receiver, so it must be a place.
    fn mutating_receiver(&mut self, object: &Expr, method: &str) {
        self.note_write(object);
        match self.place(object) {
            Ok(()) => {}
            Err(PlaceErr::Byte) => {
                self.error(object.span, format!("`{method}` changes its value, but a byte of a `Data` can't be changed this way"))
                    .help("copy the byte into a `var`, and set it back with `data[i] = byte`");
            }
            Err(PlaceErr::NotPlace) => {
                self.error(object.span, format!("`{method}` changes its value, but this is a temporary value"))
                    .help("store it in a `var` first");
            }
            Err(PlaceErr::Const { what, decl, help }) => {
                self.error(object.span, format!("can't call `{method}` on {what}, because `{method}` changes it"))
                    .note_at(decl, "declared here")
                    .help(help);
            }
        }
    }

    fn map_call(&mut self, elem: &Ty, args: &[Arg], trailing: Option<&Expr>, span: Span) -> Ty {
        let f = match (args, trailing) {
            ([], Some(t)) => t,
            ([a], None) if a.label.is_none() => &a.value,
            _ => {
                self.error(span, "`map` takes one function, like `map { x in x * 2 }`");
                return Ty::Error;
            }
        };
        let expected = Ty::func(vec![elem.clone()], Ty::Any);
        match self.expr(f, Some(&expected)) {
            Ty::Fn(_, r) if *r == Ty::Void => {
                self.error(f.span, "the `map` block must produce a value for each item");
                Ty::Error
            }
            Ty::Fn(ps, r) if ps.len() == 1 && self.fits(elem, &ps[0]) => Ty::list(*r),
            Ty::Error => Ty::Error,
            t => {
                let (e, found) = (self.show(elem), self.a(&t));
                self.error(f.span, format!("`map` needs a function that takes `{e}`, found {found}"));
                Ty::Error
            }
        }
    }

    fn modifier_call(&mut self, name: &Ident, args: &[Arg], trailing: Option<&Expr>, span: Span) -> Ty {
        let n = name.name.as_str();
        if n == "tag" || n == "id" {
            let value = match (args, trailing) {
                ([a], None) if a.label.is_none() => &a.value,
                _ => {
                    self.error(span, format!("`.{n}` takes one value, like `.{n}(…)`"));
                    return Ty::View;
                }
            };
            if n == "tag" {
                match self.tag_ty.clone() {
                    Some(t) => {
                        self.expect(value, &t);
                        self.tag_types.insert(value.id, t);
                    }
                    None => {
                        self.expr(value, None);
                        self.error(name.span, "`.tag(…)` only works on the options inside a `Picker` or the pages of a `TabView`");
                    }
                }
            } else {
                let t = self.expr(value, None);
                if !matches!(t, Ty::Int | Ty::Str | Ty::Error) {
                    let what = self.a(&t);
                    self.error(value.span, format!("`.id` needs an `Int` or `String`, found {what}"))
                        .help("use a field that is unique for each item, like `.id(item.id)`");
                }
            }
            return Ty::View;
        }
        match self.builtins.modifier(n) {
            Some(params) => {
                self.next_content = Some(match n {
                    "contextMenu" | "trayIcon" => Content::Menu,
                    "menuBar" => Content::MenuBar,
                    _ => Content::Layout,
                });
                self.args(&format!("`.{n}`"), &params, args, trailing, span);
                self.next_content = None;
                if n == "shortcut" {
                    self.shortcut_key(args);
                }
                Ty::View
            }
            None => {
                let names = builtins::member_names(&Ty::View).iter().map(|s| s.to_string()).collect();
                self.no_member(name, &format!("views have no modifier `.{n}`"), names);
                Ty::Error
            }
        }
    }

    /// `MenuItem(…, shortcut: "cmd+shift+s")`: modifiers and a key, joined
    /// by `+`, or after the symbols `⌘`, `⇧` and `⌥` (as the runtime reads
    /// it: `menu::Shortcut::parse`).
    fn menu_shortcut(&mut self, args: &[Arg]) {
        let Some(arg) = args.iter().find(|a| a.label.as_ref().is_some_and(|l| l.name == "shortcut")) else { return };
        let ExprKind::Str(parts) = &arg.value.kind else { return };
        let [StrPart::Text(text)] = parts.as_slice() else { return };
        const NAMED: &[&str] =
            &["enter", "escape", "tab", "backspace", "delete", "left", "right", "up", "down", "home", "end", "space"];
        let rest = text.trim().trim_start_matches(['⌘', '⇧', '⌥']);
        let mut words: Vec<&str> = rest.split('+').collect();
        if rest.ends_with("++") {
            words.truncate(words.len() - 2);
            words.push("+");
        }
        let key = words.pop().unwrap_or("").trim();
        let bad_modifier = words.iter().find(|m| !matches!(m.trim().to_lowercase().as_str(), "cmd" | "command" | "shift" | "alt" | "option" | "opt"));
        let mut chars = key.chars();
        let key_ok = matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_whitespace()) || NAMED.contains(&key.to_lowercase().as_str());
        if let Some(m) = bad_modifier {
            let help = if m.trim().eq_ignore_ascii_case("ctrl") {
                "`cmd` is Cmd on macOS and Ctrl on Windows and Linux: write `cmd+…`".to_string()
            } else {
                "the modifiers are `cmd`, `shift` and `alt`, like `cmd+shift+s`".to_string()
            };
            self.error(arg.value.span, format!("`{text}` isn't a shortcut a menu item can have")).help(help);
        } else if text.trim().is_empty() || !key_ok {
            self.error(arg.value.span, format!("`{text}` isn't a shortcut a menu item can have")).help(
                "write modifiers and a key, like `cmd+s` or `⇧⌘S`; the key is one character or one of: enter, escape, tab, backspace, delete, left, right, up, down, home, end, space",
            );
        }
    }

    /// `.shortcut("s")`: the key must be one the runtime can match (it
    /// adds Cmd, or Ctrl on Windows, itself).
    fn shortcut_key(&mut self, args: &[Arg]) {
        let Some(arg) = args.first() else { return };
        let ExprKind::Str(parts) = &arg.value.kind else { return };
        let [StrPart::Text(key)] = parts.as_slice() else { return };
        const NAMED: &[&str] =
            &["enter", "escape", "tab", "backspace", "delete", "left", "right", "up", "down", "home", "end"];
        // Shift and Alt may be asked for too: `"shift+s"`, `"alt+shift+left"`.
        // `only+` leaves Cmd out, and then Ctrl may be asked for:
        // `"only+control+g"`, `"only+alt+left"`.
        let only = key.strip_prefix("only+").filter(|r| !r.is_empty());
        let mut bare = only.unwrap_or(key.as_str());
        let (mut control, mut alt) = (false, false);
        loop {
            if let Some(rest) = bare.strip_prefix("shift+").filter(|r| !r.is_empty()) {
                bare = rest;
            } else if let Some(rest) = bare.strip_prefix("alt+").filter(|r| !r.is_empty()) {
                (bare, alt) = (rest, true);
            } else if let Some(rest) = bare.strip_prefix("control+").filter(|r| only.is_some() && !r.is_empty()) {
                (bare, control) = (rest, true);
            } else {
                break;
            }
        }
        let held = &key[..key.len() - bare.len()];
        let mut chars = bare.chars();
        let single = matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_whitespace() && !c.is_uppercase());
        if (single || NAMED.contains(&bare)) && only.is_some() && !control && !alt {
            self.error(arg.value.span, format!("`{key}` isn't a key a shortcut can use"))
                .help("a shortcut with `only+` needs `control+` or `alt+` too, like `\"only+control+g\"`: on its own, the key would type");
            return;
        }
        if single || NAMED.contains(&bare) {
            return;
        }
        let help = if let Some(rest) = bare.strip_prefix("cmd+").or_else(|| bare.strip_prefix("ctrl+")) {
            format!("Cmd (Ctrl on Windows) is added for you: write `.shortcut(\"{held}{rest}\")`")
        } else if bare.chars().count() == 1 {
            format!("use the lowercase letter (add `shift+` for Shift): `.shortcut(\"{held}{}\")`", bare.to_lowercase())
        } else {
            "use one character, like \"s\", or one of: enter, escape, tab, backspace, delete, left, right, up, down, home, end; \
             put `shift+` or `alt+` before it to need Shift or Alt too, and `only+control+` for Ctrl in place of Cmd"
                .to_string()
        };
        self.error(arg.value.span, format!("`{key}` isn't a key a shortcut can use")).help(help);
    }

    /// Matches arguments to parameters by label and checks each value.
    fn args(&mut self, what: &str, params: &[ParamSig], args: &[Arg], trailing: Option<&Expr>, span: Span) {
        let n = params.len();
        let mut assigned: Vec<Option<&Expr>> = vec![None; n];
        let mut positional_end = n;
        // An awaited call: its completion block (which `await` makes) is the
        // last parameter's, and the other arguments are matched as usual.
        let done = args.last().filter(|a| matches!(a.value.kind, ExprKind::Continuation));
        let args = &args[..args.len() - done.is_some() as usize];
        if let Some(done) = done {
            let call = !matches!(
                self.frames.last().and_then(|f| f.callee.as_ref()),
                Some(Callee::Builtin { .. } | Callee::StructInit(_) | Callee::EnumCase(..) | Callee::View(_) | Callee::BuiltinView(_) | Callee::Modifier(_))
            );
            if call && params.last().is_some_and(|p| awaitable(&p.ty)) {
                assigned[n - 1] = Some(&done.value);
                positional_end = n - 1;
            } else {
                self.not_awaitable(span, what);
            }
        }
        let params_end = positional_end;
        if let Some(tr) = trailing {
            match params[..params_end].last() {
                Some(p) if matches!(p.ty, Ty::Fn(..) | Ty::View) => {
                    assigned[params_end - 1] = Some(tr);
                    positional_end = params_end - 1;
                }
                _ => {
                    let open = Span { hi: tr.span.lo + 1, ..tr.span };
                    self.error(open, format!("{what} doesn't take a block after the call"))
                        .label("unexpected block");
                    self.expr(tr, None);
                }
            }
        }
        let mut pi = 0;
        // A parameter that takes any number of values: the arguments it got
        // (from the first, in a row up to the next labelled one), or a list
        // spread into it (`xs...`, then in `assigned`).
        let var_slot = params[..positional_end].iter().position(|p| p.variadic);
        let mut var_args: Option<(usize, usize)> = None;
        let mut collecting = false;
        for (ai, arg) in args.iter().enumerate() {
            let spread = matches!(arg.value.kind, ExprKind::Spread(_));
            if collecting && arg.label.is_none() {
                let vs = var_slot.unwrap();
                if spread || assigned[vs].is_some() {
                    self.spread_alone(&params[vs], arg.value.span);
                    self.expr(spread_list(&arg.value), None);
                } else if let Some((_, n)) = &mut var_args {
                    *n += 1;
                }
                continue;
            }
            collecting = false;
            // The start of the values of the variadic parameter.
            let starts = |j: usize| Some(j) == var_slot && var_args.is_none() && assigned[j].is_none();
            match &arg.label {
                Some(l) => {
                    // (The label is a use of the parameter's name.)
                    if let Some(decl) = params.iter().find(|p| p.label == l.name).map(|p| p.span) {
                        self.note(l.span, decl);
                    }
                    if let Some(j) = (pi..positional_end).find(|&j| params[j].label == l.name && !params[j].unlabeled) {
                        if Some(j) == var_slot && !starts(j) {
                            self.error(l.span, format!("`{}:` is given twice", l.name))
                                .help("its values go one after another, after one label: `name: a, b, c`");
                            self.expr(spread_list(&arg.value), None);
                            continue;
                        }
                        if starts(j) {
                            if spread {
                                assigned[j] = Some(&arg.value);
                            } else {
                                var_args = Some((ai, 1));
                            }
                            collecting = true;
                        } else {
                            assigned[j] = Some(&arg.value);
                        }
                        pi = j + 1;
                        continue;
                    }
                    match params.iter().position(|p| p.label == l.name) {
                        Some(j) if params[j].unlabeled => {
                            self.error(l.span, format!("{what} takes this argument without a label"))
                                .help(format!("remove `{}:`", l.name));
                            if assigned[j].is_none() {
                                assigned[j] = Some(&arg.value);
                                pi = pi.max(j + 1);
                            } else {
                                self.expr(&arg.value, None);
                            }
                        }
                        Some(j) if j >= params_end => {
                            self.error(l.span, format!("`{}:` gets what `await` is waiting for", l.name))
                                .help("leave it out; or remove `await`, to get the result in this block instead");
                            let t = params[j].ty.clone();
                            self.expr(&arg.value, Some(&t));
                        }
                        Some(j) if j >= positional_end => {
                            self.error(l.span, format!("`{}:` is already given by the block after the call", l.name));
                            self.expr(&arg.value, None);
                        }
                        Some(j) if assigned[j].is_some() || (Some(j) == var_slot && var_args.is_some()) => {
                            let e = self.error(l.span, format!("`{}:` is given twice", l.name));
                            if Some(j) == var_slot {
                                e.help("its values go one after another, after one label: `name: a, b, c`");
                            }
                            self.expr(&arg.value, None);
                        }
                        Some(j) if params[j].variadic => {
                            self.error(l.span, format!("`{}:` is in the wrong position", l.name));
                            self.expr(spread_list(&arg.value), None);
                        }
                        Some(j) => {
                            let order: Vec<String> = params
                                .iter()
                                .filter(|p| !p.unlabeled && p.label != DONE_PARAM)
                                .map(|p| format!("`{}:`", p.label))
                                .collect();
                            self.error(l.span, format!("`{}:` is in the wrong position", l.name))
                                .help(format!("arguments go in this order: {}", order.join(", ")));
                            assigned[j] = Some(&arg.value);
                        }
                        None => {
                            let labels: Vec<&str> =
                                params.iter().filter(|p| !p.unlabeled && p.label != DONE_PARAM).map(|p| p.label.as_str()).collect();
                            let guess = suggest(&l.name, labels.iter().copied());
                            // Treat a likely typo as the label it resembles, so the
                            // value is still checked and no "missing" error follows.
                            let guess_slot = guess.and_then(|g| params.iter().position(|p| p.label == g));
                            if let Some(j) = guess_slot.filter(|&j| j < positional_end && assigned[j].is_none()) {
                                assigned[j] = Some(&arg.value);
                                pi = pi.max(j + 1);
                            }
                            let help = match guess {
                                Some(s) => format!("did you mean `{s}:`?"),
                                None if labels.is_empty() => format!("{what} takes no labelled arguments"),
                                None => format!(
                                    "{what} takes {}",
                                    labels.iter().map(|l| format!("`{l}:`")).collect::<Vec<_>>().join(", ")
                                ),
                            };
                            self.error(l.span, format!("{what} has no parameter `{}:`", l.name))
                                .label("unknown label")
                                .help(help);
                            if guess_slot.is_none() {
                                self.expr(&arg.value, None);
                            }
                        }
                    }
                }
                None => {
                    if pi < positional_end {
                        let p = &params[pi];
                        // (An `async` function's completion block isn't one it declares.)
                        let own = n - params.last().is_some_and(|p| p.label == DONE_PARAM) as usize;
                        if !(p.unlabeled || (own == 1 && pi == 0)) {
                            self.error(arg.value.span, format!("this argument needs its label `{}:`", p.label))
                                .help(format!("write `{}: …`", p.label));
                        }
                        if starts(pi) && !spread {
                            var_args = Some((ai, 1));
                            collecting = true;
                        } else {
                            collecting = starts(pi);
                            assigned[pi] = Some(&arg.value);
                        }
                        pi += 1;
                    } else if spread {
                        self.error(arg.value.span, format!("{what} has no parameter that takes any number of values"))
                            .label("`...` passes a list as such values")
                            .help("pass the list itself: remove `...`");
                        self.expr(spread_list(&arg.value), None);
                    } else {
                        let count = match positional_end {
                            0 => "no arguments".to_string(),
                            1 => "1 argument".to_string(),
                            k => format!("{k} arguments"),
                        };
                        self.error(arg.value.span, format!("too many arguments: {what} takes {count}"));
                        self.expr(&arg.value, None);
                    }
                }
            }
        }
        // An `async` function called without `await` (and without a block).
        let not_awaited = params.iter().zip(&assigned).any(|(p, a)| a.is_none() && p.label == DONE_PARAM);
        if not_awaited {
            self.error(span, format!("{what} is `async`: wait for it with `await`"))
                .label("its result comes later")
                .help("write `await` before the call (in an `async fn` or a block), or give the call a block that gets the result: `… { result in … }`");
        }
        let missing: Vec<String> = params
            .iter()
            .zip(&assigned)
            .filter(|(p, a)| a.is_none() && !p.has_default && !p.variadic && p.label != DONE_PARAM)
            .map(|(p, _)| if p.unlabeled { format!("the {} value", p.label) } else { format!("`{}:`", p.label) })
            .collect();
        if !missing.is_empty() {
            let list = join_and(&missing);
            self.error(span, format!("{what} is missing {list}"))
                .help(if missing.len() == 1 { "add it to the call" } else { "add them to the call" });
        }
        let refs = assigned
            .iter()
            .enumerate()
            .map(|(j, a)| match a {
                Some(v) => Some(match args.iter().position(|arg| std::ptr::eq(&arg.value, *v)) {
                    Some(i) => ArgRef::Arg(i),
                    // (The completion block comes after the other arguments.)
                    None if matches!(v.kind, ExprKind::Continuation) => ArgRef::Arg(args.len()),
                    None => ArgRef::Trailing,
                }),
                // Values given one by one; none is an empty list.
                None if Some(j) == var_slot => {
                    let (from, count) = var_args.unwrap_or((args.len(), 0));
                    Some(ArgRef::Many(from, count))
                }
                None => None,
            })
            .collect();
        if let Some(frame) = self.frames.last_mut() {
            frame.args = refs;
        }
        for (j, (p, a)) in params.iter().zip(assigned).enumerate() {
            if let Some(v) = a {
                self.arg_value(what, p, v);
            } else if let (true, Some((from, count))) = (Some(j) == var_slot, var_args) {
                let item = ParamSig { ty: p.item_ty().clone(), variadic: false, ..p.clone() };
                for arg in &args[from..from + count] {
                    self.arg_value(what, &item, &arg.value);
                }
            }
        }
    }

    /// `xs...` given with other values for the same parameter.
    fn spread_alone(&mut self, p: &ParamSig, span: Span) {
        self.error(span, format!("a list passed with `...` must be the only value for `{}`", p.label))
            .help("join the lists first, like `(xs + [a])...`, or pass the values one by one");
    }

    fn arg_value(&mut self, what: &str, p: &ParamSig, v: &Expr) {
        if let ExprKind::Spread(list) = &v.kind {
            if !p.variadic {
                let whose = if p.unlabeled { "this".to_string() } else { format!("`{}:`", p.label) };
                self.error(v.span, format!("{what} takes {whose} as one value, not any number of them"))
                    .help("remove `...`, to pass the list itself");
                let t = self.expr(list, None);
                self.types.insert(v.id, t);
                return;
            }
            let t = self.expect(list, &p.ty);
            self.types.insert(v.id, t);
            return;
        }
        if p.ty == Ty::View {
            self.content_closure(v);
            return;
        }
        // Content built for each number (`LazyVStack`'s rows): `{ i in … }`.
        if let (Ty::Fn(ps, _), true) = (&p.ty, p.rows) {
            {
                let pt = ps[0].clone();
                match &v.kind {
                    ExprKind::Closure { params, body } if params.len() == 1 => self.with_scope(|c| {
                        c.declare(&params[0], pt, Kind::Let);
                        // (Rows lay out views, wherever the view with them is.)
                        let outer = std::mem::replace(&mut c.content, Content::Layout);
                        c.content_block(body, false);
                        c.content = outer;
                    }),
                    ExprKind::Closure { .. } => {
                        self.error(v.span, "this block gets each row's number; name it at the start, like `{ i in … }`");
                    }
                    _ => {
                        self.expr(v, None);
                        self.error(v.span, "write the rows as a block, like `{ i in Text(\"Row {i}\") }`");
                    }
                }
                self.types.insert(v.id, p.ty.clone());
                return;
            }
        }
        if p.tag_fn {
            let t = self.tag_ty.clone().unwrap_or(Ty::Error);
            self.expect(v, &Ty::func(vec![t], Ty::Void));
            return;
        }
        let t = if p.ty == Ty::Any {
            self.expr(v, None)
        } else if p.bind {
            let t = self.expr(v, Some(&p.ty));
            if t != p.ty && !t.has_error() && !p.ty.has_error() {
                self.mismatch(v.span, &p.ty, &t);
            }
            t
        } else {
            self.expect(v, &p.ty)
        };
        if p.bind && !t.has_error() {
            match self.place(v) {
                Ok(()) => {
                    self.note_write(v);
                    self.bind_args.insert(v.id);
                }
                Err(PlaceErr::Byte) => {
                    self.error(v.span, format!("{what}'s `{}:` changes its value, so it can't be given a byte of a `Data`", p.label))
                        .help("copy the byte into a `var`, pass that, and set it back with `data[i] = byte`");
                }
                Err(PlaceErr::NotPlace) => {
                    self.error(v.span, format!("{what}'s `{}:` needs something it can change", p.label))
                        .label("this is a value, not a variable")
                        .help("pass a `state` or `var`, or a field of one");
                }
                Err(PlaceErr::Const { what: name, decl, help }) => {
                    self.error(v.span, format!("{what}'s `{}:` changes its value, so it can't be given {name}", p.label))
                        .note_at(decl, "declared here")
                        .help(help);
                }
            }
        }
        if p.sets_tag {
            self.tag_ty = Some(t);
        }
    }
}

// ===== helpers =====

/// The list in `xs...` (checked on its own after a mistake), or `e`.
fn spread_list(e: &Expr) -> &Expr {
    match &e.kind {
        ExprKind::Spread(list) => list,
        _ => e,
    }
}

// ===== generics =====

impl Checker<'_> {
    /// Gives each generic declaration its type parameters, and makes the copy
    /// in which they stay parameters: the declaration checked on its own.
    fn check_templates(&mut self) {
        for t in 0..self.templates.len() {
            let item = self.templates[t].item.clone();
            let generics = match &*item {
                Item::Fn(f) => &f.generics,
                Item::Struct(d) => &d.generics,
                Item::Enum(d) => &d.generics,
                _ => unreachable!(),
            };
            let mut params = Vec::new();
            for g in generics {
                if params.iter().any(|&k: &usize| self.type_params[k].name == g.name.name) {
                    self.error(g.name.span, format!("type parameter `{}` is listed twice", g.name.name));
                }
                if let Some(c) = &g.constraint {
                    self.note_global(c.span, &c.name);
                }
                let constraint = g.constraint.as_ref().and_then(|c| match self.globals.get(&c.name) {
                    Some(Global::Iface(i)) => Some(*i),
                    _ => {
                        self.error(c.span, format!("`{}` isn't an interface", c.name))
                            .help("a type parameter can be limited to types that conform to an interface: `<T: Shape>`");
                        None
                    }
                });
                params.push(self.type_params.len());
                self.type_params.push(TypeParam { name: g.name.name.clone(), constraint });
            }
            self.templates[t].params = params;
        }
        // (Every template's parameters are known before any is checked, as
        // one may use another: `fn swap<A, B>(p: (A, B))`.)
        for t in 0..self.templates.len() {
            let item = self.templates[t].item.clone();
            let args = self.templates[t].params.iter().copied().map(Ty::Generic).collect();
            self.specialize(t, args, item.name().span);
        }
    }

    fn template_name(&self, t: usize) -> String {
        self.templates[t].item.name().name.clone()
    }

    /// A type's name, unique even for type parameters (for naming copies).
    fn type_key(&self, t: &Ty) -> String {
        match t {
            Ty::Generic(k) => format!("${k}"),
            Ty::List(e) => format!("[{}]", self.type_key(e)),
            Ty::Dict(k, v) => format!("[{}: {}]", self.type_key(k), self.type_key(v)),
            Ty::Set(e) => format!("Set<{}>", self.type_key(e)),
            Ty::Shared(e) => format!("Shared<{}>", self.type_key(e)),
            Ty::Opt(e) => format!("{}?", self.type_key(e)),
            Ty::Fn(ps, r) => format!(
                "fn({}) -> {}",
                ps.iter().map(|p| self.type_key(p)).collect::<Vec<_>>().join(", "),
                self.type_key(r)
            ),
            t => self.show(t),
        }
    }

    /// A type written out, to put in place of a type parameter in a copy.
    fn type_expr_of(&self, t: &Ty, span: Span) -> TypeExpr {
        let named = |name: String| TypeExpr::Named(Ident { name, span });
        match t {
            Ty::List(e) => TypeExpr::List(Box::new(self.type_expr_of(e, span)), span),
            Ty::Dict(k, v) => TypeExpr::Dict(Box::new(self.type_expr_of(k, span)), Box::new(self.type_expr_of(v, span)), span),
            Ty::Opt(e) => TypeExpr::Optional(Box::new(self.type_expr_of(e, span)), span),
            Ty::Set(e) => TypeExpr::Generic(Ident { name: "Set".into(), span }, vec![self.type_expr_of(e, span)], span),
            Ty::GpuBuffer(e) => TypeExpr::Generic(Ident { name: "GPUBuffer".into(), span }, vec![self.type_expr_of(e, span)], span),
            Ty::Shared(e) => TypeExpr::Generic(Ident { name: "Shared".into(), span }, vec![self.type_expr_of(e, span)], span),
            Ty::Fn(ps, r) => TypeExpr::Fn(
                ps.iter().map(|p| self.type_expr_of(p, span)).collect(),
                (**r != Ty::Void).then(|| Box::new(self.type_expr_of(r, span))),
                span,
            ),
            Ty::Generic(k) => named(format!("${k}")),
            Ty::Error | Ty::Any | Ty::Void => named("$error".into()),
            t => named(self.show(t)),
        }
    }

    fn contains_generic(t: &Ty) -> bool {
        match t {
            Ty::Generic(_) => true,
            Ty::List(e) | Ty::Opt(e) | Ty::Set(e) | Ty::Shared(e) => Self::contains_generic(e),
            Ty::Dict(k, v) => Self::contains_generic(k) || Self::contains_generic(v),
            Ty::Fn(ps, r) => ps.iter().any(Self::contains_generic) || Self::contains_generic(r),
            _ => false,
        }
    }

    /// The copy of template `t` for type arguments `args` (made, and its
    /// signature checked, the first time): its name, which is a global.
    fn specialize(&mut self, t: usize, args: Vec<Ty>, span: Span) -> Option<String> {
        let tname = self.template_name(t);
        let params = self.templates[t].params.clone();
        if args.len() != params.len() {
            let want = params.len();
            let list: Vec<String> = params.iter().map(|&k| self.type_params[k].name.clone()).collect();
            self.error(span, format!("`{tname}` takes {want} type argument{}, like `{tname}<{}>`", if want == 1 { "" } else { "s" }, list.join(", ")));
            return None;
        }
        if args.iter().any(Ty::is_error) {
            return None;
        }
        for (&k, a) in params.iter().zip(&args) {
            let Some(c) = self.type_params[k].constraint else { continue };
            let ok = match a {
                Ty::Generic(j) => self.type_params[*j].constraint == Some(c),
                a => *a == Ty::Iface(c) || fits_with(a, &Ty::Iface(c), &self.conforms),
            };
            if !ok {
                let (pname, iname, what) = (self.type_params[k].name.clone(), self.ifaces[c].name.clone(), self.show(a));
                let help = if matches!(a, Ty::Struct(_) | Ty::Enum(_)) && !what.contains('<') {
                    format!("make `{what}` conform: `struct {what}: {iname} {{ … }}` (or `enum`)")
                } else {
                    format!("only structs and enums that conform to `{iname}` can be used here")
                };
                self.error(span, format!("`{tname}` needs a `{iname}` for `{pname}`, but `{what}` isn't one")).help(help);
                return None;
            }
        }
        let keys: Vec<String> = args.iter().map(|a| self.type_key(a)).collect();
        let key = format!("{tname}<{}>", keys.join(", "));
        if let Some(name) = self.specialized.get(&key) {
            return Some(name.clone());
        }
        if keys.iter().map(|k| k.matches('<').count()).max().unwrap_or(0) > 6 {
            self.error(span, format!("`{tname}` is nested too deeply here"))
                .help("a generic type that contains itself with other type arguments never ends");
            return None;
        }
        let concrete = !args.iter().any(Self::contains_generic);
        let name = if is_tuple_name(&tname) {
            // A tuple's copy is named like its type: `(Int, String)`.
            let parts: Vec<String> = args.iter().map(|a| if concrete { self.show(a) } else { self.type_key(a) }).collect();
            format!("({})", parts.join(", "))
        } else if concrete {
            format!("{tname}<{}>", args.iter().map(|a| self.show(a)).collect::<Vec<_>>().join(", "))
        } else {
            key.clone()
        };
        self.specialized.insert(key, name.clone());
        self.instance_of.insert(name.clone(), (t, args.clone()));
        let subst: HashMap<String, TypeExpr> = params
            .iter()
            .zip(&args)
            .map(|(&k, a)| (self.type_params[k].name.clone(), self.type_expr_of(a, span)))
            .collect();
        let template = self.templates[t].item.clone();
        let copy = (self.instance_of.len() as u32).min(0xFFFF);
        let item = Rc::new(crate::generics::specialize(&template, &name, &subst, &mut self.next_id, copy));
        let items = std::slice::from_ref(&*item);
        let saved = std::mem::replace(&mut self.template_copy, !concrete);
        let ids = self.collect(items, false);
        self.signatures(items, &ids);
        self.template_copy = saved;
        self.pending.push_back(Pending { item: item.clone(), id: ids[0], template: t, concrete, name: name.clone(), used_at: span });
        if concrete {
            self.instances.push(item);
        }
        Some(name)
    }

    /// Checks the bodies of the copies made so far (copies they need are
    /// made and checked too). A declaration checked on its own comes before
    /// its copies; if it had errors, they aren't repeated for each copy.
    fn check_pending(&mut self) {
        while let Some(p) = self.pending.pop_front() {
            if p.concrete && self.templates[p.template].had_errors {
                continue;
            }
            let before = self.diags.list.len();
            self.bodies(std::slice::from_ref(&*p.item), &[p.id]);
            let new = self.diags.list.len() - before;
            if !p.concrete {
                if new > 0 {
                    self.templates[p.template].had_errors = true;
                }
            } else {
                for d in &mut self.diags.list[before..] {
                    d.message += &format!(" (in `{}`)", p.name);
                    d.note_at(p.used_at, format!("`{}` is needed here", p.name));
                }
            }
        }
    }

    /// Binds type parameters in `pattern` (of template `params`) by matching
    /// it against an actual type.
    fn unify(&self, pattern: &Ty, actual: &Ty, params: &[usize], binds: &mut HashMap<usize, Ty>) {
        match (pattern, actual) {
            (_, Ty::Error | Ty::Any) => {}
            (Ty::Generic(k), a) if params.contains(k) => {
                binds.entry(*k).or_insert_with(|| a.clone());
            }
            (Ty::List(p), Ty::List(a)) | (Ty::Opt(p), Ty::Opt(a)) | (Ty::Set(p), Ty::Set(a)) | (Ty::Shared(p), Ty::Shared(a)) => {
                self.unify(p, a, params, binds)
            }
            (Ty::Opt(p), a) => self.unify(p, a, params, binds),
            (Ty::Dict(pk, pv), Ty::Dict(ak, av)) => {
                self.unify(pk, ak, params, binds);
                self.unify(pv, av, params, binds);
            }
            (Ty::Fn(pp, pr), Ty::Fn(ap, ar)) => {
                for (p, a) in pp.iter().zip(ap) {
                    self.unify(p, a, params, binds);
                }
                self.unify(pr, ar, params, binds);
            }
            (Ty::Struct(_) | Ty::Enum(_), Ty::Struct(_) | Ty::Enum(_)) => {
                let (pn, an) = (self.show(pattern), self.show(actual));
                if let (Some((pt, pa)), Some((at, aa))) = (self.instance_of.get(&pn), self.instance_of.get(&an))
                    && pt == at
                {
                    let (pa, aa) = (pa.clone(), aa.clone());
                    for (p, a) in pa.iter().zip(&aa) {
                        self.unify(p, a, params, binds);
                    }
                }
            }
            _ => {}
        }
    }

    /// `t` with the bound type parameters replaced; None if one isn't bound.
    fn subst(&mut self, t: &Ty, binds: &HashMap<usize, Ty>, span: Span) -> Option<Ty> {
        Some(match t {
            Ty::Generic(k) => binds.get(k)?.clone(),
            Ty::List(e) => Ty::list(self.subst(e, binds, span)?),
            Ty::Set(e) => Ty::set(self.subst(e, binds, span)?),
            Ty::Shared(e) => Ty::Shared(Box::new(self.subst(e, binds, span)?)),
            Ty::Opt(e) => Ty::opt(self.subst(e, binds, span)?),
            Ty::Dict(k, v) => Ty::Dict(Box::new(self.subst(k, binds, span)?), Box::new(self.subst(v, binds, span)?)),
            Ty::Fn(ps, r) => {
                let ps = ps.iter().map(|p| self.subst(p, binds, span)).collect::<Option<Vec<_>>>()?;
                Ty::Fn(ps, Box::new(self.subst(r, binds, span)?))
            }
            Ty::Struct(_) | Ty::Enum(_) if Self::generic_instance(self, t) => {
                let (tpl, args) = self.instance_of[&self.show(t)].clone();
                let args = args.iter().map(|a| self.subst(a, binds, span)).collect::<Option<Vec<_>>>()?;
                let name = self.specialize(tpl, args, span)?;
                match self.globals.get(&name)? {
                    Global::Struct(i) => Ty::Struct(*i),
                    Global::Enum(i) => Ty::Enum(*i),
                    _ => return None,
                }
            }
            t => t.clone(),
        })
    }

    /// Is `t` a copy of a generic type whose arguments still have parameters?
    fn generic_instance(&self, t: &Ty) -> bool {
        self.instance_of.get(&self.show(t)).is_some_and(|(_, args)| args.iter().any(Self::contains_generic))
    }

    /// What to expect for an argument of type `pattern`: fully known types,
    /// or a function whose result isn't known yet (its body tells).
    fn expect_for(&mut self, pattern: &Ty, binds: &HashMap<usize, Ty>, span: Span) -> Option<Ty> {
        if let Some(t) = self.subst(pattern, binds, span) {
            return Some(t);
        }
        if let Ty::Fn(ps, _) = pattern {
            let ps = ps.iter().map(|p| self.subst(p, binds, span)).collect::<Option<Vec<_>>>()?;
            return Some(Ty::Fn(ps, Box::new(Ty::Any)));
        }
        None
    }

    /// Works out the type arguments of a call to template `t`, whose
    /// parameters are `params` and result `ret`, from the arguments and the
    /// expected type. Reports an error if one can't be told.
    #[allow(clippy::too_many_arguments)]
    fn infer(
        &mut self,
        t: usize,
        params: &[ParamSig],
        ret: Option<&Ty>,
        args: &[Arg],
        trailing: Option<&Expr>,
        expected: Option<&Ty>,
        span: Span,
    ) -> Option<Vec<Ty>> {
        let tparams = self.templates[t].params.clone();
        let mut binds: HashMap<usize, Ty> = HashMap::new();
        if let (Some(r), Some(e)) = (ret, expected) {
            self.unify(r, e, &tparams, &mut binds);
        }
        // The type each argument is (the parameter's, or a variadic one's
        // item type for a value given on its own).
        let mut pairs: Vec<(Ty, &Expr)> = Vec::new();
        let mut positional = params.iter().enumerate().filter(|(_, p)| p.unlabeled).map(|(i, _)| i);
        // In the values of a variadic parameter, which go on until a label.
        let mut collecting: Option<usize> = None;
        for a in args {
            let i = match &a.label {
                None if collecting.is_some() => collecting,
                Some(l) => params.iter().position(|p| !p.unlabeled && p.label == l.name),
                None => positional.next(),
            };
            collecting = i.filter(|&i| params[i].variadic);
            if let Some(i) = i {
                let p = &params[i];
                match &a.value.kind {
                    ExprKind::Spread(list) => pairs.push((p.ty.clone(), list)),
                    _ => pairs.push((p.item_ty().clone(), &a.value)),
                }
            }
        }
        if let (Some(tr), Some(last)) = (trailing, params.len().checked_sub(1)) {
            pairs.push((params[last].ty.clone(), tr));
        }
        // Try the arguments quietly (they're checked for real once the types
        // are known); blocks last, when their parameters' types are known.
        let mark = self.diags.list.len();
        for closures in [false, true] {
            for (pt, e) in &pairs {
                if matches!(e.kind, ExprKind::Closure { .. }) != closures {
                    continue;
                }
                let exp = self.expect_for(pt, &binds, span);
                let found = self.expr(e, exp.as_ref());
                self.unify(pt, &found, &tparams, &mut binds);
            }
        }
        self.diags.list.truncate(mark);
        let mut out = Vec::new();
        for &k in &tparams {
            match binds.get(&k) {
                Some(t) => out.push(t.clone()),
                None if is_tuple_name(&self.template_name(t)) => {
                    self.error(span, "can't tell the types of this tuple's items")
                        .help("give it a type, like `let pair: (Int, String?) = (1, nil)`");
                    return None;
                }
                None => {
                    let (tname, pname) = (self.template_name(t), self.type_params[k].name.clone());
                    let help = match &*self.templates[t].item {
                        Item::Fn(_) => format!("give the result a type, like `let x: Int = {tname}(…)`, or pass values that show what `{pname}` is"),
                        _ => format!("write the type, like `{tname}<Int>(…)`, or give the variable a type: `var x: {tname}<Int> = {tname}(…)`"),
                    };
                    self.error(span, format!("can't tell what `{pname}` is in this use of `{tname}`")).help(help);
                    return None;
                }
            }
        }
        Some(out)
    }

    /// The signature of the copy of template `t` that the checker checks on
    /// its own (in terms of its type parameters).
    fn template_sig(&self, t: usize) -> (Vec<ParamSig>, Option<Ty>) {
        let args: Vec<Ty> = self.templates[t].params.iter().map(|&k| Ty::Generic(k)).collect();
        let keys: Vec<String> = args.iter().map(|a| self.type_key(a)).collect();
        let key = format!("{}<{}>", self.template_name(t), keys.join(", "));
        let Some(name) = self.specialized.get(&key) else { return (Vec::new(), None) };
        match self.globals.get(name) {
            Some(Global::Fn(i)) => (self.fns[*i].params.clone(), Some(self.fns[*i].ret.clone())),
            Some(Global::Struct(i)) => {
                let params = self.structs[*i]
                    .fields
                    .iter()
                    .map(|f| ParamSig { has_default: f.has_default, ..ParamSig::new(&f.name, f.ty.clone()) })
                    .collect();
                (params, Some(Ty::Struct(*i)))
            }
            Some(Global::Enum(i)) => (Vec::new(), Some(Ty::Enum(*i))),
            _ => (Vec::new(), None),
        }
    }

    /// The case `case` of generic enum template `t`, its fields in terms of
    /// the type parameters.
    fn template_case(&self, t: usize, case: &str) -> Option<(Vec<ParamSig>, Ty)> {
        let (_, ret) = self.template_sig(t);
        let Some(Ty::Enum(id)) = ret else { return None };
        let c = self.enums[id].case(case)?;
        Some((c.fields.clone(), Ty::Enum(id)))
    }

    /// The prelude's `Error` struct, if the program uses it.
    fn prelude_error(&self) -> Option<usize> {
        match self.globals.get("Error") {
            Some(Global::Struct(id)) if self.structs[*id].span.file == crate::source::PRELUDE_FILE => Some(*id),
            _ => None,
        }
    }

    /// The prelude's `Result` template, if the program uses it.
    fn prelude_result(&self) -> Option<usize> {
        match self.globals.get("Result") {
            Some(Global::GenericEnum(t)) if self.templates[*t].item.name().span.file == crate::source::PRELUDE_FILE => Some(*t),
            _ => None,
        }
    }

    /// Is `t` a `Result<…>` (of the prelude)? Its value type if so.
    fn result_value(&self, t: &Ty) -> Option<Ty> {
        let tpl = self.prelude_result()?;
        let (t2, args) = self.instance_of.get(&self.show(t))?;
        (*t2 == tpl).then(|| args[0].clone())
    }

    /// `try x`: `x` is a `Result<T>` (giving a `T`) or an `Error?` (giving
    /// nothing); a failure is returned from the enclosing function, which
    /// must return a `Result` or `Error?` (or is `fn main`, which exits).
    fn try_expr(&mut self, e: &Expr, inner: &Expr, expected: Option<&Ty>) -> Ty {
        let (Some(tpl), Some(err_id)) = (self.prelude_result(), self.prelude_error()) else {
            self.expr(inner, None);
            self.error(e.span, "`try` works with the built-in `Result` and `Error`, but this program declares its own")
                .help("rename your own `Result` or `Error` to use `try`");
            return Ty::Error;
        };
        let err_opt = Ty::opt(Ty::Struct(err_id));
        // `let n: Int = try parseInt(s)`: the call is expected to give a `Result<Int>`.
        let want = match expected {
            Some(t) if !t.has_error() && *t != Ty::Void && *t != Ty::Any => {
                self.specialize(tpl, vec![t.clone()], inner.span).and_then(|n| match self.globals.get(&n) {
                    Some(Global::Enum(i)) => Some(Ty::Enum(*i)),
                    _ => None,
                })
            }
            _ => None,
        };
        let it = self.expr(inner, want.as_ref());
        let result = if it.has_error() {
            Ty::Error
        } else if let Some(v) = self.result_value(&it) {
            v
        } else if it == err_opt {
            Ty::Void
        } else {
            let what = self.a(&it);
            self.error(inner.span, format!("`try` works on a `Result` or an `Error?`, and this is {what}"))
                .help("for an optional, use `if let` or `??` instead");
            return Ty::Error;
        };
        let target = match self.returns.last() {
            _ if self.in_main && self.returns.len() == 1 => Some(TryTarget::Exit),
            Some(r) if self.result_value(r).is_some() => Some(TryTarget::Result(r.clone())),
            Some(r) if *r == err_opt => Some(TryTarget::ErrorOpt(r.clone())),
            Some(r) if r.has_error() => None,
            _ => {
                self.error(e.span, "`try` passes a failure on, but this function doesn't return a `Result`")
                    .help("make it return one, like `-> Result<Int>`, or handle the failure here with `match`, `valueOr(…)` or `if let x = r.value()`");
                None
            }
        };
        if let Some(target) = target {
            self.tries.insert(e.id, target);
        }
        result
    }

    /// Checks the arguments of a call that failed before they were matched
    /// to parameters, so errors inside them are still found.
    fn args_unchecked(&mut self, args: &[Arg], trailing: Option<&Expr>) {
        let mark = self.diags.list.len();
        for a in args.iter().map(|a| &a.value).chain(trailing) {
            self.expr(a, None);
        }
        // Only name errors: types can't be known without the parameters.
        let keep: Vec<Diagnostic> =
            self.diags.list.drain(mark..).filter(|d| d.message.starts_with("cannot find")).collect();
        self.diags.list.extend(keep);
    }

    /// The tuple type of `items`: `(Int, String)`.
    fn tuple_ty(&mut self, items: Vec<Ty>, span: Span) -> Ty {
        if items.iter().any(Ty::has_error) {
            return Ty::Error;
        }
        let Some(Global::GenericStruct(t)) = self.globals.get(&tuple_name(items.len())).copied() else { return Ty::Error };
        match self.specialize(t, items, span).and_then(|name| self.globals.get(&name).copied()) {
            Some(Global::Struct(id)) => Ty::Struct(id),
            _ => Ty::Error,
        }
    }

    /// `zip(a, b)`: pairs of the items at the same positions of two lists,
    /// as long as the shorter one.
    fn zip(&mut self, args: &[Arg], trailing: Option<&Expr>, span: Span) -> Ty {
        let ([a, b], None) = (args, trailing) else {
            self.args_unchecked(args, trailing);
            self.error(span, "write it as `zip(firstList, secondList)`");
            return Ty::Error;
        };
        if a.label.is_some() || b.label.is_some() {
            self.error(span, "`zip` takes its two lists without labels: `zip(names, ages)`");
        }
        let mut elems = Vec::new();
        for x in [a, b] {
            match self.expr(&x.value, None) {
                Ty::List(e) => elems.push(*e),
                t if t.has_error() => elems.push(Ty::Error),
                t => {
                    let what = self.a(&t);
                    self.error(x.value.span, format!("`zip` pairs up two lists, and this is {what}"));
                    elems.push(Ty::Error);
                }
            }
        }
        if let Some(f) = self.frames.last_mut() {
            f.args = vec![Some(ArgRef::Arg(0)), Some(ArgRef::Arg(1))];
        }
        match self.tuple_ty(elems, span) {
            Ty::Error => Ty::Error,
            t => Ty::list(t),
        }
    }

    /// `Set<T>`, whose items must be able to be dictionary keys.
    fn set_type(&mut self, targs: &[TypeExpr], span: Span) -> Ty {
        let [item] = targs else {
            self.error(span, "`Set` takes one type, like `Set<Int>`");
            return Ty::Error;
        };
        let t = self.resolve(item);
        if !self.is_key(&t) {
            let what = self.a(&t);
            self.error(item.span(), format!("{what} can't be the items of a set"))
                .help("set items can be `Int`, `String`, `Bool`, an enum whose cases have no values, or a tuple or struct of those");
            return Ty::Error;
        }
        Ty::set(t)
    }

    /// `Shared<T>`: `T` is data that every thread may hold (see `thread_data`).
    fn shared_type(&mut self, targs: &[TypeExpr], span: Span) -> Ty {
        let [item] = targs else {
            self.error(span, "`Shared` takes one type, like `Shared<Int>`");
            return Ty::Error;
        };
        let t = self.resolve(item);
        if let Err(why) = self.thread_data(&t) {
            let what = self.a(&t);
            self.error(item.span(), format!("a `Shared` value can't hold {what}")).help(why);
            return Ty::Error;
        }
        Ty::Shared(Box::new(t))
    }

    /// `Shared(value)`, or `Shared<T>(value)`.
    fn shared_init(&mut self, elem: Option<Ty>, args: &[Arg], trailing: Option<&Expr>, span: Span, expected: Option<&Ty>) -> Ty {
        self.set_callee(Callee::BuiltinFn("Shared".into()));
        let elem = elem.or_else(|| match expected.map(strip_opt) {
            Some(Ty::Shared(t)) => Some((**t).clone()),
            _ => None,
        });
        let [a] = args else {
            self.args_unchecked(args, trailing);
            self.error(span, "write it with the value it starts with: `Shared(0)`, `Shared<[String]>([])`");
            return Ty::Error;
        };
        if trailing.is_some() || a.label.is_some() {
            self.args_unchecked(args, trailing);
            self.error(span, "write it with the value it starts with, without a label: `Shared(0)`");
            return Ty::Error;
        }
        let t = match &elem {
            Some(t) => self.expect(&a.value, t),
            None => self.expr(&a.value, None),
        };
        if let Some(f) = self.frames.last_mut() {
            f.args = vec![Some(ArgRef::Arg(0))];
        }
        let t = elem.unwrap_or(t);
        if t.has_error() {
            return Ty::Error;
        }
        if let Err(why) = self.thread_data(&t) {
            let what = self.a(&t);
            self.error(a.value.span, format!("a `Shared` value can't hold {what}")).help(why);
            return Ty::Error;
        }
        Ty::Shared(Box::new(t))
    }

    /// Whether every thread may hold a value of type `t`: data (numbers,
    /// text, lists, dictionaries, structs, enums, `Shared` values), not
    /// functions, views or interface values, whose insides can't be
    /// marked for other threads.
    fn thread_data(&self, t: &Ty) -> Result<(), String> {
        fn walk(c: &Checker<'_>, t: &Ty, seen: &mut Vec<Ty>) -> Result<(), String> {
            if seen.contains(t) {
                return Ok(());
            }
            match t {
                Ty::Fn(..) => Err("it can hold data, not functions".into()),
                Ty::View => Err("it can hold data, not views".into()),
                Ty::Iface(_) => Err("it can hold data, not interface values: use the struct or an enum".into()),
                Ty::GpuBuffer(_) => Err("a GPU buffer belongs to the thread that made it".into()),
                Ty::List(e) | Ty::Set(e) | Ty::Opt(e) => walk(c, e, seen),
                Ty::Dict(k, v) => walk(c, k, seen).and_then(|_| walk(c, v, seen)),
                Ty::Struct(id) => {
                    seen.push(t.clone());
                    for f in &c.structs[*id].fields {
                        walk(c, &f.ty, seen).map_err(|e| format!("field `{}`: {e}", f.name))?;
                    }
                    Ok(())
                }
                Ty::Enum(id) => {
                    seen.push(t.clone());
                    for case in &c.enums[*id].cases {
                        for f in &case.fields {
                            walk(c, &f.ty, seen).map_err(|e| format!("case `{}`: {e}", case.name))?;
                        }
                    }
                    Ok(())
                }
                _ => Ok(()),
            }
        }
        walk(self, t, &mut Vec::new())
    }

    /// Whether a value of type `t` can go to another thread (what `work:`
    /// and `start:` blocks use): data that can be saved (it goes as a copy),
    /// or data that every thread may hold, functions included (a function
    /// must use no values from where it was made: checked when it goes).
    fn sendable(&self, t: &Ty) -> Result<(), String> {
        let saved = self.saveable(t);
        if saved.is_ok() {
            return saved;
        }
        fn walk(c: &Checker<'_>, t: &Ty, seen: &mut Vec<Ty>) -> bool {
            if seen.contains(t) {
                return true;
            }
            match t {
                Ty::View | Ty::Iface(_) | Ty::GpuBuffer(_) => false,
                Ty::Fn(ps, r) => ps.iter().all(|p| walk(c, p, seen)) && walk(c, r, seen),
                Ty::List(e) | Ty::Set(e) | Ty::Opt(e) => walk(c, e, seen),
                Ty::Dict(k, v) => walk(c, k, seen) && walk(c, v, seen),
                Ty::Struct(id) => {
                    seen.push(t.clone());
                    c.structs[*id].fields.iter().all(|f| walk(c, &f.ty, seen))
                }
                Ty::Enum(id) => {
                    seen.push(t.clone());
                    c.enums[*id].cases.iter().all(|k| k.fields.iter().all(|f| walk(c, &f.ty, seen)))
                }
                _ => true,
            }
        }
        if walk(self, t, &mut Vec::new()) { Ok(()) } else { saved }
    }

    /// `GPUBuffer<T>`: `T` is `Float32` or `Int` (32-bit on the GPU).
    fn gpu_buffer_type(&mut self, targs: &[TypeExpr], span: Span) -> Ty {
        let [item] = targs else {
            self.error(span, "`GPUBuffer` takes one type, like `GPUBuffer<Float32>`");
            return Ty::Error;
        };
        let t = self.resolve(item);
        if !matches!(t, Ty::Float32 | Ty::Int | Ty::Error) {
            let what = self.a(&t);
            self.error(item.span(), format!("a GPU buffer holds `Float32`s or `Int`s, not {what}"))
                .help("GPUs compute with 32-bit numbers: use `GPUBuffer<Float32>` (or `GPUBuffer<Int>`)");
            return Ty::Error;
        }
        Ty::GpuBuffer(Box::new(t))
    }

    /// `GPUBuffer<Float32>(count: n)` (zeros), or `GPUBuffer(from: list)`.
    fn gpu_buffer_init(&mut self, elem: Option<Ty>, args: &[Arg], trailing: Option<&Expr>, span: Span, expected: Option<&Ty>) -> Ty {
        self.set_callee(Callee::BuiltinFn("GPUBuffer".into()));
        let elem = elem.or_else(|| match expected.map(strip_opt) {
            Some(Ty::GpuBuffer(t)) => Some((**t).clone()),
            _ => None,
        });
        let label = args.first().and_then(|a| a.label.as_ref()).map(|l| l.name.as_str());
        match (args, label, trailing) {
            ([a], Some("count"), None) => {
                self.expect(&a.value, &Ty::Int);
                if let Some(f) = self.frames.last_mut() {
                    f.args = vec![Some(ArgRef::Arg(0))];
                }
                match elem {
                    Some(t) => Ty::GpuBuffer(Box::new(t)),
                    None => {
                        self.error(span, "can't tell what numbers this buffer holds")
                            .help("write the type, like `GPUBuffer<Float32>(count: n)`");
                        Ty::Error
                    }
                }
            }
            ([a], Some("from"), None) => {
                let lt = match &elem {
                    Some(t) => self.expect(&a.value, &Ty::list(t.clone())),
                    None => self.expr(&a.value, None),
                };
                if let Some(f) = self.frames.last_mut() {
                    f.args = vec![Some(ArgRef::Arg(0))];
                }
                match lt {
                    Ty::List(t) if matches!(*t, Ty::Float32 | Ty::Int) => Ty::GpuBuffer(t),
                    Ty::List(t) if *t == Ty::Float => {
                        self.error(a.value.span, "a GPU buffer holds `Float32`s, and this is a list of `Float`s")
                            .help("convert them first: `xs.map { x in Float32(x) }`");
                        Ty::Error
                    }
                    t if t.has_error() => Ty::Error,
                    t => {
                        let what = self.a(&t);
                        self.error(a.value.span, format!("a GPU buffer is made from a list of `Float32`s or `Int`s, not {what}"));
                        Ty::Error
                    }
                }
            }
            _ => {
                self.args_unchecked(args, trailing);
                self.error(span, "make a GPU buffer with `GPUBuffer<Float32>(count: n)` or `GPUBuffer(from: list)`");
                Ty::Error
            }
        }
    }

    /// `Set(list)`, `Set<Int>()`, or `Set()` where the type is known.
    fn set_init(&mut self, elem: Option<Ty>, args: &[Arg], trailing: Option<&Expr>, span: Span, expected: Option<&Ty>) -> Ty {
        self.set_callee(Callee::BuiltinFn("Set".into()));
        let elem = elem.or_else(|| match expected.map(strip_opt) {
            Some(Ty::Set(t)) => Some((**t).clone()),
            _ => None,
        });
        match (args, trailing) {
            ([], None) => match elem {
                Some(t) => Ty::set(t),
                None => {
                    self.error(span, "can't tell what type this empty set is")
                        .help("write the type of its items, like `Set<String>()`");
                    Ty::Error
                }
            },
            ([a], None) if a.label.is_none() => {
                let lt = match &elem {
                    Some(t) => self.expect(&a.value, &Ty::list(t.clone())),
                    None => self.expr(&a.value, None),
                };
                if let Some(f) = self.frames.last_mut() {
                    f.args = vec![Some(ArgRef::Arg(0))];
                }
                match lt {
                    Ty::List(t) if self.is_key(&t) => Ty::set(*t),
                    Ty::List(t) => {
                        let what = self.a(&t);
                        self.error(a.value.span, format!("{what} can't be the items of a set"))
                            .help("set items can be `Int`, `String`, `Bool`, an enum whose cases have no values, or a tuple or struct of those");
                        Ty::Error
                    }
                    t if t.has_error() => Ty::Error,
                    t => {
                        let what = self.a(&t);
                        self.error(a.value.span, format!("a set is made from a list, and this is {what}"))
                            .help("write it like `Set([1, 2, 3])`, or `Set<Int>()` for an empty one");
                        Ty::Error
                    }
                }
            }
            _ => {
                self.args_unchecked(args, trailing);
                self.error(span, "make a set with `Set(list)`, or `Set<Int>()` for an empty one");
                Ty::Error
            }
        }
    }

    /// The type of a generic name with its type arguments written out:
    /// `Stack<Int>` (a struct or enum copy).
    fn generic_name_ty(&mut self, n: &str, targs: &[TypeExpr], span: Span) -> Ty {
        if n == "Set" {
            return self.set_type(targs, span);
        }
        if n == "GPUBuffer" {
            return self.gpu_buffer_type(targs, span);
        }
        if n == "Shared" {
            return self.shared_type(targs, span);
        }
        let args: Vec<Ty> = targs.iter().map(|a| self.resolve(a)).collect();
        // (`Stack<Int>`: the name is what it starts with.)
        self.note_global(Span { hi: span.lo + n.len() as u32, ..span }, n);
        let t = match self.globals.get(n).copied() {
            Some(Global::GenericStruct(t) | Global::GenericEnum(t)) => t,
            Some(Global::GenericFn(_)) => {
                self.error(span, format!("`{n}` works out its types from its arguments; call it without `<…>`"));
                return Ty::Error;
            }
            _ => {
                self.error(span, format!("`{n}` isn't generic, so it takes no `<…>`"));
                return Ty::Error;
            }
        };
        match self.specialize(t, args, span).and_then(|name| self.globals.get(&name).copied()) {
            Some(Global::Struct(i)) => Ty::Struct(i),
            Some(Global::Enum(i)) => Ty::Enum(i),
            _ => Ty::Error,
        }
    }
}

// ===== completion =====

impl Checker<'_> {
    fn suggest(&mut self, items: Vec<Suggestion>) {
        if self.completion.is_none() {
            self.completion = Some(items);
        }
    }

    /// `(label: Type, …) -> Result`. (An `async` function's as it's
    /// declared: what its completion block gets is its result.)
    fn sig_text(&self, params: &[ParamSig], ret: &Ty) -> String {
        let (params, ret) = match params.split_last() {
            Some((done, rest)) if done.label == DONE_PARAM => match &done.ty {
                Ty::Fn(ps, _) => (rest, ps.first().unwrap_or(&Ty::Void)),
                _ => (rest, ret),
            },
            _ => (params, ret),
        };
        let ps: Vec<String> = params
            .iter()
            .map(|p| {
                let t = if p.variadic { format!("{}...", self.show(p.item_ty())) } else { self.show(&p.ty) };
                let t = if p.bind { format!("bind {t}") } else { t };
                if p.unlabeled { t } else { format!("{}: {t}", p.label) }
            })
            .collect();
        let ret = if *ret == Ty::Void { String::new() } else { format!(" -> {}", self.show(ret)) };
        format!("({}){ret}", ps.join(", "))
    }

    fn item(label: &str, detail: String, kind: SuggestionKind) -> Suggestion {
        Suggestion { label: label.to_string(), detail, kind }
    }

    /// Everything a name here could be.
    fn complete_names(&mut self) {
        use SuggestionKind as K;
        let mut items: Vec<Suggestion> = Vec::new();
        let mut seen = HashSet::new();
        let locals: Vec<Local> = self.scopes.iter().rev().flat_map(|s| s.iter().rev()).cloned().collect();
        for l in locals {
            if l.name.starts_with("__") || !seen.insert(l.name.clone()) {
                continue;
            }
            let (detail, kind) = match &l.kind {
                Kind::Fn(sig, _) => (self.sig_text(&sig.params, &sig.ret), K::Function),
                Kind::Prop(_) => (self.show(&l.ty), K::Field),
                Kind::State => (format!("state {}", self.show(&l.ty)), K::Variable),
                Kind::Field => (format!("field {}", self.show(&l.ty)), K::Field),
                _ => (self.show(&l.ty), K::Variable),
            };
            items.push(Self::item(&l.name, detail, kind));
        }
        let mut globals: Vec<(String, Global)> = self.globals.iter().map(|(n, g)| (n.clone(), *g)).collect();
        globals.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, g) in globals {
            // Not tuple structs or specialized copies, which can't be written by name.
            // (Nor other modules' declarations, which are written `module.name`,
            // nor the standard library's own helpers, `__…`.)
            if name.starts_with('(') || name.starts_with("__") || name.contains(['<', '.']) || !seen.insert(name.clone()) {
                continue;
            }
            let (detail, kind) = match g {
                Global::Fn(i) => (self.sig_text(&self.fns[i].params, &self.fns[i].ret), K::Function),
                Global::Const(i) => (self.show(&self.fns[i].ret), K::Variable),
                Global::View(i) => (format!("view {}", self.sig_text(&self.views[i], &Ty::Void)), K::View),
                Global::Struct(_) => ("struct".to_string(), K::Type),
                Global::Enum(_) => ("enum".to_string(), K::Type),
                Global::Iface(_) => ("interface".to_string(), K::Type),
                Global::GenericFn(_) => ("generic function".to_string(), K::Function),
                Global::GenericStruct(_) => ("generic struct".to_string(), K::Type),
                Global::GenericEnum(_) => ("generic enum".to_string(), K::Type),
                Global::App => continue,
            };
            items.push(Self::item(&name, detail, kind));
        }
        for n in builtins::VIEW_NAMES {
            if seen.insert(n.to_string()) {
                let detail = self.builtins.view(n).map(|ps| format!("view {}", self.sig_text(&ps, &Ty::Void))).unwrap_or_default();
                items.push(Self::item(n, detail, K::View));
            }
        }
        for n in builtins::FUNCTION_NAMES.iter().filter(|n| !n.starts_with("__")) {
            if seen.insert(n.to_string()) {
                let detail = self.builtins.function(n).map(|s| self.sig_text(&s.params, &s.ret)).unwrap_or_default();
                items.push(Self::item(n, detail, K::Function));
            }
        }
        for n in PRIMITIVES {
            if seen.insert(n.to_string()) {
                items.push(Self::item(n, "type".to_string(), K::Type));
            }
        }
        items.push(Self::item("pi", "Float".to_string(), K::Variable));
        for k in KEYWORDS {
            items.push(Self::item(k, String::new(), K::Keyword));
        }
        self.suggest(items);
    }

    /// `object.` — the members of its type, or the cases of an enum.
    /// The public declarations of a module, after `geometry.`.
    fn complete_module(&mut self, module: &str) {
        use SuggestionKind as K;
        let prefix = format!("{module}.");
        let mut found: Vec<(String, Global)> = self
            .globals
            .iter()
            .filter(|(n, _)| n.starts_with(&prefix) && !n.contains('<'))
            .filter(|(n, _)| self.user_spans.get(*n).is_some_and(|s| self.public.contains(s)))
            .map(|(n, g)| (n.clone(), *g))
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        let items = found
            .into_iter()
            .map(|(n, g)| {
                let label = &n[prefix.len()..];
                let (detail, kind) = match g {
                    Global::Fn(i) => (self.sig_text(&self.fns[i].params, &self.fns[i].ret), K::Function),
                    Global::Const(i) => (self.show(&self.fns[i].ret), K::Variable),
                    Global::View(i) => (format!("view {}", self.sig_text(&self.views[i], &Ty::Void)), K::View),
                    Global::Struct(_) | Global::GenericStruct(_) => ("struct".to_string(), K::Type),
                    Global::Enum(_) | Global::GenericEnum(_) => ("enum".to_string(), K::Type),
                    Global::Iface(_) => ("interface".to_string(), K::Type),
                    Global::GenericFn(_) => ("generic function".to_string(), K::Function),
                    Global::App => (String::new(), K::Type),
                };
                Self::item(label, detail, kind)
            })
            .collect();
        self.suggest(items);
    }

    fn complete_member(&mut self, object: &Expr) {
        if let ExprKind::Name(tn) = &object.kind
            && self.lookup(tn).is_none()
            && let Some(Global::Enum(id)) = self.globals.get(tn).copied()
        {
            let items = self.cases(id);
            self.suggest(items);
            return;
        }
        let t = self.expr(object, None);
        let items = self.members(strip_opt(&t));
        self.suggest(items);
    }

    /// `.name` on its own: the cases of the expected enum.
    fn complete_dot(&mut self, expected: Option<&Ty>) {
        let items = match expected.map(strip_opt) {
            Some(Ty::Enum(id)) => self.cases(*id),
            Some(Ty::Float) => vec![Self::item("infinity", "Float".to_string(), SuggestionKind::Case)],
            // After a view on the line before (`Text("a")` then `.padding`),
            // the parser already made this a member; otherwise modifiers
            // are the likeliest.
            _ => self.members(&Ty::View),
        };
        self.suggest(items);
    }

    fn cases(&self, id: usize) -> Vec<Suggestion> {
        self.enums[id]
            .cases
            .iter()
            .map(|c| {
                let detail = if c.fields.is_empty() {
                    self.enums[id].name.clone()
                } else {
                    format!("{}{}", self.enums[id].name, self.sig_text(&c.fields, &Ty::Void))
                };
                Self::item(&c.name, detail, SuggestionKind::Case)
            })
            .collect()
    }

    fn members(&self, t: &Ty) -> Vec<Suggestion> {
        use SuggestionKind as K;
        let methods = |c: &Self, ms: &[MethodDef]| -> Vec<Suggestion> {
            ms.iter()
                .map(|m| match m.prop {
                    true => Self::item(&m.name, c.show(&m.sig.ret), K::Field),
                    false => Self::item(&m.name, c.sig_text(&m.sig.params, &m.sig.ret), K::Method),
                })
                .collect()
        };
        match t {
            Ty::Struct(id) => {
                let def = &self.structs[*id];
                let mut items: Vec<Suggestion> =
                    def.fields.iter().map(|f| Self::item(&f.name, self.show(&f.ty), K::Field)).collect();
                items.extend(methods(self, &def.methods));
                items
            }
            Ty::Enum(id) => methods(self, &self.enums[*id].methods),
            Ty::Iface(id) => {
                let def = &self.ifaces[*id];
                let mut items: Vec<Suggestion> = def.props.iter().map(|(n, t)| Self::item(n, self.show(t), K::Field)).collect();
                items.extend(def.methods.iter().map(|(n, sig)| Self::item(n, self.sig_text(&sig.params, &sig.ret), K::Method)));
                items
            }
            Ty::View => builtins::member_names(t)
                .iter()
                .map(|n| {
                    let detail = self.builtins.modifier(n).map(|ps| self.sig_text(&ps, &Ty::Void)).unwrap_or_default();
                    Self::item(n, detail, K::Modifier)
                })
                .collect(),
            _ => builtins::member_names(t)
                .iter()
                .map(|n| match (builtins::property(t, n), builtins::method_of(t, n)) {
                    (Some(pt), _) => Self::item(n, self.show(&pt), K::Field),
                    (None, Some(m)) => Self::item(n, self.sig_text(&m.sig.params, &m.sig.ret), K::Method),
                    (None, None) => Self::item(n, String::new(), K::Method),
                })
                .collect(),
        }
    }
}

/// Can a call be awaited whose last parameter has this type? It must be a
/// block that gets the result (or nothing), and gives nothing back.
fn awaitable(t: &Ty) -> bool {
    matches!(t, Ty::Fn(ps, ret) if ps.len() <= 1 && **ret == Ty::Void)
}

/// Does `b` always leave early (its last statement is `return`, `break` or `continue`)?
fn diverges(b: &Block) -> bool {
    matches!(b.stmts.last(), Some(Stmt::Return { .. } | Stmt::Break(_) | Stmt::Continue(_)))
}

fn fn_type(sig: &FnSig) -> Ty {
    Ty::Fn(sig.params.iter().map(|p| p.ty.clone()).collect(), Box::new(sig.ret.clone()))
}

fn strip_opt(t: &Ty) -> &Ty {
    match t {
        Ty::Opt(inner) => inner,
        t => t,
    }
}

/// Can a value of type `found` be used where `expected` is wanted?
/// Does converting `a` to `b` turn structs or enums into an interface?
fn converts_to_iface(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::Struct(_) | Ty::Enum(_), Ty::Iface(_)) => true,
        (Ty::List(a), Ty::List(b)) | (Ty::Opt(a), Ty::Opt(b)) => converts_to_iface(a, b),
        _ => false,
    }
}

fn fits_with(found: &Ty, expected: &Ty, conforms: &[(Ty, usize, Span)]) -> bool {
    if found.has_error() || expected.has_error() || *expected == Ty::Any || found == expected {
        return true;
    }
    match (found, expected) {
        // `[Circle]` as `[Shape]`, `Circle?` as `Shape?`: converted item by item.
        (Ty::List(a), Ty::List(b)) | (Ty::Opt(a), Ty::Opt(b)) if converts_to_iface(a, b) => {
            fits_with(a, b, conforms)
        }
        (_, Ty::Opt(inner)) => fits_with(found, inner, conforms),
        (Ty::Fn(fp, fr), Ty::Fn(ep, er)) => {
            fp.len() == ep.len() && fp.iter().zip(ep).all(|(a, b)| a == b || a.has_error()) && fits_with(fr, er, conforms)
        }
        (Ty::Struct(_) | Ty::Enum(_), Ty::Iface(i)) => conforms.iter().any(|(t, j, _)| t == found && j == i),
        _ => false,
    }
}

/// How many arguments a math function takes.
fn math_arity(n: &str) -> usize {
    if matches!(n, "pow" | "atan2") { 2 } else { 1 }
}

fn equatable(t: &Ty) -> bool {
    match t {
        Ty::Fn(..) | Ty::View | Ty::Any | Ty::GpuBuffer(_) | Ty::Shared(_) => false,
        Ty::List(t) | Ty::Opt(t) | Ty::Set(t) => equatable(t),
        Ty::Dict(k, v) => equatable(k) && equatable(v),
        _ => true,
    }
}

fn is_nil(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::Nil)
}

/// Expressions whose type comes from context.
fn needs_context(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Nil | ExprKind::DotName(_) | ExprKind::Int(_) | ExprKind::Float(_) => true,
        ExprKind::List(items) => items.is_empty(),
        ExprKind::Dict(pairs) => pairs.is_empty(),
        _ => false,
    }
}

fn case_field_count(c: &Checker, id: usize, name: &str) -> usize {
    c.enums[id].case(name).map_or(0, |case| case.fields.len())
}

fn join_and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// A call inside a method body that may change the method's value.
#[derive(Clone)]
enum MethodCall {
    /// `name(…)` or `self.name(…)`: one of the type's own methods (or, for
    /// `name(…)`, a top-level function, which only matters for `Bind`).
    Own(String),
    /// `field.name(…)`: a method of one of the struct's fields.
    Field(String, String),
    /// `field.a[i].name(…)`: a method of something inside a field or `self`:
    /// the root name, the steps from it to the receiver, and the method.
    Deep(String, Vec<Step>, String),
    /// Something the method's value owns is given to this call's argument:
    /// it's changed if that argument's parameter is `bind`.
    Bind(Box<MethodCall>, ArgPos),
}

/// Which parameter an argument is given to.
#[derive(Clone)]
enum ArgPos {
    Label(String),
    /// The nth argument without a label.
    Nth(usize),
}

/// One step of a path like `a.b[i]` below its root name.
#[derive(Clone)]
enum Step {
    Member(String),
    Index,
}

/// The steps of a path like `a.b[i].c` below its root name `a`.
fn path_steps(e: &Expr, out: &mut Vec<Step>) {
    match &e.kind {
        ExprKind::Member { object, name, .. } => {
            path_steps(object, out);
            out.push(Step::Member(name.name.clone()));
        }
        ExprKind::Index(object, _) => {
            path_steps(object, out);
            out.push(Step::Index);
        }
        _ => {}
    }
}

/// What a method body can change: `self` and its struct's fields (the
/// roots), and the loop variables that are items of lists in them (`n` in
/// `for n in nodes`: changing `n` changes `nodes`), each with its root and
/// the steps from the root to it.
#[derive(Clone)]
struct Owned {
    roots: HashSet<String>,
    loops: HashMap<String, (String, Vec<Step>)>,
    /// Names declared in the method (they hide its type's methods).
    locals: HashSet<String>,
}

impl Owned {
    fn new(roots: &HashSet<String>) -> Owned {
        let mut roots = roots.clone();
        roots.insert("self".into());
        Owned { roots, loops: HashMap::new(), locals: HashSet::new() }
    }

    /// Is `e` (a path) inside something the method's value owns?
    fn owns(&self, e: &Expr) -> bool {
        root_name(e).is_some_and(|n| self.roots.contains(n) || self.loops.contains_key(n))
    }

    /// The root and the steps from it to `e` (a path), if the method's value owns it.
    fn path(&self, e: &Expr) -> Option<(String, Vec<Step>)> {
        let n = root_name(e)?;
        let (root, mut steps) = match self.loops.get(n) {
            Some((root, steps)) => (root.clone(), steps.clone()),
            None if self.roots.contains(n) => (n.to_string(), Vec::new()),
            None => return None,
        };
        path_steps(e, &mut steps);
        Some((root, steps))
    }

    /// `name` is declared here, so it no longer names what it did.
    fn shadow(&mut self, name: &str) {
        self.roots.remove(name);
        self.loops.remove(name);
        self.locals.insert(name.to_string());
    }

    /// A copy in which `names` are declared (in a block of their own).
    fn hiding<'n>(&self, names: impl IntoIterator<Item = &'n str>) -> Owned {
        let mut inner = self.clone();
        for n in names {
            inner.shadow(n);
        }
        inner
    }

    /// Inside `for var in iter`: if `iter` is a list the value owns, `var`
    /// is its item, written back into it.
    fn enter_loop(&self, var: &str, iter: &Expr) -> Owned {
        let mut inner = self.clone();
        let path = self.path(iter);
        inner.shadow(var);
        if let Some((root, mut steps)) = path {
            steps.push(Step::Index);
            inner.loops.insert(var.to_string(), (root, steps));
        }
        inner
    }
}

/// What `walk_owned` finds.
enum Visit<'a> {
    Expr(&'a Expr),
    /// The target of an assignment.
    Write(&'a Expr),
}

/// Calls `f` on every expression and assignment target in a method body,
/// with what the method's value owns there.
fn walk_owned<'a>(b: &'a Block, own: &Owned, f: &mut dyn FnMut(Visit<'a>, &Owned)) {
    let mut own = own.clone();
    for s in &b.stmts {
        match s {
            Stmt::Let(d) | Stmt::Var(d) | Stmt::State(d) => {
                walk_owned_expr(&d.value, &own, f);
                own.shadow(&d.name.name);
            }
            Stmt::Fn(d) => {
                own.shadow(&d.name.name);
                let inner = own.hiding(d.params.iter().map(|p| p.name.name.as_str()));
                walk_owned(&d.body, &inner, f);
            }
            Stmt::Assign { target, value, .. } => {
                f(Visit::Write(target), &own);
                walk_owned_expr(target, &own, f);
                walk_owned_expr(value, &own, f);
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    walk_owned_expr(v, &own, f);
                }
            }
            Stmt::For { var, iter, body, .. } => {
                walk_owned_expr(iter, &own, f);
                walk_owned(body, &own.enter_loop(&var.name, iter), f);
            }
            Stmt::While { cond, body, .. } => {
                match cond {
                    Cond::Expr(c) => {
                        walk_owned_expr(c, &own, f);
                        walk_owned(body, &own, f);
                    }
                    Cond::Let(name, _, c) => {
                        walk_owned_expr(c, &own, f);
                        walk_owned(body, &own.hiding([name.name.as_str()]), f);
                    }
                }
            }
            Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::Expr(e) => walk_owned_expr(e, &own, f),
        }
    }
}

fn walk_owned_expr<'a>(e: &'a Expr, own: &Owned, f: &mut dyn FnMut(Visit<'a>, &Owned)) {
    f(Visit::Expr(e), own);
    let mut w = |x: &'a Expr| walk_owned_expr(x, own, f);
    match &e.kind {
        ExprKind::Str(parts) => {
            for p in parts {
                if let StrPart::Expr(x) = p {
                    w(x);
                }
            }
        }
        ExprKind::List(items) => items.iter().for_each(w),
        ExprKind::Dict(pairs) => {
            for (k, v) in pairs {
                w(k);
                w(v);
            }
        }
        ExprKind::Unary(_, x)
        | ExprKind::Cast { value: x, .. }
        | ExprKind::Try(x)
        | ExprKind::Await(x)
        | ExprKind::Spread(x) => w(x),
        ExprKind::Binary(_, l, r) | ExprKind::Index(l, r) => {
            w(l);
            w(r);
        }
        ExprKind::Call { callee, args, trailing } => {
            w(callee);
            for a in args {
                w(&a.value);
            }
            if let Some(t) = trailing {
                w(t);
            }
        }
        ExprKind::Member { object, .. } => w(object),
        ExprKind::Closure { params, body } => walk_owned(body, &own.hiding(params.iter().map(|p| p.name.as_str())), f),
        ExprKind::Block(body) => walk_owned(body, own, f),
        ExprKind::If { cond, then, otherwise } => {
            match cond {
                Cond::Expr(c) => {
                    walk_owned_expr(c, own, f);
                    walk_owned(then, own, f);
                }
                Cond::Let(name, _, c) => {
                    walk_owned_expr(c, own, f);
                    walk_owned(then, &own.hiding([name.name.as_str()]), f);
                }
            }
            match otherwise {
                Some(Else::Block(b)) => walk_owned(b, own, f),
                Some(Else::If(x)) => walk_owned_expr(x, own, f),
                None => {}
            }
        }
        ExprKind::Match { subject, arms } => {
            walk_owned_expr(subject, own, f);
            for a in arms {
                let bound = a.patterns.iter().flat_map(|p| match p {
                    Pattern::Case { bindings, .. } => bindings.iter().map(|b| b.name.as_str()).collect(),
                    _ => Vec::new(),
                });
                walk_owned_expr(&a.body, &own.hiding(bound), f);
            }
        }
        _ => {}
    }
}

/// The calls in a method body that could change its value, for
/// propagate_mutation. `roots` are the struct's field names.
fn method_calls(b: &Block, roots: &HashSet<String>) -> Vec<MethodCall> {
    let mut out = Vec::new();
    walk_owned(b, &Owned::new(roots), &mut |v, own| {
        let Visit::Expr(e) = v else { return };
        let ExprKind::Call { callee, args, .. } = &e.kind else { return };
        let call = match &callee.kind {
            // (A local function value of the same name is not the method.)
            ExprKind::Name(name) if own.locals.contains(name) => return,
            ExprKind::Name(name) => MethodCall::Own(name.clone()),
            ExprKind::Member { object, name, .. } => match &object.kind {
                ExprKind::Name(n) if n == "self" => MethodCall::Own(name.name.clone()),
                ExprKind::Name(n) if own.roots.contains(n) => MethodCall::Field(n.clone(), name.name.clone()),
                _ => match own.path(object) {
                    Some((root, steps)) => MethodCall::Deep(root, steps, name.name.clone()),
                    None => return,
                },
            },
            _ => return,
        };
        let mut nth = 0;
        for a in args {
            let pos = match &a.label {
                Some(l) => ArgPos::Label(l.name.clone()),
                None => {
                    nth += 1;
                    ArgPos::Nth(nth - 1)
                }
            };
            if own.owns(&a.value) {
                out.push(MethodCall::Bind(Box::new(call.clone()), pos));
            }
        }
        out.push(call);
    });
    out
}

/// Is the parameter an argument at `pos` is given to `bind`?
fn binds(sig: &FnSig, pos: &ArgPos) -> bool {
    let p = match pos {
        ArgPos::Label(l) => sig.params.iter().find(|p| !p.unlabeled && p.label == *l),
        ArgPos::Nth(n) => sig.params.iter().filter(|p| p.unlabeled).nth(*n),
    };
    p.is_some_and(|p| p.bind)
}

/// Does a method body change any of `roots` (its struct's fields or `self`),
/// directly or through a loop variable over a list in them? (`bind`
/// arguments and calls of the type's own changing methods are found by
/// propagate_mutation.)
fn block_mutates(b: &Block, roots: &HashSet<String>) -> bool {
    let mut found = false;
    walk_owned(b, &Owned::new(roots), &mut |v, own| match v {
        Visit::Write(target) => found |= own.owns(target),
        Visit::Expr(e) => {
            if let ExprKind::Call { callee, .. } = &e.kind
                && let ExprKind::Member { object, name, .. } = &callee.kind
                && MUTATING.contains(&name.name.as_str())
                && own.owns(object)
            {
                found = true;
            }
        }
    });
    found
}

/// The variable at the root of `a.b[c].d`.
fn root_name(e: &Expr) -> Option<&str> {
    match &e.kind {
        ExprKind::Name(n) => Some(n),
        ExprKind::Member { object, .. } | ExprKind::Index(object, _) => root_name(object),
        _ => None,
    }
}

/// Does working out `e` do nothing but make a value (no calls, no blocks)?
fn no_effect(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Nil
        | ExprKind::Str(_)
        | ExprKind::Name(_)
        | ExprKind::DotName(_) => true,
        ExprKind::Member { object, .. } => no_effect(object),
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) => no_effect(a) && no_effect(b),
        ExprKind::Unary(_, x) | ExprKind::Cast { value: x, .. } => no_effect(x),
        _ => false,
    }
}

#[path = "check_gpu.rs"]
mod gpu;

/// The `if`s without `else` that end block `b` (or end a branch that ends
/// it), by their `then` block's span.
fn open_ifs_at_end(b: &Block, out: &mut HashSet<Span>) {
    if let Some(Stmt::Expr(e)) = b.stmts.last() {
        open_ifs_in_tail(e, out);
    }
}

fn open_ifs_in_tail(e: &Expr, out: &mut HashSet<Span>) {
    match &e.kind {
        ExprKind::If { then, otherwise, .. } => {
            open_ifs_at_end(then, out);
            match otherwise {
                None => {
                    out.insert(then.span);
                }
                Some(Else::Block(b)) => open_ifs_at_end(b, out),
                Some(Else::If(x)) => open_ifs_in_tail(x, out),
            }
        }
        ExprKind::Match { arms, .. } => {
            for a in arms {
                open_ifs_in_tail(&a.body, out);
            }
        }
        ExprKind::Block(b) => open_ifs_at_end(b, out),
        _ => {}
    }
}
