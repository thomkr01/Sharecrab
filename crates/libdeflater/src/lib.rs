//! The part of the `libdeflater` crate's interface that oxipng uses, without any C: the work is
//! done by `libdeflate_nrp`, a safe-Rust port of libdeflate. The port has levels 0 to 9; oxipng's
//! levels 10 to 12 use 9. Sharecrab decodes every result with another decoder before keeping it.
#![forbid(unsafe_code)]

use libdeflate_nrp as nrp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompressionLvlError {
    InvalidValue,
}

#[derive(Clone, Copy, Debug)]
pub struct CompressionLvl(nrp::Level);

impl CompressionLvl {
    pub fn new(level: i32) -> Result<CompressionLvl, CompressionLvlError> {
        if !(0..=12).contains(&level) {
            return Err(CompressionLvlError::InvalidValue);
        }
        nrp::Level::new(level.min(9) as u8).map(CompressionLvl).ok_or(CompressionLvlError::InvalidValue)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompressionError {
    InsufficientSpace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecompressionError {
    BadData,
    InsufficientSpace,
}

pub struct Compressor(nrp::Compressor);

impl Compressor {
    pub fn new(level: CompressionLvl) -> Compressor {
        Compressor(nrp::Compressor::new(level.0))
    }

    pub fn deflate_compress_bound(&mut self, n: usize) -> usize {
        nrp::deflate_compress_bound(n)
    }

    pub fn deflate_compress(&mut self, data: &[u8], out: &mut [u8]) -> Result<usize, CompressionError> {
        self.0.deflate_compress_into(data, out).map_err(|_| CompressionError::InsufficientSpace)
    }

    pub fn zlib_compress_bound(&mut self, n: usize) -> usize {
        nrp::zlib_compress_bound(n)
    }

    pub fn zlib_compress(&mut self, data: &[u8], out: &mut [u8]) -> Result<usize, CompressionError> {
        self.0.zlib_compress_into(data, out).map_err(|_| CompressionError::InsufficientSpace)
    }
}

pub struct Decompressor(nrp::Decompressor);

impl Default for Decompressor {
    fn default() -> Self {
        Self::new()
    }
}

impl Decompressor {
    pub fn new() -> Decompressor {
        Decompressor(nrp::Decompressor::new())
    }

    pub fn zlib_decompress(&mut self, data: &[u8], out: &mut [u8]) -> Result<usize, DecompressionError> {
        match self.0.zlib_decompress(data, out) {
            Ok(d) => Ok(d.bytes_written),
            Err(nrp::Error::InsufficientSpace) => Err(DecompressionError::InsufficientSpace),
            Err(_) => Err(DecompressionError::BadData),
        }
    }
}

#[derive(Default)]
pub struct Crc(u32);

impl Crc {
    pub fn new() -> Crc {
        Crc(0)
    }

    pub fn update(&mut self, data: &[u8]) {
        self.0 = nrp::crc32_update(self.0, data);
    }

    pub fn sum(&self) -> u32 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn round_trip_and_crc() {
        let data: Vec<u8> = (0..200_000u32).map(|i| (i.wrapping_mul(i) / 977) as u8).collect();
        for level in [0, 1, 5, 9, 12] {
            let mut c = super::Compressor::new(super::CompressionLvl::new(level).unwrap());
            let mut out = vec![0; c.zlib_compress_bound(data.len())];
            let n = c.zlib_compress(&data, &mut out).unwrap();
            let mut back = vec![0; data.len()];
            assert_eq!(super::Decompressor::new().zlib_decompress(&out[..n], &mut back), Ok(data.len()));
            assert!(back == data);
        }
        let mut crc = super::Crc::new();
        crc.update(b"1234");
        crc.update(b"56789");
        assert_eq!(crc.sum(), 0xCBF4_3926);
    }
}
