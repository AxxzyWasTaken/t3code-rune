// Keep the eleven translation catalogs compressed in the executable. Only a non-English
// session reads any of them, on the language loader thread.
use std::fs::{self, File};
use std::io;
use std::path::PathBuf;

use flate2::{Compression, write::DeflateEncoder};

fn main() -> io::Result<()> {
    let source = "../../../web/src/i18n/translations";
    println!("cargo:rerun-if-changed={source}");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    for entry in fs::read_dir(source)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            let to = File::create(out.join(path.file_name().unwrap()).with_extension("deflate"))?;
            let mut encoder = DeflateEncoder::new(to, Compression::default());
            io::copy(&mut File::open(path)?, &mut encoder)?;
            encoder.finish()?;
        }
    }
    Ok(())
}
