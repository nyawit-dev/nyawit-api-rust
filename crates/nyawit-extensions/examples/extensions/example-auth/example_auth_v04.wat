;; Reference Nyawit `auth` extension guest for WIT v0.4.0 (`extension` world).
;; Zero WASI imports; imports only `nyawit:extensions/host@0.4.0::get-variable`.
;;
;; Behaviour (matches src/lib.rs):
;; - Computes 64-bit FNV-1a hex over `method + "\n" + url` as `X-Nyawit-Signature`.
;; - Reads non-secret variable `key_id`; when present and non-empty, emits `X-Nyawit-Key-Id`.
;; - Preserves all existing request headers received from the host.
(module
  (import "nyawit:extensions/host@0.4.0" "get-variable"
    (func $get_var (param i32 i32 i32)))

  (memory (export "memory") 2)
  (global $bump (mut i32) (i32.const 4096))

  ;; Static strings in data section (< 1024)
  (data (i32.const 16) "key_id")
  (data (i32.const 32) "X-Nyawit-Signature")
  (data (i32.const 64) "X-Nyawit-Key-Id")
  (data (i32.const 96) "0123456789abcdef")

  (func $alloc (export "cabi_realloc")
    (param $old i32) (param $old_sz i32) (param $align i32) (param $new_sz i32)
    (result i32)
    (local $aligned i32)
    (local $ptr i32)
    (local.set $aligned
      (i32.and
        (i32.add (global.get $bump) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (local.set $ptr (local.get $aligned))
    (global.set $bump (i32.add (local.get $aligned) (local.get $new_sz)))
    (local.get $ptr))

  (func $fnv1a_byte (param $hash i64) (param $byte i32) (result i64)
    (i64.mul
      (i64.xor (local.get $hash) (i64.extend_i32_u (local.get $byte)))
      (i64.const 1099511628211)))

  (func $hash_slice (param $hash i64) (param $ptr i32) (param $len i32) (result i64)
    (local $i i32)
    (block $done
      (loop $step
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (local.set $hash
          (call $fnv1a_byte
            (local.get $hash)
            (i32.load8_u (i32.add (local.get $ptr) (local.get $i)))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $step)))
    (local.get $hash))

  (func $write_hex64 (param $hash i64) (param $dst i32)
    (local $i i32)
    (local $shift i64)
    (local $nibble i32)
    (block $done
      (loop $step
        (br_if $done (i32.ge_u (local.get $i) (i32.const 16)))
        (local.set $shift
          (i64.extend_i32_u
            (i32.mul (i32.sub (i32.const 15) (local.get $i)) (i32.const 4))))
        (local.set $nibble
          (i32.and
            (i32.wrap_i64 (i64.shr_u (local.get $hash) (local.get $shift)))
            (i32.const 15)))
        (i32.store8
          (i32.add (local.get $dst) (local.get $i))
          (i32.load8_u (i32.add (i32.const 96) (local.get $nibble))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $step))))

  (func (export "sign-request")
    (param $m_ptr i32) (param $m_len i32)
    (param $u_ptr i32) (param $u_len i32)
    (param $h_ptr i32) (param $h_len i32)
    (result i32)
    (local $hash i64)
    (local $sig_ptr i32)
    (local $var_ret i32)
    (local $has_key i32)
    (local $key_ptr i32)
    (local $key_len i32)
    (local $out_count i32)
    (local $out_ptr i32)
    (local $i i32)
    (local $src_off i32)
    (local $dst_off i32)
    (local $ret i32)

    ;; hash = FNV-1a(method + "\n" + url)
    (local.set $hash (i64.const -3750763034362895579))
    (local.set $hash (call $hash_slice (local.get $hash) (local.get $m_ptr) (local.get $m_len)))
    (local.set $hash (call $fnv1a_byte (local.get $hash) (i32.const 10)))
    (local.set $hash (call $hash_slice (local.get $hash) (local.get $u_ptr) (local.get $u_len)))

    ;; Format 16-char lowercase hex signature
    (local.set $sig_ptr (call $alloc (i32.const 0) (i32.const 0) (i32.const 1) (i32.const 16)))
    (call $write_hex64 (local.get $hash) (local.get $sig_ptr))

    ;; Query non-secret variable "key_id"
    (local.set $var_ret (i32.const 1024))
    (call $get_var (i32.const 16) (i32.const 6) (local.get $var_ret))
    (local.set $has_key (i32.load8_u (local.get $var_ret)))
    (local.set $key_ptr (i32.load (i32.add (local.get $var_ret) (i32.const 4))))
    (local.set $key_len (i32.load (i32.add (local.get $var_ret) (i32.const 8))))
    (if (i32.eqz (local.get $key_len))
      (then (local.set $has_key (i32.const 0))))

    ;; Output header count = incoming + 1 (signature) + has_key
    (local.set $out_count
      (i32.add
        (i32.add (local.get $h_len) (i32.const 1))
        (local.get $has_key)))
    (local.set $out_ptr
      (call $alloc (i32.const 0) (i32.const 0) (i32.const 4)
        (i32.mul (local.get $out_count) (i32.const 16))))

    ;; Preserve incoming headers verbatim
    (block $copy_done
      (loop $copy_step
        (br_if $copy_done (i32.ge_u (local.get $i) (local.get $h_len)))
        (local.set $src_off (i32.add (local.get $h_ptr) (i32.mul (local.get $i) (i32.const 16))))
        (local.set $dst_off (i32.add (local.get $out_ptr) (i32.mul (local.get $i) (i32.const 16))))
        (i32.store (i32.add (local.get $dst_off) (i32.const 0))
          (i32.load (i32.add (local.get $src_off) (i32.const 0))))
        (i32.store (i32.add (local.get $dst_off) (i32.const 4))
          (i32.load (i32.add (local.get $src_off) (i32.const 4))))
        (i32.store (i32.add (local.get $dst_off) (i32.const 8))
          (i32.load (i32.add (local.get $src_off) (i32.const 8))))
        (i32.store (i32.add (local.get $dst_off) (i32.const 12))
          (i32.load (i32.add (local.get $src_off) (i32.const 12))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $copy_step)))

    ;; Append X-Nyawit-Signature
    (local.set $dst_off (i32.add (local.get $out_ptr) (i32.mul (local.get $h_len) (i32.const 16))))
    (i32.store (i32.add (local.get $dst_off) (i32.const 0)) (i32.const 32))
    (i32.store (i32.add (local.get $dst_off) (i32.const 4)) (i32.const 18))
    (i32.store (i32.add (local.get $dst_off) (i32.const 8)) (local.get $sig_ptr))
    (i32.store (i32.add (local.get $dst_off) (i32.const 12)) (i32.const 16))

    ;; Optionally append X-Nyawit-Key-Id
    (if (local.get $has_key)
      (then
        (local.set $dst_off
          (i32.add (local.get $out_ptr)
            (i32.mul (i32.add (local.get $h_len) (i32.const 1)) (i32.const 16))))
        (i32.store (i32.add (local.get $dst_off) (i32.const 0)) (i32.const 64))
        (i32.store (i32.add (local.get $dst_off) (i32.const 4)) (i32.const 15))
        (i32.store (i32.add (local.get $dst_off) (i32.const 8)) (local.get $key_ptr))
        (i32.store (i32.add (local.get $dst_off) (i32.const 12)) (local.get $key_len))))

    ;; Return result::ok(sign-result { headers })
    (local.set $ret (i32.const 2048))
    (i32.store8 (local.get $ret) (i32.const 0))
    (i32.store (i32.add (local.get $ret) (i32.const 4)) (local.get $out_ptr))
    (i32.store (i32.add (local.get $ret) (i32.const 8)) (local.get $out_count))
    (local.get $ret))
)
