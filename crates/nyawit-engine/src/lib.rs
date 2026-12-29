//! `nyawit-engine`: a small sandboxed scripting language for Nyawit API.
//!
//! The language core is written from scratch, with no external
//! dependencies: a lexer, a recursive-descent parser, and a
//! tree-walking interpreter. The core language has no file, system, or
//! network access; extra capability enters only through the builtins
//! ([`stdlib`]) and the caller-supplied [`Host`], and everything is
//! bounded by [`Limits`].
//!
//! # The language
//!
//! ```text
//! let name = "world";
//! let list = [1, 2, 3];
//! let map = {"key": true, other: null};
//!
//! fn greet(who) { return "hello " + who; }
//!
//! if list[0] == 1 && map.key { name = greet(name); }
//! else if false { }
//! else { }
//!
//! let total = 0;
//! for x in list { total += x; }          // list: its elements
//! for key in map { }                     // map: its keys, sorted
//! for ch in "abc" { }                    // string: per character
//! for i in range(3) { }                  // range from a builtin
//! while total > 0 { total -= 1; if total == 2 { break; } }
//! ```
//!
//! - Values: `null`, `bool`, `number` (finite `f64` — an operation
//!   producing `inf`/`NaN` is a runtime error, like division by zero),
//!   `string`, `list`, and string-to-value `map`. Index `a[0]`/`a["k"]`,
//!   member `a.k`; negative indexes count from the end; a missing map
//!   key and member/index on `null` yield `null`; `a.length`/`a.len`
//!   for lists and strings.
//! - Operators: `+ - * / %` (`+` also concatenates a string with any
//!   value and a list with a list), `== != < <= > >=`, `&& || !` (the
//!   result is always `bool`, short-circuiting), unary `-`, parentheses.
//!   Compound assignment `+= -= *= /= %=` is supported, including to
//!   nested indexes/members; missing intermediate maps are created
//!   automatically and a list index exactly at the end appends.
//! - Truthiness: only `null`, `false`, `0`, and the empty string are
//!   false; empty lists/maps are true.
//! - User functions are lexical closures: `fn name(a, b) { ... }` or
//!   anonymous `let f = fn(a) { return a * 2; };`. Functions can be
//!   stored in variables, passed, and returned from other functions,
//!   but cannot be stored in a list/map or sent to a builtin/host.
//!   Recursion is bounded by `max_call_depth`.
//! - `//` and `/* ... */` comments. Semicolons are optional at the end
//!   of simple statements; an expression is parsed as far as the next
//!   token can still continue it.
//! - The program result is the top-level `return` value, or the value
//!   of the last top-level expression/block/`if` statement that
//!   produced a value, or `null`.
//! - Named calls resolve in order: the user function bound to that
//!   name, then the builtin [`stdlib::call_builtin`], then
//!   [`Host::call`]. A member chain such as `obj.method(...)` is
//!   forwarded to the builtin/host as the dotted name `"obj.method"`.
//!   Outward-effect names such as `log`/`print`/`test`/`set_var` are
//!   deliberately **not** builtins, so they always reach the host.
//! - Redeclaration in the same scope is rejected, and builtin names,
//!   host names ([`Host::names`]), and injected globals
//!   (`request`/`response`) are reserved: they cannot be declared,
//!   shadowed by a parameter/`for` variable, or assigned to. Globals
//!   are read-only for scripts; request changes go through the host.
//!
//! # Example
//!
//! ```
//! use nyawit_engine::{Engine, Limits, NoHost, Value};
//!
//! let engine = Engine::new(Limits::default());
//! let result = engine
//!     .run("let x = 6; x * 7", Vec::new(), &mut NoHost)
//!     .expect("script runs");
//! assert_eq!(result, Value::Number(42.0));
//! ```

pub mod ast;
pub mod error;
pub mod interpreter;
pub mod lexer;
pub mod limits;
pub mod parser;
pub mod stdlib;
pub mod value;

pub use error::{Error, ErrorKind};
pub use limits::Limits;
pub use value::Value;

/// Bridge to capability outside the core language.
///
/// The interpreter calls `call` for names that are neither user
/// functions nor builtins, including dotted names from member chains
/// (`obj.method(...)` becomes `"obj.method"`). The host implementation
/// decides which names it knows; unknown names should be returned as
/// [`Error::host`]. Errors without a position are given the call
/// position by the interpreter.
pub trait Host {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, Error>;

    /// The names this host knows. Those names are reserved: scripts
    /// cannot declare/shadow/assign them, so a host call is never
    /// silently swallowed by a script variable. A host that does not
    /// announce them still works, just without that protection.
    fn names(&self) -> &'static [&'static str] {
        &[]
    }

    /// The current run's deadline, forwarded by the interpreter just
    /// before every host call. A host with blocking operations
    /// (`sleep`, `send_request`) clamps its operation to this remaining
    /// time; the interpreter also checks the deadline before and after
    /// the call, so passing it is a limit error.
    fn set_deadline(&mut self, _deadline: Option<std::time::Instant>) {}
}

/// Empty host: every unknown named call is an error. Useful for pure
/// scripts and tests.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoHost;

impl Host for NoHost {
    fn call(&mut self, name: &str, _args: &[Value]) -> Result<Value, Error> {
        Err(Error::host(format!("unknown function '{name}'")))
    }
}

/// An `FnMut(&str, &[Value]) -> Result<Value, Error>` closure can be
/// used directly as a host.
impl<F> Host for F
where
    F: FnMut(&str, &[Value]) -> Result<Value, Error>,
{
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, Error> {
        self(name, args)
    }
}

/// Script engine with one set of [`Limits`]. `Engine` itself keeps no
/// state between runs; every [`Engine::run`] starts from a fresh
/// global scope holding the given `globals`.
#[derive(Debug, Clone, Copy)]
pub struct Engine {
    limits: Limits,
}

impl Engine {
    pub fn new(limits: Limits) -> Self {
        Self { limits }
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Parse and run `source`.
    ///
    /// `globals` become the initial global variables, read-only with
    /// reserved names. Source size is bounded by
    /// `Limits::max_source_bytes` before parsing. The result is the
    /// top-level `return` value, or the last top-level expression
    /// statement, or `null`.
    pub fn run(
        &self,
        source: &str,
        globals: Vec<(String, Value)>,
        host: &mut dyn Host,
    ) -> Result<Value, Error> {
        let stmts = parser::parse_with_limit(source, self.limits.max_source_bytes)?;
        interpreter::execute(&stmts, globals, self.limits, host)
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn run(source: &str) -> Result<Value, Error> {
        Engine::default().run(source, Vec::new(), &mut NoHost)
    }

    fn run_ok(source: &str) -> Value {
        run(source).expect("script must run")
    }

    #[test]
    fn arithmetic_and_precedence() {
        assert_eq!(run_ok("1 + 2 * 3"), Value::Number(7.0));
        assert_eq!(run_ok("(1 + 2) * 3"), Value::Number(9.0));
        assert_eq!(run_ok("10 % 3"), Value::Number(1.0));
        assert_eq!(run_ok("-2 + 5"), Value::Number(3.0));
        assert_eq!(run_ok("1 < 2 && !false"), Value::Bool(true));
        assert_eq!(run_ok("\"a\" < \"b\""), Value::Bool(true));
        assert_eq!(run_ok("1 == \"1\""), Value::Bool(false));
        assert!(run("1 / 0").is_err());
        assert!(run("1 + true").is_err());
    }

    #[test]
    fn string_concat_and_truthiness() {
        assert_eq!(
            run_ok("\"x=\" + 42 + \"!\""),
            Value::String("x=42!".to_string())
        );
        assert_eq!(run_ok("if \"\" { 1 } else { 2 }"), Value::Number(2.0));
        assert_eq!(run_ok("if [] { 1 } else { 2 }"), Value::Number(1.0));
        assert_eq!(run_ok("null || 0 || \"\""), Value::Bool(false));
        // Short-circuit: the erroring right side is not evaluated.
        assert_eq!(run_ok("true || (1 / 0 == 0)"), Value::Bool(true));
        assert_eq!(run_ok("false && (1 / 0 == 0)"), Value::Bool(false));
    }

    #[test]
    fn variables_scope_and_assignment() {
        assert_eq!(run_ok("let x = 1; { let x = 2; } x"), Value::Number(1.0));
        assert_eq!(run_ok("let x = 1; { x = 2; } x"), Value::Number(2.0));
        assert_eq!(run_ok("let x; x"), Value::Null);
        assert!(run("y = 1").is_err());
        assert!(run("does_not_exist").is_err());
    }

    #[test]
    fn collections_index_member_assign() {
        let source = r#"
            let a = {"k": [1, 2, 3], other: true};
            a.k[1] = 20;
            a.new.inner = "x";
            a.k[3] = 4;
            a.k[-1] + a.k.length
        "#;
        assert_eq!(run_ok(source), Value::Number(8.0));
        assert_eq!(run_ok("let m = {}; m.missing"), Value::Null);
        assert_eq!(run_ok("\"hello\"[1]"), Value::String("e".to_string()));
        assert_eq!(
            run_ok("[1] + [2, 3]"),
            Value::List(vec![
                Value::Number(1.0),
                Value::Number(2.0),
                Value::Number(3.0),
            ])
        );
        assert!(run("[1][5]").is_err());
        assert!(run("let a = [1]; a[3] = 2").is_err());
    }

    #[test]
    fn control_flow() {
        let source = r#"
            let total = 0;
            for x in [1, 2, 3, 4] {
                if x == 2 { continue; }
                if x == 4 { break; }
                total += x;
            }
            let i = 0;
            while i < 3 { i += 1; }
            total * 10 + i
        "#;
        assert_eq!(run_ok(source), Value::Number(43.0));

        // Maps iterate their keys sorted; strings per character.
        assert_eq!(
            run_ok("let s = \"\"; for k in {b: 1, a: 2} { s += k; } s"),
            Value::String("ab".to_string())
        );
        assert_eq!(
            run_ok("let n = 0; for ch in \"hello\" { n += 1; } n"),
            Value::Number(5.0)
        );
        assert!(run("break;").is_err());
        assert!(run("for x in 42 { }").is_err());
    }

    #[test]
    fn range_builtin() {
        assert_eq!(
            run_ok("let t = 0; for i in range(5) { t += i; } t"),
            Value::Number(10.0)
        );
    }

    #[test]
    fn functions_recursion_closure() {
        let source = r#"
            fn fib(n) {
                if n < 2 { return n; }
                return fib(n - 1) + fib(n - 2);
            }
            fib(10)
        "#;
        assert_eq!(run_ok(source), Value::Number(55.0));

        let counter = r#"
            fn make() {
                let n = 0;
                return fn() { n += 1; return n; };
            }
            let c = make();
            c();
            c();
            c()
        "#;
        assert_eq!(run_ok(counter), Value::Number(3.0));
        assert!(run("fn f(a) { return a; } f(1, 2)").is_err());
        assert!(run("let x = 1; x()").is_err());
    }

    #[test]
    fn globals_and_host() {
        let mut map = BTreeMap::new();
        map.insert("name".to_string(), Value::String("Nyawit".to_string()));
        let globals = vec![("ctx".to_string(), Value::Map(map))];

        let mut host = |name: &str, args: &[Value]| -> Result<Value, Error> {
            match (name, args) {
                ("double", [Value::Number(n)]) => Ok(Value::Number(n * 2.0)),
                ("obj.method", []) => Ok(Value::String("from host".to_string())),
                _ => Err(Error::host(format!("unknown function '{name}'"))),
            }
        };
        let engine = Engine::default();
        let result = engine
            .run(
                "ctx.name + \":\" + double(21) + \":\" + obj.method()",
                globals,
                &mut host,
            )
            .expect("runs");
        assert_eq!(result, Value::String("Nyawit:42:from host".to_string()));
        assert!(run("unknown_fn()").is_err());
    }

    #[test]
    fn limits_enforced() {
        let engine = Engine::new(Limits {
            max_steps: 100,
            ..Limits::default()
        });
        let err = engine
            .run("while true { }", Vec::new(), &mut NoHost)
            .expect_err("must hit the step limit");
        assert_eq!(err.kind(), ErrorKind::Limit);

        let engine = Engine::new(Limits {
            max_call_depth: 8,
            ..Limits::default()
        });
        let err = engine
            .run("fn f() { return f(); } f()", Vec::new(), &mut NoHost)
            .expect_err("must hit the depth limit");
        assert_eq!(err.kind(), ErrorKind::Limit);

        let engine = Engine::new(Limits {
            max_string_len: 4,
            ..Limits::default()
        });
        assert!(
            engine
                .run("\"abc\" + \"def\"", Vec::new(), &mut NoHost)
                .is_err()
        );

        let engine = Engine::new(Limits {
            max_collection_len: 2,
            ..Limits::default()
        });
        assert!(engine.run("[1, 2, 3]", Vec::new(), &mut NoHost).is_err());

        let engine = Engine::new(Limits {
            timeout_ms: 1,
            max_steps: 0,
            ..Limits::default()
        });
        let err = engine
            .run("let x = 0; while true { x += 1; }", Vec::new(), &mut NoHost)
            .expect_err("must hit the time limit");
        assert_eq!(err.kind(), ErrorKind::Limit);
    }

    #[test]
    fn errors_have_position() {
        let err = run("let x = 1;\nlet y = x + true;").expect_err("must fail");
        assert_eq!(err.line(), Some(2));
        assert!(err.column().is_some());
        let err = run("let x = ;").expect_err("must fail");
        assert_eq!(err.kind(), ErrorKind::Parse);
    }

    #[test]
    fn memory_charge_catches_exponential_doubling() {
        // Sandbox regression: list/map/identifier-clone doubling must
        // hit the memory limit, not process memory.
        let engine = Engine::new(Limits {
            max_memory_bytes: 64 * 1024,
            max_steps: 0,
            timeout_ms: 0,
            ..Limits::default()
        });
        for source in [
            "let a = [1]; while true { a = a + a; }",
            "let a = [1]; while true { a = [a, a]; }",
            "let a = {x: 1}; while true { a = {x: a, y: a}; }",
            "let a = [1]; while true { let b = a; a = push(b, b); }",
            "let a = [1]; while true { a[0] = a; }",
        ] {
            let err = engine
                .run(source, Vec::new(), &mut NoHost)
                .expect_err("doubling must hit the memory limit");
            assert_eq!(err.kind(), ErrorKind::Limit, "{source}: {err}");
        }
    }

    #[test]
    fn deadline_checked_across_host_calls() {
        // A host blocking past the deadline: a limit error, not an
        // accepted result.
        let mut host = |name: &str, _args: &[Value]| -> Result<Value, Error> {
            assert_eq!(name, "slow");
            std::thread::sleep(std::time::Duration::from_millis(60));
            Ok(Value::Null)
        };
        let engine = Engine::new(Limits {
            timeout_ms: 10,
            ..Limits::default()
        });
        let err = engine
            .run("slow()", Vec::new(), &mut host)
            .expect_err("slow host must hit the deadline");
        assert_eq!(err.kind(), ErrorKind::Limit);
    }

    #[test]
    fn compound_assign_evaluates_index_once() {
        let mut calls = 0;
        let mut host = |name: &str, _args: &[Value]| -> Result<Value, Error> {
            match name {
                "idx" => {
                    calls += 1;
                    Ok(Value::Number(0.0))
                }
                _ => Err(Error::host(format!("unknown function '{name}'"))),
            }
        };
        let result = Engine::default()
            .run("let a = [10]; a[idx()] += 5; a[0]", Vec::new(), &mut host)
            .expect("runs");
        assert_eq!(result, Value::Number(15.0));
        assert_eq!(calls, 1, "compound assignment index evaluated once");
    }

    #[test]
    fn member_and_index_on_null_are_null() {
        assert_eq!(run_ok("let a = null; a.status"), Value::Null);
        assert_eq!(run_ok("let a = null; a[0]"), Value::Null);
        assert_eq!(run_ok("let a = {b: null}; a.b.c.d"), Value::Null);
        assert_eq!(run_ok("let a = null; a.b == null"), Value::Bool(true));
    }

    #[test]
    fn redeclaration_and_reserved_names_rejected() {
        for source in [
            "let x = 1; let x = 2;",
            "fn f() { return 1; } fn f() { return 2; }",
            "let len = 1;",
            "fn len(x) { return x; }",
            "let f = fn(len) { return len; };",
            "for len in [1] { }",
            "let request = 1;",
        ] {
            let globals = vec![("request".to_string(), Value::Null)];
            assert!(
                Engine::default().run(source, globals, &mut NoHost).is_err(),
                "{source} must be rejected"
            );
        }
        // Shadowing in a child scope is still legal.
        assert_eq!(run_ok("let x = 1; { let x = 2; } x"), Value::Number(1.0));
        assert_eq!(
            run_ok("fn f(x) { let x = x + 1; return x; } f(1)"),
            Value::Number(2.0)
        );
        // Globals cannot be assigned to.
        let globals = vec![("response".to_string(), Value::Null)];
        assert!(
            Engine::default()
                .run("response = 1", globals, &mut NoHost)
                .is_err()
        );
    }

    #[test]
    fn source_and_value_depth_limits() {
        let engine = Engine::new(Limits {
            max_source_bytes: 8,
            ..Limits::default()
        });
        let err = engine
            .run("let x = 123456789;", Vec::new(), &mut NoHost)
            .expect_err("source too large");
        assert_eq!(err.kind(), ErrorKind::Limit);

        let engine = Engine::new(Limits {
            max_value_depth: 3,
            ..Limits::default()
        });
        assert!(engine.run("[[[[1]]]]", Vec::new(), &mut NoHost).is_err());
        assert!(engine.run("[[[1]]]", Vec::new(), &mut NoHost).is_ok());
        // An overly deep global is rejected before the script runs.
        let deep = Value::List(vec![Value::List(vec![Value::List(vec![Value::List(
            vec![],
        )])])]);
        assert!(
            engine
                .run("1", vec![("ctx".to_string(), deep)], &mut NoHost)
                .is_err()
        );
    }

    #[test]
    fn non_finite_numbers_are_errors_everywhere() {
        for source in [
            "1e999",
            "let x = 1e308; x * 10",
            "let x = 1e308; x + x",
            "num(\"inf\")",
            "json_parse(\"1e999\")",
        ] {
            assert!(run(source).is_err(), "{source} must error");
        }
        // Non-finite globals are rejected at the boundary.
        assert!(
            Engine::default()
                .run(
                    "ctx",
                    vec![("ctx".to_string(), Value::Number(f64::INFINITY))],
                    &mut NoHost
                )
                .is_err()
        );
    }

    #[test]
    fn return_and_last_expression() {
        assert_eq!(run_ok("1; 2; 3"), Value::Number(3.0));
        assert_eq!(run_ok("return 7; 8"), Value::Number(7.0));
        assert_eq!(run_ok("let x = 1;"), Value::Null);
        assert_eq!(run_ok(""), Value::Null);
    }
}
