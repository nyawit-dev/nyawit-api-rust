# Catatan rilis per-versi

Setiap rilis tag wajib punya berkas `docs/releases/v<versi>.md` yang
tidak kosong (mis. `v0.12.0.md`). Workflow rilis menolak tag tanpa
berkas itu, supaya body rilis tidak pernah lagi memakai catatan versi
sebelumnya. Isi berkas adalah sorotan rilis untuk pengguna; workflow
menambahkan paragraf lisensi, commit, dan petunjuk unduh di bawahnya.

Build `workflow_dispatch` tidak memakai berkas ini: hasilnya selalu
prerelease dan tetap draft, tidak pernah menjadi "latest" yang
ditawarkan updater.
