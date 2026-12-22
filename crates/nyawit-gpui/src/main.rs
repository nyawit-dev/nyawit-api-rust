//! Binary GPUI mandiri. Logika jendelanya di library `nyawit_gpui`
//! supaya binary iced bisa menjalankan UI yang sama sebagai proses
//! anak (`nyawit --gpui`) selama masa migrasi bertahap.

fn main() {
    nyawit_gpui::run();
}
