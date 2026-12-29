//! `nyawit-engine`: bahasa skrip kecil tersandbox untuk Nyawit API.
//!
//! Inti bahasa ini ditulis dari kebutuhan, tanpa dependensi eksternal:
//! lexer, parser recursive descent, dan interpreter tree-walking.
//! Bahasa inti tidak punya akses file, sistem, atau jaringan; kemampuan
//! tambahan hanya masuk lewat builtin ([`stdlib`]) dan [`Host`] yang
//! disediakan pemanggil, dan semuanya dibatasi [`Limits`].
//!
//! # Bahasa
//!
//! ```text
//! let nama = "dunia";
//! let daftar = [1, 2, 3];
//! let peta = {"kunci": true, lain: null};
//!
//! fn sapa(siapa) { return "halo " + siapa; }
//!
//! if daftar[0] == 1 && peta.kunci { nama = sapa(nama); }
//! else if false { }
//! else { }
//!
//! let total = 0;
//! for x in daftar { total += x; }        // list: elemennya
//! for kunci in peta { }                  // map: kuncinya, terurut
//! for ch in "abc" { }                    // string: per karakter
//! for i in range(3) { }                  // range dari builtin
//! while total > 0 { total -= 1; if total == 2 { break; } }
//! ```
//!
//! - Nilai: `null`, `bool`, `number` (`f64` berhingga — operasi yang
//!   menghasilkan `inf`/`NaN` adalah error runtime, seperti pembagian
//!   dengan nol), `string`, `list`, dan `map` string ke nilai. Indeks
//!   `a[0]`/`a["k"]`, member `a.k`; indeks negatif menghitung dari
//!   belakang; kunci map yang tidak ada dan member/indeks pada `null`
//!   menghasilkan `null`; `a.length`/`a.len` untuk list dan string.
//! - Operator: `+ - * / %` (`+` juga menggabung string dengan nilai apa
//!   pun dan list dengan list), `== != < <= > >=`, `&& || !` (hasilnya
//!   selalu `bool`, short-circuit), unary `-`, kurung. Penugasan majemuk
//!   `+= -= *= /= %=` didukung, termasuk ke indeks/member bersarang;
//!   map perantara yang belum ada dibuat otomatis dan indeks list tepat
//!   di ujung menambah elemen.
//! - Kebenaran: hanya `null`, `false`, `0`, dan string kosong yang
//!   salah; list/map kosong benar.
//! - Fungsi pengguna adalah closure leksikal: `fn nama(a, b) { ... }`
//!   atau anonim `let f = fn(a) { return a * 2; };`. Fungsi bisa
//!   disimpan di variabel, diteruskan, dan dikembalikan dari fungsi
//!   lain, tetapi tidak bisa disimpan di list/map atau dikirim ke
//!   builtin/host. Rekursi dibatasi `max_call_depth`.
//! - Komentar `//` dan `/* ... */`. Titik koma opsional di akhir
//!   statement sederhana; ekspresi diurai sejauh token berikutnya masih
//!   bisa melanjutkannya.
//! - Hasil program adalah nilai `return` di tingkat teratas, atau nilai
//!   statement ekspresi/blok/`if` terakhir di tingkat teratas yang
//!   menghasilkan nilai, atau `null`.
//! - Panggilan bernama diselesaikan berurutan: fungsi pengguna yang
//!   terikat pada nama itu, lalu builtin [`stdlib::call_builtin`], lalu
//!   [`Host::call`]. Rantai member seperti `obj.metode(...)` diteruskan
//!   ke builtin/host sebagai nama bertitik `"obj.metode"`. Nama efek
//!   keluar seperti `log`/`print`/`test`/`set_var` sengaja **bukan**
//!   builtin, jadi selalu sampai ke host.
//! - Deklarasi ulang di scope yang sama ditolak, dan nama builtin,
//!   nama host ([`Host::names`]), serta global yang disuntikkan
//!   (`request`/`response`) terpesan: tidak dapat dideklarasikan,
//!   dibayangi parameter/variabel `for`, atau ditugaskan. Global
//!   bersifat baca-saja bagi skrip; perubahan request lewat host.
//!
//! # Contoh
//!
//! ```
//! use nyawit_engine::{Engine, Limits, NoHost, Value};
//!
//! let engine = Engine::new(Limits::default());
//! let hasil = engine
//!     .run("let x = 6; x * 7", Vec::new(), &mut NoHost)
//!     .expect("skrip jalan");
//! assert_eq!(hasil, Value::Number(42.0));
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

/// Jembatan ke kemampuan di luar bahasa inti.
///
/// Interpreter memanggil `call` untuk nama yang bukan fungsi pengguna dan
/// bukan builtin, termasuk nama bertitik dari rantai member
/// (`obj.metode(...)` menjadi `"obj.metode"`). Implementasi host yang
/// memutuskan nama apa saja yang dikenal; nama tak dikenal sebaiknya
/// dikembalikan sebagai [`Error::host`]. Error tanpa posisi akan diberi
/// posisi panggilan oleh interpreter.
pub trait Host {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, Error>;

    /// Nama-nama yang dikenal host ini. Nama-nama itu terpesan:
    /// skrip tidak dapat mendeklarasikan/membayangi/menugaskannya,
    /// jadi panggilan host tidak pernah tertelan diam-diam oleh
    /// variabel skrip. Host yang tidak mengumumkannya tetap bekerja,
    /// hanya tanpa perlindungan itu.
    fn names(&self) -> &'static [&'static str] {
        &[]
    }

    /// Deadline run saat ini, diteruskan interpreter tepat sebelum
    /// setiap panggilan host. Host dengan operasi memblokir
    /// (`sleep`, `send_request`) menjepit operasinya ke sisa waktu
    /// ini; interpreter juga memeriksa deadline sebelum dan sesudah
    /// panggilan, jadi melewatinya adalah error batas.
    fn set_deadline(&mut self, _deadline: Option<std::time::Instant>) {}
}

/// Host kosong: semua panggilan bernama tak dikenal adalah error.
/// Berguna untuk skrip murni dan tes.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoHost;

impl Host for NoHost {
    fn call(&mut self, name: &str, _args: &[Value]) -> Result<Value, Error> {
        Err(Error::host(format!("fungsi '{name}' tidak dikenal")))
    }
}

/// Closure `FnMut(&str, &[Value]) -> Result<Value, Error>` langsung bisa
/// dipakai sebagai host.
impl<F> Host for F
where
    F: FnMut(&str, &[Value]) -> Result<Value, Error>,
{
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, Error> {
        self(name, args)
    }
}

/// Mesin skrip dengan satu set [`Limits`]. `Engine` sendiri tidak
/// menyimpan keadaan antar-run; setiap [`Engine::run`] mulai dari scope
/// global baru berisi `globals` yang diberikan.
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

    /// Urai dan jalankan `source`.
    ///
    /// `globals` menjadi variabel global awal yang baca-saja dan
    /// terpesan namanya. Ukuran sumber dibatasi
    /// `Limits::max_source_bytes` sebelum diurai. Hasilnya nilai
    /// `return` tingkat teratas, atau statement ekspresi terakhir
    /// tingkat teratas, atau `null`.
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
        run(source).expect("skrip harus jalan")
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
        // Short-circuit: sisi kanan yang error tidak dievaluasi.
        assert_eq!(run_ok("true || (1 / 0 == 0)"), Value::Bool(true));
        assert_eq!(run_ok("false && (1 / 0 == 0)"), Value::Bool(false));
    }

    #[test]
    fn variables_scope_and_assignment() {
        assert_eq!(run_ok("let x = 1; { let x = 2; } x"), Value::Number(1.0));
        assert_eq!(run_ok("let x = 1; { x = 2; } x"), Value::Number(2.0));
        assert_eq!(run_ok("let x; x"), Value::Null);
        assert!(run("y = 1").is_err());
        assert!(run("tidak_ada").is_err());
    }

    #[test]
    fn collections_index_member_assign() {
        let source = r#"
            let a = {"k": [1, 2, 3], lain: true};
            a.k[1] = 20;
            a.baru.dalam = "x";
            a.k[3] = 4;
            a.k[-1] + a.k.length
        "#;
        assert_eq!(run_ok(source), Value::Number(8.0));
        assert_eq!(run_ok("let m = {}; m.tidak_ada"), Value::Null);
        assert_eq!(run_ok("\"halo\"[1]"), Value::String("a".to_string()));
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

        // Map diiterasi kuncinya terurut; string per karakter.
        assert_eq!(
            run_ok("let s = \"\"; for k in {b: 1, a: 2} { s += k; } s"),
            Value::String("ab".to_string())
        );
        assert_eq!(
            run_ok("let n = 0; for ch in \"halo\" { n += 1; } n"),
            Value::Number(4.0)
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
            fn buat() {
                let n = 0;
                return fn() { n += 1; return n; };
            }
            let c = buat();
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
        map.insert("nama".to_string(), Value::String("Nyawit".to_string()));
        let globals = vec![("ctx".to_string(), Value::Map(map))];

        let mut host = |name: &str, args: &[Value]| -> Result<Value, Error> {
            match (name, args) {
                ("ganda", [Value::Number(n)]) => Ok(Value::Number(n * 2.0)),
                ("obj.metode", []) => Ok(Value::String("dari host".to_string())),
                _ => Err(Error::host(format!("fungsi '{name}' tidak dikenal"))),
            }
        };
        let engine = Engine::default();
        let hasil = engine
            .run(
                "ctx.nama + \":\" + ganda(21) + \":\" + obj.metode()",
                globals,
                &mut host,
            )
            .expect("jalan");
        assert_eq!(hasil, Value::String("Nyawit:42:dari host".to_string()));
        assert!(run("tidak_dikenal()").is_err());
    }

    #[test]
    fn limits_enforced() {
        let engine = Engine::new(Limits {
            max_steps: 100,
            ..Limits::default()
        });
        let err = engine
            .run("while true { }", Vec::new(), &mut NoHost)
            .expect_err("harus kena batas langkah");
        assert_eq!(err.kind(), ErrorKind::Limit);

        let engine = Engine::new(Limits {
            max_call_depth: 8,
            ..Limits::default()
        });
        let err = engine
            .run("fn f() { return f(); } f()", Vec::new(), &mut NoHost)
            .expect_err("harus kena batas kedalaman");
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
            .expect_err("harus kena batas waktu");
        assert_eq!(err.kind(), ErrorKind::Limit);
    }

    #[test]
    fn errors_have_position() {
        let err = run("let x = 1;\nlet y = x + true;").expect_err("harus gagal");
        assert_eq!(err.line(), Some(2));
        assert!(err.column().is_some());
        let err = run("let x = ;").expect_err("harus gagal");
        assert_eq!(err.kind(), ErrorKind::Parse);
    }

    #[test]
    fn memory_charge_catches_exponential_doubling() {
        // Regresi sandbox: penggandaan list/map/klon identifier harus
        // menabrak batas memori, bukan memori proses.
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
                .expect_err("penggandaan harus kena batas memori");
            assert_eq!(err.kind(), ErrorKind::Limit, "{source}: {err}");
        }
    }

    #[test]
    fn deadline_checked_across_host_calls() {
        // Host yang memblokir melewati deadline: error batas, bukan
        // hasil yang diterima.
        let mut host = |name: &str, _args: &[Value]| -> Result<Value, Error> {
            assert_eq!(name, "lambat");
            std::thread::sleep(std::time::Duration::from_millis(60));
            Ok(Value::Null)
        };
        let engine = Engine::new(Limits {
            timeout_ms: 10,
            ..Limits::default()
        });
        let err = engine
            .run("lambat()", Vec::new(), &mut host)
            .expect_err("host lambat harus kena deadline");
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
                _ => Err(Error::host(format!("fungsi '{name}' tidak dikenal"))),
            }
        };
        let hasil = Engine::default()
            .run("let a = [10]; a[idx()] += 5; a[0]", Vec::new(), &mut host)
            .expect("jalan");
        assert_eq!(hasil, Value::Number(15.0));
        assert_eq!(calls, 1, "indeks penugasan majemuk dievaluasi sekali");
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
                "{source} harus ditolak"
            );
        }
        // Pembayangan di scope anak tetap sah.
        assert_eq!(run_ok("let x = 1; { let x = 2; } x"), Value::Number(1.0));
        assert_eq!(
            run_ok("fn f(x) { let x = x + 1; return x; } f(1)"),
            Value::Number(2.0)
        );
        // Global tidak dapat ditugaskan.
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
            .expect_err("sumber terlalu besar");
        assert_eq!(err.kind(), ErrorKind::Limit);

        let engine = Engine::new(Limits {
            max_value_depth: 3,
            ..Limits::default()
        });
        assert!(engine.run("[[[[1]]]]", Vec::new(), &mut NoHost).is_err());
        assert!(engine.run("[[[1]]]", Vec::new(), &mut NoHost).is_ok());
        // Global yang terlalu dalam ditolak sebelum skrip jalan.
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
            assert!(run(source).is_err(), "{source} harus error");
        }
        // Global non-finite ditolak di batas.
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
