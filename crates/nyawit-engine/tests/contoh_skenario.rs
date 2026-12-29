//! Tes integrasi contoh untuk nyawit-engine, memakai API publik saja.
//!
//! API final yang dipakai di sini: `Engine::new(Limits::default())`,
//! `engine.run(source, globals, &mut host) -> Result<Value, Error>`
//! dengan `globals: Vec<(String, Value)>`, dan trait `Host` satu metode
//! `call(&mut self, name: &str, args: &[Value]) -> Result<Value, Error>`.
//! Panggilan bernama yang bukan fungsi pengguna dan bukan builtin
//! diteruskan ke `Host::call` apa adanya (termasuk nama bertitik
//! `obj.metode`); host contoh di bawah yang memutuskan arti
//! `get_var`/`set_var`/`test`/`print`/`log` (dan alias lama
//! `env`/`set_env`), persis seperti lapisan integrasi aplikasi.
//! Semantik bahasa yang dites adalah kontrak di `../README.md`.

use std::collections::BTreeMap;

use nyawit_engine::{Engine, Error, Host, Limits, Value};

#[derive(Default)]
struct HostUji {
    variabel: BTreeMap<String, Value>,
    hasil_test: Vec<(String, bool)>,
    log: Vec<String>,
}

impl Host for HostUji {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, Error> {
        // Nama yang dikenal host contoh ini; sisanya error host,
        // seperti aplikasi menolak fungsi di luar permukaannya.
        let nama_var = |args: &[Value]| match args.first() {
            Some(Value::String(nama)) => Ok(nama.clone()),
            _ => Err(Error::host(format!("{name} butuh nama string"))),
        };
        match name {
            "get_var" | "env" => Ok(self
                .variabel
                .get(&nama_var(args)?)
                .cloned()
                .unwrap_or(Value::Null)),
            "set_var" | "set_env" => {
                let nilai = args.get(1).cloned().unwrap_or(Value::Null);
                self.variabel.insert(nama_var(args)?, nilai);
                Ok(Value::Null)
            }
            "test" => {
                let nama = nama_var(args)?;
                let lulus = matches!(args.get(1), Some(Value::Bool(true)));
                self.hasil_test.push((nama, lulus));
                Ok(Value::Bool(lulus))
            }
            // print/log bukan builtin engine: keduanya sampai ke host,
            // yang mencatatnya (di aplikasi: tab Console).
            "print" | "log" => {
                let baris = args
                    .iter()
                    .map(Value::display)
                    .collect::<Vec<_>>()
                    .join(" ");
                self.log.push(baris);
                Ok(Value::Null)
            }
            lain => Err(Error::host(format!("fungsi '{lain}' tidak dikenal"))),
        }
    }
}

/// Jalankan script dengan batas default dan tanpa global.
fn jalankan(source: &str, host: &mut HostUji) -> Result<Value, nyawit_engine::Error> {
    jalankan_dengan(Engine::new(Limits::default()), source, Vec::new(), host)
}

/// Jalankan script dengan engine dan global tertentu.
fn jalankan_dengan(
    engine: Engine,
    source: &str,
    globals: Vec<(String, Value)>,
    host: &mut HostUji,
) -> Result<Value, nyawit_engine::Error> {
    engine.run(source, globals, host)
}

/// Global `response` seperti yang disuntikkan aplikasi: status + body teks.
fn global_response(status: u16, body: &str) -> Vec<(String, Value)> {
    vec![(
        "response".to_string(),
        Value::Map(BTreeMap::from([
            ("status".to_string(), Value::Number(f64::from(status))),
            ("body".to_string(), Value::String(body.to_string())),
        ])),
    )]
}

fn angka(nilai: &Value) -> f64 {
    match nilai {
        Value::Number(n) => *n,
        lain => panic!("diharapkan number, dapat {lain:?}"),
    }
}

fn teks(nilai: &Value) -> &str {
    match nilai {
        Value::String(s) => s,
        lain => panic!("diharapkan string, dapat {lain:?}"),
    }
}

// ---------------------------------------------------------------------------
// Bahasa dasar: aritmetika, kondisi, loop, fungsi
// ---------------------------------------------------------------------------

#[test]
fn aritmetika_dan_presedensi() {
    let mut host = HostUji::default();
    let hasil = jalankan("2 + 3 * 4 - (10 / 2) + 7 % 3", &mut host).unwrap();
    assert_eq!(angka(&hasil), 10.0);

    let hasil = jalankan("let x = -5; x * x", &mut host).unwrap();
    assert_eq!(angka(&hasil), 25.0);
}

#[test]
fn kondisi_if_else_if_else() {
    let mut host = HostUji::default();
    let sumber = r#"
        fn golongan(status) {
            if status >= 200 && status < 300 {
                return "ok";
            } else if status == 404 {
                return "tidak ada";
            } else {
                return "gagal";
            }
        }
        golongan(201) + "/" + golongan(404) + "/" + golongan(500)
    "#;
    let hasil = jalankan(sumber, &mut host).unwrap();
    assert_eq!(teks(&hasil), "ok/tidak ada/gagal");
}

#[test]
fn loop_while_for_dan_break_continue() {
    let mut host = HostUji::default();
    let sumber = r#"
        let total = 0;
        let i = 0;
        while i < 10 {
            i = i + 1;
            if i == 3 {
                continue;
            }
            if i > 6 {
                break;
            }
            total = total + i;
        }
        for n in range(5) {
            total = total + n;
        }
        for kata in ["a", "b", "c"] {
            total = total + len(kata);
        }
        total
    "#;
    // while: 1+2+4+5+6 = 18; range: 0+1+2+3+4 = 10; kata: 3 -> 31
    let hasil = jalankan(sumber, &mut host).unwrap();
    assert_eq!(angka(&hasil), 31.0);
}

#[test]
fn fungsi_rekursi_dan_scope() {
    let mut host = HostUji::default();
    let sumber = r#"
        fn faktorial(n) {
            if n <= 1 {
                return 1;
            }
            return n * faktorial(n - 1);
        }
        let x = 10;
        if true {
            let x = 99;
        }
        faktorial(5) + x
    "#;
    // 120 + 10: x di dalam blok tidak menimpa x di luar.
    let hasil = jalankan(sumber, &mut host).unwrap();
    assert_eq!(angka(&hasil), 130.0);
}

#[test]
fn string_array_object_dan_indeks() {
    let mut host = HostUji::default();
    let sumber = r#"
        let data = { nama: "sari", tags: ["admin", "aktif"], umur: 30 };
        assert_eq(data.tags[0], "admin");
        assert(contains(data.tags, "aktif"));
        assert(data.alamat == null);
        data.nama + ":" + str(len(data.tags)) + ":" + type_of(data)
    "#;
    let hasil = jalankan(sumber, &mut host).unwrap();
    assert_eq!(teks(&hasil), "sari:2:map");
    // Indeks list di luar jangkauan adalah error (bukan null); hanya
    // field map yang tidak ada yang membaca null.
    assert!(jalankan("let a = [1]; a[99]", &mut host).is_err());
}

// ---------------------------------------------------------------------------
// Skenario API: ekstrak token dari JSON, assert status, set var
// ---------------------------------------------------------------------------

#[test]
fn ekstrak_token_dari_json_dan_set_var() {
    let mut host = HostUji::default();
    let globals = global_response(200, r#"{"token":"abc-123","user":{"id":7}}"#);
    let sumber = r#"
        assert(response.status == 200, "status harus 200");
        let data = json_parse(response.body);
        assert(data.token != null, "respons harus punya token");
        set_var("token", data.token);
        set_var("user_id", json_get(data, "user.id"));
        test("punya token", data.token != null);
        data.token
    "#;
    let hasil =
        jalankan_dengan(Engine::new(Limits::default()), sumber, globals, &mut host).unwrap();
    assert_eq!(teks(&hasil), "abc-123");
    assert_eq!(
        host.variabel.get("token"),
        Some(&Value::String("abc-123".to_string()))
    );
    assert_eq!(host.variabel.get("user_id"), Some(&Value::Number(7.0)));
    assert_eq!(host.hasil_test, vec![("punya token".to_string(), true)]);
}

#[test]
fn skenario_register_login_booking() {
    // Satu host dipakai tiga run berurutan, seperti tiga request dalam
    // satu collection: variabel yang disimpan run sebelumnya terbaca
    // run berikutnya lewat get_var.
    let engine = Engine::new(Limits::default());
    let mut host = HostUji::default();

    // 1. Register.
    let sumber = r#"
        assert(response.status == 201, "register harus 201");
        let data = json_parse(response.body);
        assert(data.id != null, "respons register harus punya id");
        set_var("user_id", data.id);
        test("register berhasil", data.id != null);
    "#;
    jalankan_dengan(
        Engine::new(Limits::default()),
        sumber,
        global_response(201, r#"{"id":42,"nama":"sari"}"#),
        &mut host,
    )
    .unwrap();
    assert_eq!(host.variabel.get("user_id"), Some(&Value::Number(42.0)));

    // 2. Login: simpan token.
    let sumber = r#"
        assert(response.status == 200, "login harus 200");
        let data = json_parse(response.body);
        assert(data.token != null, "respons login harus punya token");
        set_var("token", data.token);
        print("token tersimpan untuk booking");
    "#;
    jalankan_dengan(
        Engine::new(Limits::default()),
        sumber,
        global_response(200, r#"{"token":"tok-xyz"}"#),
        &mut host,
    )
    .unwrap();
    assert_eq!(
        host.variabel.get("token"),
        Some(&Value::String("tok-xyz".to_string()))
    );
    // print() bukan builtin: ia sampai ke host sebagai log.
    assert_eq!(host.log, vec!["token tersimpan untuk booking".to_string()]);

    // 3. Booking: token dari login terbaca, status dan isi diperiksa.
    let sumber = r#"
        assert(get_var("token") == "tok-xyz", "token login harus terbaca");
        assert(get_var("user_id") == 42);
        assert(response.status == 201, "booking harus 201");
        let data = json_parse(response.body);
        assert_eq(data.status, "confirmed");
        set_var("booking_id", data.id);
        test("booking terkonfirmasi", data.id != null);
    "#;
    jalankan_dengan(
        engine,
        sumber,
        global_response(201, r#"{"id":"bk-1","status":"confirmed"}"#),
        &mut host,
    )
    .unwrap();
    assert_eq!(
        host.variabel.get("booking_id"),
        Some(&Value::String("bk-1".to_string()))
    );
    assert!(host.hasil_test.iter().all(|(_, lulus)| *lulus));
    assert_eq!(host.hasil_test.len(), 2);
}

#[test]
fn assert_gagal_menghentikan_script() {
    let mut host = HostUji::default();
    let globals = global_response(500, r#"{"error":"boom"}"#);
    let sumber = r#"
        assert(response.status == 200, "status harus 200");
        set_var("tidak_boleh_tersimpan", true);
    "#;
    let err =
        jalankan_dengan(Engine::new(Limits::default()), sumber, globals, &mut host).unwrap_err();
    assert!(
        err.message().contains("status harus 200"),
        "pesan assert harus terbawa: {err}"
    );
    assert!(!host.variabel.contains_key("tidak_boleh_tersimpan"));
}

// ---------------------------------------------------------------------------
// Batas sandbox
// ---------------------------------------------------------------------------

#[test]
fn batas_langkah_menghentikan_loop_tak_hingga() {
    let mut host = HostUji::default();
    let limits = Limits {
        max_steps: 1_000,
        ..Limits::default()
    };
    let err = jalankan_dengan(
        Engine::new(limits),
        "let i = 0; while true { i = i + 1; }",
        Vec::new(),
        &mut host,
    )
    .unwrap_err();
    let pesan = err.message().to_lowercase();
    assert!(
        pesan.contains("langkah") || pesan.contains("step"),
        "error harus menyebut batas langkah: {err}"
    );
}

#[test]
fn batas_kedalaman_menghentikan_rekursi_tak_hingga() {
    let mut host = HostUji::default();
    let limits = Limits {
        max_call_depth: 16,
        ..Limits::default()
    };
    let err = jalankan_dengan(
        Engine::new(limits),
        "fn putar(n) { return putar(n + 1); } putar(0)",
        Vec::new(),
        &mut host,
    )
    .unwrap_err();
    let pesan = err.message().to_lowercase();
    assert!(
        pesan.contains("kedalaman") || pesan.contains("depth") || pesan.contains("panggilan"),
        "error harus menyebut batas kedalaman panggilan: {err}"
    );
}

#[test]
fn sandbox_tidak_ada_builtin_file_atau_sistem() {
    // Nama-nama ini tidak boleh ada: memanggilnya error, bukan diam-diam
    // jalan. Inilah permukaan sandbox yang dijanjikan README.
    for sumber in [
        r#"read_file("/etc/passwd")"#,
        r#"open("/etc/passwd")"#,
        r#"write_file("x", "y")"#,
        r#"exec("ls")"#,
        r#"system("ls")"#,
        r#"eval("1 + 1")"#,
        r#"import("os")"#,
        r#"require("fs")"#,
        r#"getenv("HOME")"#,
    ] {
        let mut host = HostUji::default();
        assert!(
            jalankan(sumber, &mut host).is_err(),
            "script sandbox harus menolak: {sumber}"
        );
    }
}

// ---------------------------------------------------------------------------
// Error membawa baris dan kolom
// ---------------------------------------------------------------------------

#[test]
fn error_runtime_membawa_baris_dan_kolom() {
    let mut host = HostUji::default();
    let sumber = "let token = \"abc\";\nlet hasil = tokne + \"!\";\nhasil";
    let err = jalankan(sumber, &mut host).unwrap_err();
    assert_eq!(err.line(), Some(2), "salah ketik ada di baris 2: {err}");
    assert!(
        err.column().is_some_and(|c| c >= 1),
        "kolom mulai dari 1: {err}"
    );
}

#[test]
fn error_sintaks_membawa_baris_dan_kolom() {
    let mut host = HostUji::default();
    let sumber = "let a = 1;\nlet b = ;\na";
    let err = jalankan(sumber, &mut host).unwrap_err();
    assert_eq!(err.line(), Some(2), "sintaks rusak ada di baris 2: {err}");
    assert!(
        err.column().is_some_and(|c| c >= 1),
        "kolom mulai dari 1: {err}"
    );
}

#[test]
fn bagi_nol_dan_salah_jenis_adalah_error() {
    let mut host = HostUji::default();
    assert!(jalankan("1 / 0", &mut host).is_err());
    assert!(jalankan("1 % 0", &mut host).is_err());
    assert!(jalankan("\"a\" - 1", &mut host).is_err());
    // Syarat kondisi memakai truthiness: 0 dan "" salah, sisanya benar.
    let hasil = jalankan("if 0 { \"salah\" } else { \"benar\" }", &mut host);
    // (Ekspresi if sebagai nilai tidak dijanjikan; bentuk pernyataan di bawah.)
    let _ = hasil;
    let hasil = jalankan(
        "let x = \"awal\"; if 0 { x = \"salah\"; } else { x = \"benar\"; } x",
        &mut host,
    )
    .unwrap();
    assert_eq!(teks(&hasil), "benar");
}

// ---------------------------------------------------------------------------
// JSON dan builtin lain
// ---------------------------------------------------------------------------

#[test]
fn json_parse_stringify_bolak_balik() {
    let mut host = HostUji::default();
    let sumber = r#"
        let data = json_parse("{\"items\":[1,2,3],\"ok\":true}");
        assert(data.ok == true);
        assert_eq(data.items, [1, 2, 3]);
        json_stringify({ total: len(data.items) })
    "#;
    let hasil = jalankan(sumber, &mut host).unwrap();
    assert_eq!(teks(&hasil), r#"{"total":3}"#);

    // JSON tidak valid adalah error, bukan null (beda dari bahasa lama).
    assert!(jalankan(r#"json_parse("bukan json")"#, &mut host).is_err());
}

#[test]
fn builtin_string_dan_alias_lama() {
    let mut host = HostUji::default();
    // set_env/env adalah alias lama yang diterima host contoh ini
    // (di aplikasi keduanya permukaan environment tersendiri);
    // yang belum diatur membaca null.
    let sumber = r#"
        assert(env("belum_ada") == null);
        set_env("kota", upper(trim("  padang ")));
        assert_eq(get_var("kota"), "PADANG");
        join(split("a,b,c", ","), "-") + ":" + lower("ABC")
    "#;
    let hasil = jalankan(sumber, &mut host).unwrap();
    assert_eq!(teks(&hasil), "a-b-c:abc");
    assert_eq!(
        host.variabel.get("kota"),
        Some(&Value::String("PADANG".to_string()))
    );
}
