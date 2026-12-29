//! Batas sandbox yang ditegakkan interpreter.
//!
//! Nilai `0` pada sebuah field berarti batas itu dimatikan, kecuali
//! `max_call_depth` yang tetap dibatasi keras secara internal demi
//! melindungi stack proses host. Default-nya konservatif dan cocok untuk
//! skrip pre-request/test yang pendek.

/// Batas sumber daya untuk satu kali [`crate::Engine::run`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Jumlah langkah maksimum. Satu langkah kira-kira satu statement atau
    /// satu evaluasi ekspresi; loop dan panggilan fungsi ikut terhitung.
    pub max_steps: u64,
    /// Batas waktu dinding dalam milidetik, diperiksa berkala selama jalan.
    pub timeout_ms: u64,
    /// Perkiraan kumulatif alokasi string/list/map dalam byte. Ini
    /// perkiraan konservatif (alokasi yang sudah dibebaskan tetap
    /// terhitung), bukan pengukuran memori proses yang sebenarnya.
    pub max_memory_bytes: usize,
    /// Kedalaman panggilan fungsi pengguna maksimum (rekursi).
    pub max_call_depth: usize,
    /// Panjang maksimum satu string, dalam byte.
    pub max_string_len: usize,
    /// Jumlah elemen maksimum satu list atau map.
    pub max_collection_len: usize,
    /// Ukuran maksimum sumber skrip dalam byte; diperiksa sebelum
    /// lexer/parser berjalan.
    pub max_source_bytes: usize,
    /// Kedalaman bersarang maksimum satu nilai list/map (global, hasil
    /// builtin/host, literal, hasil penggabungan). Melampauinya error
    /// batas, bukan rekursi tak terkendali saat nilai ditampilkan,
    /// diserialkan, atau dibuang.
    pub max_value_depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_steps: 1_000_000,
            timeout_ms: 5_000,
            max_memory_bytes: 16 * 1024 * 1024,
            max_call_depth: 128,
            max_string_len: 1_000_000,
            max_collection_len: 100_000,
            max_source_bytes: 1_000_000,
            max_value_depth: 100,
        }
    }
}

impl Limits {
    /// Batas longgar untuk pemakaian interaktif/tes, tetap terbatas.
    pub fn relaxed() -> Self {
        Self {
            max_steps: 100_000_000,
            timeout_ms: 60_000,
            max_memory_bytes: 256 * 1024 * 1024,
            max_call_depth: 512,
            max_string_len: 16 * 1024 * 1024,
            max_collection_len: 1_000_000,
            max_source_bytes: 16 * 1024 * 1024,
            max_value_depth: 256,
        }
    }
}
