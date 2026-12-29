//! Interpreter tree-walking tersandbox.
//!
//! Bahasa inti tidak punya akses file, sistem, atau jaringan: satu-satunya
//! jalan keluar adalah builtin ([`crate::stdlib`]) dan [`crate::Host`]
//! yang disediakan pemanggil. Setiap statement dan evaluasi ekspresi
//! menghitung langkah; batas di [`Limits`] ditegakkan di sini.
//!
//! Akuntansi memori adalah perkiraan kumulatif: setiap nilai yang
//! dibuat atau disalin skrip (literal koleksi, hasil `+` list/string,
//! klon identifier/indeks/member, hasil builtin/host) dibebankan
//! `estimated_size`-nya, jadi penggandaan eksponensial seperti
//! `a = [a, a]` atau `a = a + a` menabrak `max_memory_bytes`, bukan
//! memori proses. Global dari host hanya divalidasi per nilai (bukan
//! dibebankan), dan membaca `response.status` tidak menyalin seluruh
//! map `response`: jalur member/indeks berakar identifier dibaca
//! dengan meminjam, hanya daunnya yang disalin (dan dibebankan).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::ast::{BinOp, Expr, ExprKind, Span, Stmt, StmtKind, UnOp};
use crate::error::Error;
use crate::limits::Limits;
use crate::value::Value;
use crate::{Host, stdlib};

/// Batas keras kedalaman panggilan, berlaku juga bila
/// `max_call_depth == 0` (dimatikan), demi stack proses host.
const HARD_MAX_CALL_DEPTH: usize = 512;

/// Batas kedalaman evaluasi ekspresi bersarang.
const MAX_EXPR_DEPTH: usize = 1024;

// ---------------------------------------------------------------------
// Nilai runtime: Value publik plus fungsi pengguna (closure).
// ---------------------------------------------------------------------

struct Function {
    name: Option<String>,
    params: Vec<String>,
    body: Rc<Vec<Stmt>>,
    captured: Rc<Scope>,
}

#[derive(Clone)]
enum Rt {
    Value(Value),
    Function(Rc<Function>),
}

impl Rt {
    fn type_name(&self) -> &'static str {
        match self {
            Rt::Value(value) => value.type_name(),
            Rt::Function(_) => "function",
        }
    }

    fn is_truthy(&self) -> bool {
        match self {
            Rt::Value(value) => value.is_truthy(),
            Rt::Function(_) => true,
        }
    }

    /// Ubah ke [`Value`] publik; fungsi tidak bisa menyeberang ke
    /// builtin/host, disimpan di list/map, atau menjadi hasil program.
    fn into_value(self, span: Span) -> Result<Value, Error> {
        match self {
            Rt::Value(value) => Ok(value),
            Rt::Function(_) => Err(runtime(
                span,
                "fungsi tidak dapat disimpan di list/map, dikirim ke builtin/host, \
                 atau dikembalikan sebagai hasil program",
            )),
        }
    }
}

fn rt_eq(left: &Rt, right: &Rt) -> bool {
    match (left, right) {
        (Rt::Value(a), Rt::Value(b)) => a == b,
        (Rt::Function(a), Rt::Function(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

// ---------------------------------------------------------------------
// Scope: rantai leksikal yang dibagi bersama agar closure bisa membaca
// dan mengubah variabel tangkapannya.
// ---------------------------------------------------------------------

struct Scope {
    vars: RefCell<HashMap<String, Rt>>,
    parent: Option<Rc<Scope>>,
}

impl Scope {
    fn root() -> Rc<Scope> {
        Rc::new(Scope {
            vars: RefCell::new(HashMap::new()),
            parent: None,
        })
    }

    fn child(parent: &Rc<Scope>) -> Rc<Scope> {
        Rc::new(Scope {
            vars: RefCell::new(HashMap::new()),
            parent: Some(parent.clone()),
        })
    }

    fn lookup(self: &Rc<Self>, name: &str) -> Option<Rt> {
        let mut current = Some(self.clone());
        while let Some(scope) = &current {
            if let Some(value) = scope.vars.borrow().get(name) {
                return Some(value.clone());
            }
            let parent = scope.parent.clone();
            current = parent;
        }
        None
    }

    fn define(&self, name: &str, value: Rt) {
        self.vars.borrow_mut().insert(name.to_string(), value);
    }

    fn contains_local(&self, name: &str) -> bool {
        self.vars.borrow().contains_key(name)
    }

    /// Apakah `name` terikat pada fungsi pengguna, tanpa menyalin
    /// nilai variabel besar hanya untuk memeriksa tipenya.
    fn is_function(self: &Rc<Self>, name: &str) -> bool {
        match self.find(name) {
            Some(owner) => matches!(owner.vars.borrow().get(name), Some(Rt::Function(_))),
            None => false,
        }
    }

    /// Nama tipe ikatan `name` bila ada, tanpa menyalin nilainya.
    fn bound_type_name(self: &Rc<Self>, name: &str) -> Option<&'static str> {
        let owner = self.find(name)?;
        owner.vars.borrow().get(name).map(Rt::type_name)
    }

    /// Scope terdekat yang memuat `name`, bila ada.
    fn find(self: &Rc<Self>, name: &str) -> Option<Rc<Scope>> {
        let mut current = Some(self.clone());
        while let Some(scope) = &current {
            if scope.vars.borrow().contains_key(name) {
                return Some(scope.clone());
            }
            let parent = scope.parent.clone();
            current = parent;
        }
        None
    }
}

// ---------------------------------------------------------------------
// Interpreter
// ---------------------------------------------------------------------

enum Flow {
    Normal,
    Break,
    Continue,
    Return(Rt),
}

pub(crate) struct Interpreter<'h> {
    limits: Limits,
    host: &'h mut dyn Host,
    steps: u64,
    deadline: Option<Instant>,
    memory_used: usize,
    call_depth: usize,
    expr_depth: usize,
    loop_depth: usize,
    /// Nama yang tidak boleh dideklarasikan/dibayangi skrip: builtin,
    /// nama host, dan global yang disuntikkan (`request`/`response`).
    reserved: HashSet<String>,
}

pub(crate) fn execute(
    stmts: &[Stmt],
    globals: Vec<(String, Value)>,
    limits: Limits,
    host: &mut dyn Host,
) -> Result<Value, Error> {
    let deadline = if limits.timeout_ms > 0 {
        Instant::now().checked_add(Duration::from_millis(limits.timeout_ms))
    } else {
        None
    };
    let mut reserved: HashSet<String> = stdlib::BUILTIN_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    reserved.extend(host.names().iter().map(|name| (*name).to_string()));
    reserved.extend(globals.iter().map(|(name, _)| name.clone()));
    let mut interp = Interpreter {
        limits,
        host,
        steps: 0,
        deadline,
        memory_used: 0,
        call_depth: 0,
        expr_depth: 0,
        loop_depth: 0,
        reserved,
    };
    let global_scope = Scope::root();
    for (name, value) in globals {
        interp.validate_value(&value, Span::new(1, 1))?;
        global_scope.define(&name, Rt::Value(value));
    }
    let mut last = Rt::Value(Value::Null);
    for stmt in stmts {
        let (flow, value) = interp.exec_stmt(stmt, &global_scope)?;
        if let Some(value) = value {
            last = value;
        }
        if let Flow::Return(returned) = flow {
            return returned.into_value(stmt.span);
        }
    }
    last.into_value(Span::new(1, 1))
}

fn runtime(span: Span, message: impl Into<String>) -> Error {
    Error::runtime(message, span.line, span.column)
}

fn limit_error(span: Span, message: impl Into<String>) -> Error {
    Error::limit(message, span.line, span.column)
}

impl Interpreter<'_> {
    // -- batas ----------------------------------------------------------

    fn tick(&mut self, span: Span) -> Result<(), Error> {
        self.steps = self.steps.saturating_add(1);
        if self.limits.max_steps > 0 && self.steps > self.limits.max_steps {
            return Err(limit_error(
                span,
                format!(
                    "batas langkah terlampaui (maksimum {} langkah)",
                    self.limits.max_steps
                ),
            ));
        }
        // Deadline diperiksa tiap 64 langkah (bukan 1024): satu langkah
        // bisa berupa operasi atas koleksi besar, jadi 1024 langkah
        // dapat jauh melewati timeout sebelum terdeteksi. Panggilan
        // host/builtin juga memeriksa sebelum dan sesudahnya.
        if self.steps.is_multiple_of(64) {
            self.check_deadline(span)?;
        }
        Ok(())
    }

    fn check_deadline(&self, span: Span) -> Result<(), Error> {
        if let Some(deadline) = self.deadline
            && Instant::now() >= deadline
        {
            return Err(limit_error(
                span,
                format!(
                    "batas waktu terlampaui (maksimum {} ms)",
                    self.limits.timeout_ms
                ),
            ));
        }
        Ok(())
    }

    fn charge(&mut self, bytes: usize, span: Span) -> Result<(), Error> {
        if self.limits.max_memory_bytes == 0 {
            return Ok(());
        }
        self.memory_used = self.memory_used.saturating_add(bytes);
        if self.memory_used > self.limits.max_memory_bytes {
            return Err(limit_error(
                span,
                format!(
                    "batas memori terlampaui (perkiraan alokasi melebihi {} byte)",
                    self.limits.max_memory_bytes
                ),
            ));
        }
        Ok(())
    }

    /// Bebankan perkiraan ukuran satu nilai yang baru dibuat/disalin
    /// skrip ke akuntansi memori, dan tolak nilai yang bersarang
    /// melewati `max_value_depth`.
    fn charge_value(&mut self, value: &Value, span: Span) -> Result<(), Error> {
        self.check_value_depth(value, span)?;
        self.charge(value.estimated_size(), span)
    }

    fn check_value_depth(&self, value: &Value, span: Span) -> Result<(), Error> {
        if self.limits.max_value_depth > 0 && value.depth() > self.limits.max_value_depth {
            return Err(limit_error(
                span,
                format!(
                    "nilai bersarang {} tingkat melebihi batas {} tingkat",
                    value.depth(),
                    self.limits.max_value_depth
                ),
            ));
        }
        Ok(())
    }

    /// Deklarasikan `name` di `scope` persis ini. Deklarasi ulang di
    /// scope yang sama dan pembayangan nama builtin/host/global
    /// ditolak: keduanya hampir selalu salah ketik, dan yang kedua
    /// akan diam-diam menelan panggilan host/builtin.
    fn define_checked(
        &self,
        scope: &Rc<Scope>,
        name: &str,
        value: Rt,
        span: Span,
    ) -> Result<(), Error> {
        if self.reserved.contains(name) {
            return Err(runtime(
                span,
                format!(
                    "'{name}' adalah nama builtin/host/global yang terpesan dan \
                     tidak dapat dideklarasikan ulang; pilih nama lain"
                ),
            ));
        }
        if scope.contains_local(name) {
            return Err(runtime(
                span,
                format!(
                    "'{name}' sudah dideklarasikan di scope ini; \
                     gunakan penugasan '{name} = ...' untuk mengubahnya"
                ),
            ));
        }
        scope.define(name, value);
        Ok(())
    }

    fn check_string_len(&self, len: usize, span: Span) -> Result<(), Error> {
        if self.limits.max_string_len > 0 && len > self.limits.max_string_len {
            return Err(limit_error(
                span,
                format!(
                    "string sepanjang {len} byte melebihi batas {} byte",
                    self.limits.max_string_len
                ),
            ));
        }
        Ok(())
    }

    fn check_collection_len(&self, len: usize, span: Span) -> Result<(), Error> {
        if self.limits.max_collection_len > 0 && len > self.limits.max_collection_len {
            return Err(limit_error(
                span,
                format!(
                    "koleksi berisi {len} elemen melebihi batas {} elemen",
                    self.limits.max_collection_len
                ),
            ));
        }
        Ok(())
    }

    /// Validasi nilai yang menyeberang dari luar (global, hasil
    /// builtin/host): panjang string/koleksi dan ukuran per nilai.
    fn validate_value(&self, value: &Value, span: Span) -> Result<(), Error> {
        self.check_value_depth(value, span)?;
        if value.contains_non_finite() {
            return Err(runtime(
                span,
                "nilai memuat angka non-finite (NaN/tak hingga), yang tidak \
                 dikenal bahasa ini",
            ));
        }
        let mut stack: Vec<&Value> = vec![value];
        while let Some(current) = stack.pop() {
            match current {
                Value::String(s) => self.check_string_len(s.len(), span)?,
                Value::List(items) => {
                    self.check_collection_len(items.len(), span)?;
                    stack.extend(items.iter());
                }
                Value::Map(map) => {
                    self.check_collection_len(map.len(), span)?;
                    stack.extend(map.values());
                }
                Value::Null | Value::Bool(_) | Value::Number(_) => {}
            }
        }
        if self.limits.max_memory_bytes > 0 && value.estimated_size() > self.limits.max_memory_bytes
        {
            return Err(limit_error(
                span,
                format!(
                    "nilai berukuran perkiraan {} byte melebihi batas memori {} byte",
                    value.estimated_size(),
                    self.limits.max_memory_bytes
                ),
            ));
        }
        Ok(())
    }

    // -- statement ------------------------------------------------------

    /// Jalankan statement; nilai kedua terisi hanya untuk statement
    /// ekspresi (dipakai sebagai hasil program di tingkat teratas).
    #[allow(clippy::too_many_lines)] // satu match per jenis statement, dibaca berurutan
    fn exec_stmt(&mut self, stmt: &Stmt, scope: &Rc<Scope>) -> Result<(Flow, Option<Rt>), Error> {
        self.tick(stmt.span)?;
        // Blok dan if meneruskan nilai statement ekspresi terakhir di
        // dalamnya, agar program yang berakhir dengan if/blok tetap
        // menghasilkan nilai.
        match &stmt.kind {
            StmtKind::Block(body) => return self.exec_block(body, scope),
            StmtKind::If {
                branches,
                else_body,
            } => {
                for (cond, body) in branches {
                    if self.eval(cond, scope)?.is_truthy() {
                        return self.exec_block(body, scope);
                    }
                }
                if let Some(body) = else_body {
                    return self.exec_block(body, scope);
                }
                return Ok((Flow::Normal, None));
            }
            _ => {}
        }
        let flow = match &stmt.kind {
            StmtKind::Let { name, init } => {
                let value = match init {
                    Some(expr) => self.eval(expr, scope)?,
                    None => Rt::Value(Value::Null),
                };
                self.define_checked(scope, name, value, stmt.span)?;
                Flow::Normal
            }
            StmtKind::Assign { target, op, value } => {
                // Jalur target (termasuk ekspresi indeksnya) dievaluasi
                // tepat sekali, lalu dipakai untuk membaca nilai lama
                // (penugasan majemuk) dan menulis nilai baru. Dulu
                // `a[f()] += 1` memanggil f() dua kali.
                let place = self.resolve_target(target, scope)?;
                let new_value = match op {
                    None => self.eval(value, scope)?,
                    Some(op) => {
                        let current = self.read_target(&place, scope, target.span)?;
                        let rhs = self.eval(value, scope)?;
                        self.apply_binary(*op, current, rhs, stmt.span)?
                    }
                };
                self.write_target(&place, new_value, scope, target.span)?;
                Flow::Normal
            }
            StmtKind::FnDecl(def) => {
                let name = def.name.clone().expect("deklarasi fungsi selalu bernama");
                self.check_params(&def.params, stmt.span)?;
                let func = Function {
                    name: Some(name.clone()),
                    params: def.params.clone(),
                    body: def.body.clone(),
                    captured: scope.clone(),
                };
                // Definisikan sebelum badan berjalan agar rekursi
                // menemukan namanya di scope tangkapan.
                self.define_checked(scope, &name, Rt::Function(Rc::new(func)), stmt.span)?;
                Flow::Normal
            }
            // Sudah ditangani di atas sebelum match ini.
            StmtKind::If { .. } => Flow::Normal,
            StmtKind::While { cond, body } => {
                let mut result = Flow::Normal;
                loop {
                    self.tick(stmt.span)?;
                    if !self.eval(cond, scope)?.is_truthy() {
                        break;
                    }
                    match self.exec_loop_body(body, scope)? {
                        Flow::Break => break,
                        Flow::Return(value) => {
                            result = Flow::Return(value);
                            break;
                        }
                        Flow::Normal | Flow::Continue => {}
                    }
                }
                result
            }
            StmtKind::For {
                var,
                iterable,
                body,
            } => {
                if self.reserved.contains(var) {
                    return Err(runtime(
                        stmt.span,
                        format!(
                            "'{var}' adalah nama builtin/host/global yang terpesan \
                             dan tidak dapat menjadi variabel 'for'"
                        ),
                    ));
                }
                let iterable = self.eval(iterable, scope)?;
                let items = self.iterable_items(iterable, stmt.span)?;
                let mut result = Flow::Normal;
                for item in items {
                    self.tick(stmt.span)?;
                    let iter_scope = Scope::child(scope);
                    iter_scope.define(var, item);
                    // Badan berjalan di scope anak agar `let` di badan
                    // boleh membayangi variabel loop tanpa deklarasi
                    // ulang di scope yang sama.
                    let body_scope = Scope::child(&iter_scope);
                    match self.exec_loop_body_in(body, &body_scope)? {
                        Flow::Break => break,
                        Flow::Return(value) => {
                            result = Flow::Return(value);
                            break;
                        }
                        Flow::Normal | Flow::Continue => {}
                    }
                }
                result
            }
            StmtKind::Return(value) => {
                let value = match value {
                    Some(expr) => self.eval(expr, scope)?,
                    None => Rt::Value(Value::Null),
                };
                Flow::Return(value)
            }
            StmtKind::Break => {
                if self.loop_depth == 0 {
                    return Err(runtime(stmt.span, "'break' di luar loop"));
                }
                Flow::Break
            }
            StmtKind::Continue => {
                if self.loop_depth == 0 {
                    return Err(runtime(stmt.span, "'continue' di luar loop"));
                }
                Flow::Continue
            }
            // Sudah ditangani di atas sebelum match ini.
            StmtKind::Block(_) => Flow::Normal,
            StmtKind::Expr(expr) => {
                let value = self.eval(expr, scope)?;
                return Ok((Flow::Normal, Some(value)));
            }
        };
        Ok((flow, None))
    }

    fn exec_block(
        &mut self,
        stmts: &[Stmt],
        parent: &Rc<Scope>,
    ) -> Result<(Flow, Option<Rt>), Error> {
        let scope = Scope::child(parent);
        self.exec_stmts(stmts, &scope)
    }

    /// Jalankan rangkaian statement; nilai kedua adalah nilai statement
    /// ekspresi/blok/if terakhir yang menghasilkan nilai.
    fn exec_stmts(
        &mut self,
        stmts: &[Stmt],
        scope: &Rc<Scope>,
    ) -> Result<(Flow, Option<Rt>), Error> {
        let mut last = None;
        for stmt in stmts {
            let (flow, value) = self.exec_stmt(stmt, scope)?;
            if value.is_some() {
                last = value;
            }
            match flow {
                Flow::Normal => {}
                other => return Ok((other, last)),
            }
        }
        Ok((Flow::Normal, last))
    }

    fn exec_loop_body(&mut self, stmts: &[Stmt], parent: &Rc<Scope>) -> Result<Flow, Error> {
        let scope = Scope::child(parent);
        self.exec_loop_body_in(stmts, &scope)
    }

    fn exec_loop_body_in(&mut self, stmts: &[Stmt], scope: &Rc<Scope>) -> Result<Flow, Error> {
        self.loop_depth += 1;
        let result = self.exec_stmts(stmts, scope);
        self.loop_depth -= 1;
        result.map(|(flow, _)| flow)
    }

    fn iterable_items(&mut self, value: Rt, span: Span) -> Result<Vec<Rt>, Error> {
        match value {
            Rt::Value(Value::List(items)) => Ok(items.into_iter().map(Rt::Value).collect()),
            Rt::Value(Value::Map(map)) => {
                // Kunci disalin menjadi string baru: bebankan.
                let key_bytes: usize = map.keys().map(|key| key.len() + 32).sum();
                self.charge(key_bytes, span)?;
                Ok(map
                    .into_keys()
                    .map(|key| Rt::Value(Value::String(key)))
                    .collect())
            }
            Rt::Value(Value::String(s)) => {
                // Satu string baru per karakter: bebankan perkiraan.
                self.charge(s.chars().count().saturating_mul(36), span)?;
                Ok(s.chars()
                    .map(|ch| Rt::Value(Value::String(ch.to_string())))
                    .collect())
            }
            other => Err(runtime(
                span,
                format!(
                    "'for' hanya dapat mengiterasi list, map (kuncinya), atau string, \
                     bukan {}",
                    other.type_name()
                ),
            )),
        }
    }

    // -- penugasan ------------------------------------------------------

    /// Parameter fungsi tidak boleh membayangi nama terpesan.
    fn check_params(&self, params: &[String], span: Span) -> Result<(), Error> {
        for param in params {
            if self.reserved.contains(param) {
                return Err(runtime(
                    span,
                    format!(
                        "'{param}' adalah nama builtin/host/global yang terpesan \
                         dan tidak dapat menjadi parameter"
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Selesaikan target baca/tulis berakar identifier: kumpulkan
    /// segmen member/indeks dan evaluasi ekspresi indeksnya tepat
    /// sekali, sebelum nilai lama dibaca atau nilai baru ditulis.
    /// `None` bila ekspresi bukan jalur berakar identifier.
    fn resolve_place(&mut self, target: &Expr, scope: &Rc<Scope>) -> Result<Option<Place>, Error> {
        enum Seg<'a> {
            Index(&'a Expr),
            Member(&'a str),
        }
        let mut segs: Vec<Seg<'_>> = Vec::new();
        let mut current = target;
        let root_name = loop {
            match &current.kind {
                ExprKind::Ident(name) => break name.clone(),
                ExprKind::Index { target, index } => {
                    segs.push(Seg::Index(index));
                    current = target;
                }
                ExprKind::Member { target, name } => {
                    segs.push(Seg::Member(name));
                    current = target;
                }
                _ => return Ok(None),
            }
        };
        // Akar harus ada sebelum indeks dievaluasi, agar efek samping
        // indeks tidak jalan untuk variabel yang tidak ada.
        if scope.find(&root_name).is_none() {
            return Err(runtime(
                target.span,
                format!("variabel '{root_name}' tidak ditemukan"),
            ));
        }
        segs.reverse();
        let mut keys: Vec<AssignKey> = Vec::with_capacity(segs.len());
        for seg in segs {
            keys.push(match seg {
                Seg::Index(expr) => {
                    AssignKey::Index(self.eval(expr, scope)?.into_value(expr.span)?)
                }
                Seg::Member(name) => AssignKey::Member(name.to_string()),
            });
        }
        Ok(Some(Place { root_name, keys }))
    }

    /// Seperti [`Interpreter::resolve_place`], tetapi untuk sisi kiri
    /// penugasan: bukan jalur berakar variabel adalah error.
    fn resolve_target(&mut self, target: &Expr, scope: &Rc<Scope>) -> Result<Place, Error> {
        self.resolve_place(target, scope)?.ok_or_else(|| {
            runtime(
                target.span,
                "sisi kiri penugasan harus variabel, indeks, atau member \
                 yang berakar pada variabel",
            )
        })
    }

    /// Baca nilai di `place` dengan meminjam akar: hanya daunnya yang
    /// disalin (dan dibebankan ke akuntansi memori), bukan seluruh
    /// struktur akarnya. Member/indeks pada `null` menghasilkan
    /// `null`, seperti kunci map yang tidak ada.
    fn read_target(&mut self, place: &Place, scope: &Rc<Scope>, span: Span) -> Result<Rt, Error> {
        let Some(owner) = scope.find(&place.root_name) else {
            return Err(runtime(
                span,
                format!("variabel '{}' tidak ditemukan", place.root_name),
            ));
        };
        let value = {
            let vars = owner.vars.borrow();
            match vars.get(&place.root_name) {
                Some(Rt::Value(root)) => read_path(root, &place.keys, span)?,
                Some(Rt::Function(func)) => {
                    if place.keys.is_empty() {
                        return Ok(Rt::Function(func.clone()));
                    }
                    return Err(runtime(
                        span,
                        format!("nilai bertipe function tidak memiliki member/indeks"),
                    ));
                }
                None => {
                    return Err(runtime(
                        span,
                        format!("variabel '{}' tidak ditemukan", place.root_name),
                    ));
                }
            }
        };
        self.charge_value(&value, span)?;
        Ok(Rt::Value(value))
    }

    /// Tulis `value` ke `place` yang sudah diselesaikan. Nama terpesan
    /// (builtin/host/global seperti `request`/`response`) tidak dapat
    /// ditugaskan: gunakan permukaan host (`set_url`, `set_header`,
    /// ...) untuk mengubah request.
    fn write_target(
        &mut self,
        place: &Place,
        value: Rt,
        scope: &Rc<Scope>,
        span: Span,
    ) -> Result<(), Error> {
        if self.reserved.contains(&place.root_name) {
            return Err(runtime(
                span,
                format!(
                    "'{}' adalah nama builtin/host/global yang terpesan dan \
                     tidak dapat ditugaskan",
                    place.root_name
                ),
            ));
        }
        let Some(owner) = scope.find(&place.root_name) else {
            return Err(runtime(
                span,
                format!(
                    "variabel '{}' belum dideklarasikan; \
                     gunakan 'let {} = ...' terlebih dahulu",
                    place.root_name, place.root_name
                ),
            ));
        };
        if place.keys.is_empty() {
            owner.define(&place.root_name, value);
            return Ok(());
        }
        let value = value.into_value(span)?;
        self.validate_value(&value, span)?;
        // Map perantara yang mungkin dibuat otomatis ikut dibebankan.
        self.charge(place.keys.len().saturating_mul(64), span)?;
        let limits = self.limits;
        let mut vars = owner.vars.borrow_mut();
        let Some(root) = vars.get_mut(&place.root_name) else {
            return Err(runtime(
                span,
                format!("variabel '{}' belum dideklarasikan", place.root_name),
            ));
        };
        let root_value = match root {
            Rt::Value(value) => value,
            Rt::Function(_) => {
                return Err(runtime(
                    span,
                    format!(
                        "'{}' adalah fungsi; membernya tidak dapat ditugaskan",
                        place.root_name
                    ),
                ));
            }
        };
        assign_into(root_value, &place.keys, value, span, &limits)?;
        // Penugasan bersarang dapat memperdalam akar melewati batas
        // (mis. `a[0] = a` berulang): periksa sesudahnya; skrip
        // berhenti dengan error batas ini.
        if limits.max_value_depth > 0 && root_value.depth() > limits.max_value_depth {
            return Err(limit_error(
                span,
                format!(
                    "nilai bersarang {} tingkat melebihi batas {} tingkat",
                    root_value.depth(),
                    limits.max_value_depth
                ),
            ));
        }
        Ok(())
    }

    // -- ekspresi -------------------------------------------------------

    fn eval(&mut self, expr: &Expr, scope: &Rc<Scope>) -> Result<Rt, Error> {
        self.tick(expr.span)?;
        self.expr_depth += 1;
        if self.expr_depth > MAX_EXPR_DEPTH {
            self.expr_depth -= 1;
            return Err(limit_error(expr.span, "ekspresi bersarang terlalu dalam"));
        }
        let result = self.eval_inner(expr, scope);
        self.expr_depth -= 1;
        result
    }

    fn eval_inner(&mut self, expr: &Expr, scope: &Rc<Scope>) -> Result<Rt, Error> {
        let span = expr.span;
        match &expr.kind {
            ExprKind::Null => Ok(Rt::Value(Value::Null)),
            ExprKind::Bool(b) => Ok(Rt::Value(Value::Bool(*b))),
            ExprKind::Number(n) => Ok(Rt::Value(Value::Number(*n))),
            ExprKind::String(s) => {
                self.check_string_len(s.len(), span)?;
                self.charge(s.len().saturating_add(32), span)?;
                Ok(Rt::Value(Value::String(s.clone())))
            }
            ExprKind::List(items) => {
                self.check_collection_len(items.len(), span)?;
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(self.eval(item, scope)?.into_value(item.span)?);
                }
                // Bebankan ukuran hasil utuh, bukan hanya overhead:
                // `[a, a]` menyalin a dua kali, dan penggandaan
                // berulang harus menabrak batas memori.
                let value = Value::List(values);
                self.charge_value(&value, span)?;
                Ok(Rt::Value(value))
            }
            ExprKind::Map(entries) => {
                self.check_collection_len(entries.len(), span)?;
                let mut map = std::collections::BTreeMap::new();
                for (key, value_expr) in entries {
                    self.check_string_len(key.len(), span)?;
                    let value = self.eval(value_expr, scope)?.into_value(value_expr.span)?;
                    map.insert(key.clone(), value);
                }
                let value = Value::Map(map);
                self.charge_value(&value, span)?;
                Ok(Rt::Value(value))
            }
            ExprKind::Ident(name) => {
                let place = Place {
                    root_name: name.clone(),
                    keys: Vec::new(),
                };
                self.read_target(&place, scope, span)
            }
            ExprKind::Unary(op, inner) => {
                let value = self.eval(inner, scope)?;
                match (op, value) {
                    (UnOp::Not, value) => Ok(Rt::Value(Value::Bool(!value.is_truthy()))),
                    (UnOp::Neg, Rt::Value(Value::Number(n))) => Ok(Rt::Value(Value::Number(-n))),
                    (UnOp::Pos, Rt::Value(Value::Number(n))) => Ok(Rt::Value(Value::Number(n))),
                    (op, value) => Err(runtime(
                        span,
                        format!(
                            "operator unary '{}' tidak mendukung tipe {}",
                            match op {
                                UnOp::Neg => "-",
                                UnOp::Not => "!",
                                UnOp::Pos => "+",
                            },
                            value.type_name()
                        ),
                    )),
                }
            }
            ExprKind::Binary(BinOp::And, left, right) => {
                if !self.eval(left, scope)?.is_truthy() {
                    return Ok(Rt::Value(Value::Bool(false)));
                }
                let right = self.eval(right, scope)?;
                Ok(Rt::Value(Value::Bool(right.is_truthy())))
            }
            ExprKind::Binary(BinOp::Or, left, right) => {
                if self.eval(left, scope)?.is_truthy() {
                    return Ok(Rt::Value(Value::Bool(true)));
                }
                let right = self.eval(right, scope)?;
                Ok(Rt::Value(Value::Bool(right.is_truthy())))
            }
            ExprKind::Binary(op, left, right) => {
                let left = self.eval(left, scope)?;
                let right = self.eval(right, scope)?;
                self.apply_binary(*op, left, right, span)
            }
            ExprKind::Index { .. } | ExprKind::Member { .. } => {
                // Jalur berakar identifier dibaca dengan meminjam akar
                // (hanya daun disalin); target umum dievaluasi dulu.
                if let Some(place) = self.resolve_place(expr, scope)? {
                    return self.read_target(&place, scope, span);
                }
                match &expr.kind {
                    ExprKind::Index { target, index } => {
                        let target = self.eval(target, scope)?;
                        let index = self.eval(index, scope)?;
                        let value = index_value(target, index, span)?;
                        if let Rt::Value(inner) = &value {
                            self.charge_value(inner, span)?;
                        }
                        Ok(value)
                    }
                    ExprKind::Member { target, name } => {
                        let target = self.eval(target, scope)?;
                        let value = member_value(target, name, span)?;
                        if let Rt::Value(inner) = &value {
                            self.charge_value(inner, span)?;
                        }
                        Ok(value)
                    }
                    _ => unreachable!("sudah dicocokkan di atas"),
                }
            }
            ExprKind::Fn(def) => {
                self.check_params(&def.params, span)?;
                Ok(Rt::Function(Rc::new(Function {
                    name: def.name.clone(),
                    params: def.params.clone(),
                    body: def.body.clone(),
                    captured: scope.clone(),
                })))
            }
            ExprKind::Call { callee, args } => self.eval_call(callee, args, scope, span),
        }
    }

    fn apply_binary(&mut self, op: BinOp, left: Rt, right: Rt, span: Span) -> Result<Rt, Error> {
        match op {
            BinOp::Eq => return Ok(Rt::Value(Value::Bool(rt_eq(&left, &right)))),
            BinOp::NotEq => return Ok(Rt::Value(Value::Bool(!rt_eq(&left, &right)))),
            BinOp::And | BinOp::Or => {
                // Jalur ekspresi menangani short-circuit; di sini hanya
                // untuk kelengkapan (penugasan majemuk tidak memakai ini).
                let result = if op == BinOp::And {
                    left.is_truthy() && right.is_truthy()
                } else {
                    left.is_truthy() || right.is_truthy()
                };
                return Ok(Rt::Value(Value::Bool(result)));
            }
            _ => {}
        }

        let (left, right) = match (left, right) {
            (Rt::Value(a), Rt::Value(b)) => (a, b),
            (a, b) => {
                return Err(runtime(
                    span,
                    format!(
                        "operator '{}' tidak mendukung tipe {} dan {}",
                        op.symbol(),
                        a.type_name(),
                        b.type_name()
                    ),
                ));
            }
        };

        match (op, left, right) {
            (BinOp::Add, Value::Number(a), Value::Number(b)) => finite_number(a + b, span),
            (BinOp::Add, Value::String(a), other) => {
                let suffix = self.display_for_concat(&other, span)?;
                self.concat_string(a, &suffix, span)
            }
            (BinOp::Add, other, Value::String(b)) => {
                let prefix = self.display_for_concat(&other, span)?;
                self.concat_string(prefix, &b, span)
            }
            (BinOp::Add, Value::List(mut a), Value::List(b)) => {
                self.check_collection_len(a.len() + b.len(), span)?;
                a.extend(b);
                let value = Value::List(a);
                self.charge_value(&value, span)?;
                Ok(Rt::Value(value))
            }
            (BinOp::Sub, Value::Number(a), Value::Number(b)) => finite_number(a - b, span),
            (BinOp::Mul, Value::Number(a), Value::Number(b)) => finite_number(a * b, span),
            (BinOp::Div, Value::Number(a), Value::Number(b)) => {
                if b == 0.0 {
                    Err(runtime(span, "pembagian dengan nol"))
                } else {
                    finite_number(a / b, span)
                }
            }
            (BinOp::Mod, Value::Number(a), Value::Number(b)) => {
                if b == 0.0 {
                    Err(runtime(span, "modulo dengan nol"))
                } else {
                    finite_number(a % b, span)
                }
            }
            (BinOp::Lt, Value::Number(a), Value::Number(b)) => Ok(Rt::Value(Value::Bool(a < b))),
            (BinOp::LtEq, Value::Number(a), Value::Number(b)) => Ok(Rt::Value(Value::Bool(a <= b))),
            (BinOp::Gt, Value::Number(a), Value::Number(b)) => Ok(Rt::Value(Value::Bool(a > b))),
            (BinOp::GtEq, Value::Number(a), Value::Number(b)) => Ok(Rt::Value(Value::Bool(a >= b))),
            (BinOp::Lt, Value::String(a), Value::String(b)) => Ok(Rt::Value(Value::Bool(a < b))),
            (BinOp::LtEq, Value::String(a), Value::String(b)) => Ok(Rt::Value(Value::Bool(a <= b))),
            (BinOp::Gt, Value::String(a), Value::String(b)) => Ok(Rt::Value(Value::Bool(a > b))),
            (BinOp::GtEq, Value::String(a), Value::String(b)) => Ok(Rt::Value(Value::Bool(a >= b))),
            (_, a, b) => Err(runtime(
                span,
                format!(
                    "operator '{}' tidak mendukung tipe {} dan {}",
                    op.symbol(),
                    a.type_name(),
                    b.type_name()
                ),
            )),
        }
    }

    /// Render nilai untuk penggabungan string, dengan ukuran
    /// diperiksa sebelum display besar dialokasikan: nilai yang
    /// perkiraan ukurannya saja sudah melewati batas string tidak
    /// akan pernah muat sesudah dirender.
    fn display_for_concat(&self, value: &Value, span: Span) -> Result<String, Error> {
        if self.limits.max_string_len > 0
            && !matches!(value, Value::String(_))
            && value.estimated_size() > self.limits.max_string_len
        {
            return Err(limit_error(
                span,
                format!(
                    "nilai berukuran perkiraan {} byte terlalu besar untuk \
                     digabung menjadi string (batas {} byte)",
                    value.estimated_size(),
                    self.limits.max_string_len
                ),
            ));
        }
        Ok(value.display())
    }

    fn concat_string(&mut self, mut left: String, right: &str, span: Span) -> Result<Rt, Error> {
        self.check_string_len(left.len() + right.len(), span)?;
        left.push_str(right);
        self.charge(left.len().saturating_add(32), span)?;
        Ok(Rt::Value(Value::String(left)))
    }

    // -- panggilan ------------------------------------------------------

    fn eval_call(
        &mut self,
        callee: &Expr,
        arg_exprs: &[Expr],
        scope: &Rc<Scope>,
        span: Span,
    ) -> Result<Rt, Error> {
        // Identifier yang terikat: fungsi pengguna menang atas
        // builtin/host; variabel bukan fungsi adalah error, bukan
        // jatuh ke host.
        if let ExprKind::Ident(name) = &callee.kind {
            if scope.is_function(name) {
                let Some(Rt::Function(func)) = scope.lookup(name) else {
                    unreachable!("baru diperiksa fungsi");
                };
                return self.call_user(&func, arg_exprs, scope, span);
            }
            if let Some(type_name) = scope.bound_type_name(name) {
                return Err(runtime(
                    span,
                    format!("'{name}' bukan fungsi (tipe {type_name})"),
                ));
            }
            return self.call_named(name, arg_exprs, scope, span);
        }

        // Rantai member/indeks string dari identifier diteruskan sebagai
        // nama bertitik ke builtin lalu host, mis. `obj.metode(...)`
        // menjadi `"obj.metode"`, kecuali akarnya fungsi pengguna.
        if let Some(dotted) = dotted_name(callee) {
            let root = dotted.split('.').next().unwrap_or_default();
            let root_is_function = scope.is_function(root);
            if !root_is_function {
                return self.call_named(&dotted, arg_exprs, scope, span);
            }
        }

        // Callee umum: hasil panggilan lain, ekspresi fn, dan sebagainya.
        match self.eval(callee, scope)? {
            Rt::Function(func) => self.call_user(&func, arg_exprs, scope, span),
            Rt::Value(value) => Err(runtime(
                span,
                format!("nilai bertipe {} tidak dapat dipanggil", value.type_name()),
            )),
        }
    }

    /// Panggilan bernama: builtin dulu, lalu host.
    fn call_named(
        &mut self,
        name: &str,
        arg_exprs: &[Expr],
        scope: &Rc<Scope>,
        span: Span,
    ) -> Result<Rt, Error> {
        self.tick(span)?;
        let mut args: Vec<Value> = Vec::with_capacity(arg_exprs.len());
        for arg in arg_exprs {
            args.push(self.eval(arg, scope)?.into_value(arg.span)?);
        }
        // Timeout melintasi host/builtin: periksa sebelum panggilan,
        // beri tahu host deadline-nya agar operasi memblokirnya
        // (sleep, send_request) menjepit diri ke sisa waktu, lalu
        // periksa lagi sesudahnya — panggilan yang melewati deadline
        // adalah error batas, bukan hasil yang diterima diam-diam.
        self.check_deadline(span)?;
        let result = match stdlib::call_builtin_with_limits(name, &args, &self.limits) {
            Some(result) => result,
            None => {
                self.host.set_deadline(self.deadline);
                self.host.call(name, &args)
            }
        };
        self.check_deadline(span)?;
        let value = result.map_err(|err| err.with_position_if_missing(span.line, span.column))?;
        self.validate_value(&value, span)?;
        self.charge_value(&value, span)?;
        Ok(Rt::Value(value))
    }

    fn call_user(
        &mut self,
        func: &Rc<Function>,
        arg_exprs: &[Expr],
        scope: &Rc<Scope>,
        span: Span,
    ) -> Result<Rt, Error> {
        self.tick(span)?;
        if arg_exprs.len() != func.params.len() {
            let name = func.name.as_deref().unwrap_or("<anonim>");
            return Err(runtime(
                span,
                format!(
                    "fungsi '{name}' menerima {} argumen, diberikan {}",
                    func.params.len(),
                    arg_exprs.len()
                ),
            ));
        }
        let mut args: Vec<Rt> = Vec::with_capacity(arg_exprs.len());
        for arg in arg_exprs {
            args.push(self.eval(arg, scope)?);
        }

        let depth_limit = if self.limits.max_call_depth == 0 {
            HARD_MAX_CALL_DEPTH
        } else {
            self.limits.max_call_depth.min(HARD_MAX_CALL_DEPTH)
        };
        if self.call_depth >= depth_limit {
            return Err(limit_error(
                span,
                format!("kedalaman panggilan fungsi melebihi batas {depth_limit}"),
            ));
        }

        let call_scope = Scope::child(&func.captured);
        for (param, arg) in func.params.iter().zip(args) {
            call_scope.define(param, arg);
        }

        self.call_depth += 1;
        let saved_loop_depth = self.loop_depth;
        self.loop_depth = 0;
        // Badan di scope anak agar `let` di badan boleh membayangi
        // parameter; penugasan ke parameter tetap menemukan scope
        // parameter di induknya.
        let body_scope = Scope::child(&call_scope);
        let result = self.exec_stmts(&func.body, &body_scope);
        self.loop_depth = saved_loop_depth;
        self.call_depth -= 1;

        match result?.0 {
            Flow::Return(value) => Ok(value),
            Flow::Normal => Ok(Rt::Value(Value::Null)),
            // break/continue di dalam fungsi tanpa loop sudah ditolak
            // saat statement-nya jalan; ini hanya pengaman.
            Flow::Break | Flow::Continue => Err(runtime(span, "'break'/'continue' di luar loop")),
        }
    }
}

/// Nama bertitik untuk callee berbentuk `a.b.c` atau `a["b"].c`.
fn dotted_name(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::Ident(name) => Some(name.clone()),
        ExprKind::Member { target, name } => {
            let mut base = dotted_name(target)?;
            base.push('.');
            base.push_str(name);
            Some(base)
        }
        ExprKind::Index { target, index } => {
            if let ExprKind::String(key) = &index.kind {
                let mut base = dotted_name(target)?;
                base.push('.');
                base.push_str(key);
                Some(base)
            } else {
                None
            }
        }
        _ => None,
    }
}

// Cast aman: indeks diperiksa berhingga/bulat dan dijepit ke rentang
// koleksi sebelum diubah ke usize.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]
fn resolve_index(len: usize, index: f64, span: Span, allow_end: bool) -> Result<usize, Error> {
    if !index.is_finite() || index.fract() != 0.0 {
        return Err(runtime(
            span,
            format!("indeks harus bilangan bulat, diberikan {index}"),
        ));
    }
    let mut idx = index as i64;
    if idx < 0 {
        idx += len as i64;
    }
    let upper = if allow_end {
        len
    } else {
        len.saturating_sub(1)
    };
    if idx < 0 || idx as usize > upper || (!allow_end && len == 0) {
        return Err(runtime(
            span,
            format!("indeks {index} di luar jangkauan koleksi sepanjang {len}"),
        ));
    }
    Ok(idx as usize)
}

/// Hasil aritmetika: kebijakan angka non-finite bahasa ini adalah
/// error runtime, bukan `inf`/`NaN` yang menyebar diam-diam (sama
/// seperti pembagian dengan nol).
fn finite_number(value: f64, span: Span) -> Result<Rt, Error> {
    if value.is_finite() {
        Ok(Rt::Value(Value::Number(value)))
    } else {
        Err(runtime(
            span,
            "hasil operasi di luar rentang angka berhingga",
        ))
    }
}

/// Baca daun jalur `keys` dari `root` dengan meminjam: hanya daun
/// yang disalin. Member/indeks pada `null` dan kunci map yang tidak
/// ada menghasilkan `null` (sesuai dokumentasi), bukan error.
/// Rekursi sedalam jalur (rantai parser dibatasi), agar hasil
/// perantara milik sendiri (`length`, karakter string) tetap bisa
/// dilanjutkan segmen berikutnya.
fn read_path(root: &Value, keys: &[AssignKey], span: Span) -> Result<Value, Error> {
    let Some((key, rest)) = keys.split_first() else {
        return Ok(root.clone());
    };
    match (root, key) {
        (Value::Null, _) => Ok(Value::Null),
        (Value::Map(map), AssignKey::Member(name)) => match map.get(name) {
            Some(next) => read_path(next, rest, span),
            None => Ok(Value::Null),
        },
        (Value::Map(map), AssignKey::Index(Value::String(name))) => match map.get(name) {
            Some(next) => read_path(next, rest, span),
            None => Ok(Value::Null),
        },
        (Value::List(items), AssignKey::Member(name)) if name == "length" || name == "len" => {
            read_path(&Value::Number(items.len() as f64), rest, span)
        }
        (Value::String(text), AssignKey::Member(name)) if name == "length" || name == "len" => {
            read_path(&Value::Number(text.chars().count() as f64), rest, span)
        }
        (Value::List(items), AssignKey::Index(Value::String(name)))
            if name == "length" || name == "len" =>
        {
            read_path(&Value::Number(items.len() as f64), rest, span)
        }
        (Value::String(text), AssignKey::Index(Value::String(name)))
            if name == "length" || name == "len" =>
        {
            read_path(&Value::Number(text.chars().count() as f64), rest, span)
        }
        (Value::List(items), AssignKey::Index(Value::Number(n))) => {
            let idx = resolve_index(items.len(), *n, span, false)?;
            read_path(&items[idx], rest, span)
        }
        (Value::String(text), AssignKey::Index(Value::Number(n))) => {
            let count = text.chars().count();
            let idx = resolve_index(count, *n, span, false)?;
            let ch = text.chars().nth(idx).expect("indeks terverifikasi");
            read_path(&Value::String(ch.to_string()), rest, span)
        }
        (other, key) => Err(runtime(
            span,
            format!(
                "nilai bertipe {} tidak dapat diakses dengan {}",
                other.type_name(),
                match key {
                    AssignKey::Member(name) => format!("member '{name}'"),
                    AssignKey::Index(index) => format!("indeks bertipe {}", index.type_name()),
                }
            ),
        )),
    }
}

fn index_value(target: Rt, index: Rt, span: Span) -> Result<Rt, Error> {
    match (target, index) {
        // Indeks pada null menghasilkan null, seperti kunci hilang.
        (Rt::Value(Value::Null), _) => Ok(Rt::Value(Value::Null)),
        (Rt::Value(Value::List(items)), Rt::Value(Value::Number(n))) => {
            let idx = resolve_index(items.len(), n, span, false)?;
            Ok(Rt::Value(items[idx].clone()))
        }
        (Rt::Value(Value::Map(map)), Rt::Value(Value::String(key))) => {
            Ok(Rt::Value(map.get(&key).cloned().unwrap_or(Value::Null)))
        }
        (Rt::Value(Value::String(s)), Rt::Value(Value::Number(n))) => {
            let count = s.chars().count();
            let idx = resolve_index(count, n, span, false)?;
            let ch = s.chars().nth(idx).expect("indeks terverifikasi");
            Ok(Rt::Value(Value::String(ch.to_string())))
        }
        (Rt::Value(Value::String(s)), Rt::Value(Value::String(key)))
            if key == "length" || key == "len" =>
        {
            Ok(Rt::Value(Value::Number(s.chars().count() as f64)))
        }
        (Rt::Value(Value::List(items)), Rt::Value(Value::String(key)))
            if key == "length" || key == "len" =>
        {
            Ok(Rt::Value(Value::Number(items.len() as f64)))
        }
        (target, index) => Err(runtime(
            span,
            format!(
                "nilai bertipe {} tidak dapat diindeks dengan {}",
                target.type_name(),
                index.type_name()
            ),
        )),
    }
}

fn member_value(target: Rt, name: &str, span: Span) -> Result<Rt, Error> {
    match target {
        // Member pada null menghasilkan null, seperti kunci hilang:
        // `response` null di fase pre-request, jadi
        // `response.status` membaca null, bukan error.
        Rt::Value(Value::Null) => Ok(Rt::Value(Value::Null)),
        Rt::Value(Value::Map(map)) => Ok(Rt::Value(map.get(name).cloned().unwrap_or(Value::Null))),
        Rt::Value(Value::List(items)) if name == "length" || name == "len" => {
            Ok(Rt::Value(Value::Number(items.len() as f64)))
        }
        Rt::Value(Value::String(s)) if name == "length" || name == "len" => {
            Ok(Rt::Value(Value::Number(s.chars().count() as f64)))
        }
        other => Err(runtime(
            span,
            format!(
                "nilai bertipe {} tidak memiliki member '{name}'",
                other.type_name()
            ),
        )),
    }
}

/// Tulis `value` ke dalam `root` mengikuti `keys`. Map perantara yang
/// belum ada (atau `null`) dibuat otomatis; indeks list harus sudah ada,
/// kecuali posisi terakhir boleh tepat di ujung (menambah elemen).
fn assign_into(
    root: &mut Value,
    keys: &[impl KeyLike],
    value: Value,
    span: Span,
    limits: &Limits,
) -> Result<(), Error> {
    let (first, rest) = keys.split_first().expect("kunci tidak kosong");
    if rest.is_empty() {
        return assign_leaf(root, first, value, span, limits);
    }
    // Turun satu tingkat, buat map perantara bila perlu.
    if matches!(root, Value::Null) {
        *root = Value::Map(std::collections::BTreeMap::new());
    }
    match root {
        Value::Map(map) => {
            let key = first.as_map_key(span)?;
            if !map.contains_key(&key) {
                check_len(map.len() + 1, span, limits)?;
            }
            let entry = map
                .entry(key)
                .or_insert_with(|| Value::Map(std::collections::BTreeMap::new()));
            assign_into(entry, rest, value, span, limits)
        }
        Value::List(items) => {
            let idx = first.as_list_index(items.len(), span, false)?;
            assign_into(&mut items[idx], rest, value, span, limits)
        }
        other => Err(runtime(
            span,
            format!(
                "tidak dapat menugaskan member/indeks pada nilai bertipe {}",
                other.type_name()
            ),
        )),
    }
}

fn assign_leaf(
    root: &mut Value,
    key: &impl KeyLike,
    value: Value,
    span: Span,
    limits: &Limits,
) -> Result<(), Error> {
    if matches!(root, Value::Null) {
        *root = Value::Map(std::collections::BTreeMap::new());
    }
    match root {
        Value::Map(map) => {
            let key = key.as_map_key(span)?;
            if !map.contains_key(&key) {
                check_len(map.len() + 1, span, limits)?;
            }
            map.insert(key, value);
            Ok(())
        }
        Value::List(items) => {
            let idx = key.as_list_index(items.len(), span, true)?;
            if idx == items.len() {
                check_len(items.len() + 1, span, limits)?;
                items.push(value);
            } else {
                items[idx] = value;
            }
            Ok(())
        }
        Value::String(_) => Err(runtime(span, "string tidak dapat diubah per indeks")),
        other => Err(runtime(
            span,
            format!(
                "tidak dapat menugaskan member/indeks pada nilai bertipe {}",
                other.type_name()
            ),
        )),
    }
}

fn check_len(len: usize, span: Span, limits: &Limits) -> Result<(), Error> {
    if limits.max_collection_len > 0 && len > limits.max_collection_len {
        return Err(limit_error(
            span,
            format!(
                "koleksi berisi {len} elemen melebihi batas {} elemen",
                limits.max_collection_len
            ),
        ));
    }
    Ok(())
}

/// Jalur baca/tulis berakar identifier yang segmennya sudah
/// dievaluasi tepat sekali.
struct Place {
    root_name: String,
    keys: Vec<AssignKey>,
}

/// Satu segmen jalur penugasan yang sudah dievaluasi.
enum AssignKey {
    Index(Value),
    Member(String),
}

trait KeyLike {
    fn as_map_key(&self, span: Span) -> Result<String, Error>;
    fn as_list_index(&self, len: usize, span: Span, allow_end: bool) -> Result<usize, Error>;
}

impl KeyLike for AssignKey {
    fn as_map_key(&self, span: Span) -> Result<String, Error> {
        match self {
            AssignKey::Member(name) => Ok(name.clone()),
            AssignKey::Index(Value::String(key)) => Ok(key.clone()),
            AssignKey::Index(other) => Err(runtime(
                span,
                format!("kunci map harus string, diberikan {}", other.type_name()),
            )),
        }
    }

    fn as_list_index(&self, len: usize, span: Span, allow_end: bool) -> Result<usize, Error> {
        match self {
            AssignKey::Index(Value::Number(n)) => resolve_index(len, *n, span, allow_end),
            AssignKey::Index(other) => Err(runtime(
                span,
                format!("indeks list harus number, diberikan {}", other.type_name()),
            )),
            AssignKey::Member(name) => Err(runtime(
                span,
                format!("list tidak memiliki member '{name}' yang dapat ditugaskan"),
            )),
        }
    }
}
