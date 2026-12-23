#!/usr/bin/env python3
"""Pemeriksa konsistensi contoh store ekstensi Nyawit (schema v1).

Memastikan index.json identik index.toml, shard per aplikasi cocok dan
checksum-nya benar, checksum/ukuran paket placeholder benar, sekat dan
standar per versi konsisten, latest-stable benar, dan README/preview
yang dirujuk ada (SVG valid). Tanda tangan placeholder adalah
peringatan, bukan kelulusan: contoh ini bukan store live.
"""
import hashlib
import json
import os
import sys
import tomllib
import xml.etree.ElementTree as ET

ROOT = os.path.dirname(os.path.abspath(__file__))
errors, warnings = [], []


def check(cond, msg):
    if not cond:
        errors.append(msg)


def sha256(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def semver_key(v):
    core, _, pre = v.partition("-")
    nums = tuple(int(x) for x in core.split("."))
    # rilis stabil > prerelease untuk core yang sama
    return (nums, 0 if pre else 1, pre)


index = json.load(open(os.path.join(ROOT, "index.json")))
index_toml = tomllib.load(open(os.path.join(ROOT, "index.toml"), "rb"))
check(index == index_toml, "index.json tidak identik index.toml")
check(index["schema-version"] == 1, "schema-version bukan 1")
check(index["store"]["trust"] == "unverified-example",
      "store contoh wajib berstatus unverified-example")

store = tomllib.load(open(os.path.join(ROOT, "store.toml"), "rb"))
check(store["id"] == index["store"]["id"], "store.toml id != index store id")
check(store["apps"] == index["apps"], "store.toml apps != index apps")

by_id = {}
for ext in index["extensions"]:
    check(ext["id"] not in by_id, f"id duplikat {ext['id']}")
    by_id[ext["id"]] = ext
    for rel in (ext["readme"], ext["preview"]):
        check(os.path.isfile(os.path.join(ROOT, rel)),
              f"{ext['id']}: berkas dirujuk tidak ada: {rel}")
    versions = ext["versions"]
    keys = [semver_key(v["version"]) for v in versions]
    check(keys == sorted(keys, reverse=True),
          f"{ext['id']}: versions tidak terurut terbaru dulu")
    stable = [v["version"] for v in versions
              if v["channel"] == "stable" and not v["yanked"]]
    check(ext["latest-stable"] == (stable[0] if stable else None),
          f"{ext['id']}: latest-stable salah")
    for v in versions:
        tag = f"{ext['id']} {v['version']}"
        std_apps = [s["app"] for s in v["standards"]]
        check(std_apps == ext["target-apps"],
              f"{tag}: standards {std_apps} != target-apps {ext['target-apps']}")
        check(sorted(v["min-app-versions"]) == sorted(ext["target-apps"]),
              f"{tag}: min-app-versions tidak mencakup semua target-apps")
        check(len(v["permissions"]) == len(set(v["permissions"])),
              f"{tag}: izin duplikat")
        if v["yanked"]:
            check(bool(v.get("yanked-reason")), f"{tag}: yanked tanpa alasan")
        dl = v["download"]
        pkg = os.path.join(ROOT, dl["url"])
        check(os.path.isfile(pkg), f"{tag}: paket tidak ada: {dl['url']}")
        if os.path.isfile(pkg):
            check(sha256(pkg) == dl["sha256"], f"{tag}: sha256 paket salah")
            check(os.path.getsize(pkg) == dl["size"], f"{tag}: size paket salah")
        sig = dl["signature"]
        check(sig["algorithm"] == "ed25519", f"{tag}: algoritma tanda tangan")
        if "PLACEHOLDER" in sig["value"]:
            warnings.append(f"{tag}: tanda tangan placeholder (tidak valid)")

for shard in index["shards"]:
    app = shard["app"]
    path = os.path.join(ROOT, shard["url"])
    check(os.path.isfile(path), f"shard {app} tidak ada")
    if not os.path.isfile(path):
        continue
    check(sha256(path) == shard["sha256"], f"shard {app}: sha256 salah")
    data = json.load(open(path))
    expect = [e for e in index["extensions"] if app in e["target-apps"]]
    check(data["app"] == app, f"shard {app}: field app salah")
    check(data["extensions"] == expect,
          f"shard {app}: isi tidak cocok sekat katalog akar")
    check(shard["extension-count"] == len(expect),
          f"shard {app}: extension-count salah")

for dirpath, _, files in os.walk(ROOT):
    for name in files:
        if name.endswith(".svg"):
            p = os.path.join(dirpath, name)
            try:
                ET.parse(p)
            except ET.ParseError as e:
                errors.append(f"SVG tidak valid {os.path.relpath(p, ROOT)}: {e}")
            text = open(p).read()
            check("http://" not in text.replace("http://www.w3.org/2000/svg", "")
                  and "https://" not in text,
                  f"SVG memuat tautan luar: {os.path.relpath(p, ROOT)}")

for w in warnings:
    print(f"PERINGATAN: {w}")
if errors:
    for e in errors:
        print(f"GAGAL: {e}")
    sys.exit(1)
print(f"LULUS: {len(index['extensions'])} ekstensi, "
      f"{sum(len(e['versions']) for e in index['extensions'])} versi, "
      f"{len(index['shards'])} shard aplikasi; "
      f"{len(warnings)} peringatan tanda tangan placeholder.")
