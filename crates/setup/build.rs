//! Packs the program that SHARECRAB_PROGRAM names into the setup.

#[path = "../../build/resources.rs"]
mod resources;
#[path = "src/packed.rs"]
mod packed;

use lzma_rust2::{Lzma2Options, Lzma2Writer, filter::bcj::BcjWriter};
use packed::{PARTS, part, unpack};
use sha2::{Digest, Sha256};
use std::io::{Result, Write};

fn pack_part(bytes: &[u8], back: u32) -> Result<Vec<u8>> {
    // (Calls in the program's code lead to fixed places after this: they repeat, and pack better.)
    let mut code = BcjWriter::new_x86(Vec::new(), 0);
    code.write_all(bytes)?;
    let mut how = Lzma2Options::with_preset(9);
    (how.lzma_options.dict_size, how.lzma_options.nice_len) = (back, 273);
    let mut packed = Lzma2Writer::new(Vec::new(), how);
    packed.write_all(&code.finish()?)?;
    packed.finish()
}

fn pack(program: &[u8]) -> Result<Vec<u8>> {
    let (long, back) = part(program.len());
    let parts = std::thread::scope(|all| {
        let work: Vec<_> = program.chunks(long).map(|bytes| all.spawn(move || pack_part(bytes, back))).collect();
        work.into_iter().map(|one| one.join().unwrap()).collect::<Result<Vec<_>>>()
    })?;
    let lengths = (0..PARTS).map(|i| parts.get(i).map_or(0, Vec::len));
    let mut packed: Vec<u8> = [program.len()].into_iter().chain(lengths).flat_map(|n| u32::try_from(n).unwrap().to_le_bytes()).collect();
    packed.extend(parts.concat());
    Ok(packed)
}

fn main() {
    println!("cargo:rerun-if-env-changed=SHARECRAB_PROGRAM");
    println!("cargo:rerun-if-env-changed=SHARECRAB_VERSION");
    let program = std::env::var("SHARECRAB_PROGRAM").expect("SHARECRAB_PROGRAM must be the full path of the program that the setup installs");
    println!("cargo:rerun-if-changed={program}");
    let program = std::fs::read(&program).unwrap_or_else(|e| panic!("{program}: {e}"));
    let packed = pack(&program).unwrap();
    assert!(unpack(&packed).unwrap() == program, "the packed program isn't the same any more");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out.join("program"), packed).unwrap();
    std::fs::write(out.join("sum"), Sha256::digest(&program)).unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        resources::add("Sharecrab Setup", "Sharecrab-Setup.exe", "../../assets/brand/icon.ico", "");
    }
}
