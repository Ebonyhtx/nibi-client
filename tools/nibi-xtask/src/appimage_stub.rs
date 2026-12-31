//! Pure-Rust zero-FUSE AppImage launcher source generator and 56-byte footer codec.

pub const APPIMAGE_MAGIC: &[u8; 8] = b"NIBIAIM1";
pub const APPIMAGE_FOOTER_LEN: usize = 56;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppImageFooter {
    pub offset: u64,
    pub len: u64,
    pub sha256: [u8; 32],
}

pub fn encode_footer(offset: u64, len: u64, sha256: [u8; 32]) -> [u8; APPIMAGE_FOOTER_LEN] {
    let mut out = [0u8; APPIMAGE_FOOTER_LEN];
    out[0..8].copy_from_slice(&offset.to_le_bytes());
    out[8..16].copy_from_slice(&len.to_le_bytes());
    out[16..48].copy_from_slice(&sha256);
    out[48..56].copy_from_slice(APPIMAGE_MAGIC);
    out
}

pub fn decode_footer(file_bytes: &[u8]) -> Result<AppImageFooter, String> {
    if file_bytes.len() < APPIMAGE_FOOTER_LEN {
        return Err("AppImage binary is smaller than 56-byte footer".to_owned());
    }
    let start = file_bytes.len() - APPIMAGE_FOOTER_LEN;
    let footer = &file_bytes[start..];
    if &footer[48..56] != APPIMAGE_MAGIC {
        return Err("AppImage footer magic mismatch (expected NIBIAIM1)".to_owned());
    }
    let offset = u64::from_le_bytes(footer[0..8].try_into().map_err(|_| "bad offset")?);
    let len = u64::from_le_bytes(footer[8..16].try_into().map_err(|_| "bad len")?);
    let mut sha256 = [0u8; 32];
    sha256.copy_from_slice(&footer[16..48]);
    let expected_total = offset
        .checked_add(len)
        .and_then(|v| v.checked_add(APPIMAGE_FOOTER_LEN as u64))
        .ok_or_else(|| "AppImage footer offset/len overflow".to_owned())?;
    if expected_total != file_bytes.len() as u64 {
        return Err(format!(
            "AppImage size mismatch: footer declares {expected_total} bytes, actual {}",
            file_bytes.len()
        ));
    }
    Ok(AppImageFooter {
        offset,
        len,
        sha256,
    })
}

/// Render a standalone, zero-dependency Rust 2024 source file for the zero-FUSE AppImage launcher.
pub fn render_appimage_stub_source(version: &str) -> String {
    let escaped_version = version.replace('\\', "\\\\").replace('"', "\\\"");
    APPIMAGE_STUB_TEMPLATE.replace("__NIBI_APPIMAGE_VERSION__", &escaped_version)
}

const APPIMAGE_STUB_TEMPLATE: &str = r#"//! NIBI pure-Rust zero-FUSE AppImage self-extracting launcher.

use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const APPIMAGE_VERSION: &str = "__NIBI_APPIMAGE_VERSION__";
const FOOTER_LEN: u64 = 56;
const MAGIC: &[u8; 8] = b"NIBIAIM1";

const SHA256_H0: [u32; 8] = [
    0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a,
    0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5,
    0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
    0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3,
    0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
    0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc,
    0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
    0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
    0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
    0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13,
    0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
    0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3,
    0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
    0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5,
    0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208,
    0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
];

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self { state: SHA256_H0, buf: [0u8; 64], buf_len: 0, total_len: 0 }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            let take = data.len().min(need);
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            self.compress(&block);
            self.buf.fill(0);
        } else {
            self.buf[self.buf_len..56].fill(0);
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);
        let mut out = [0u8; 32];
        for (i, w) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&w.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (slot, c) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes(*c);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for (&k, &wi) in SHA256_K.iter().zip(w.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(k).wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

struct Footer {
    offset: u64,
    len: u64,
    sha256: [u8; 32],
}

fn hex_prefix_16(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(16);
    for &b in &digest[..8] {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn read_and_verify_footer(file: &mut File) -> Result<Footer, String> {
    let total_len = file.metadata().map_err(|e| format!("stat self failed: {e}"))?.len();
    if total_len < FOOTER_LEN {
        return Err("corrupt AppImage: truncated file".to_owned());
    }
    file.seek(SeekFrom::Start(total_len - FOOTER_LEN))
        .map_err(|e| format!("seek footer failed: {e}"))?;
    let mut raw = [0u8; 56];
    file.read_exact(&mut raw).map_err(|e| format!("read footer failed: {e}"))?;
    if &raw[48..56] != MAGIC {
        return Err("corrupt AppImage: invalid footer magic".to_owned());
    }
    let offset = u64::from_le_bytes([raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7]]);
    let len = u64::from_le_bytes([raw[8], raw[9], raw[10], raw[11], raw[12], raw[13], raw[14], raw[15]]);
    let mut expected = [0u8; 32];
    expected.copy_from_slice(&raw[16..48]);
    let end = offset
        .checked_add(len)
        .and_then(|v| v.checked_add(FOOTER_LEN))
        .ok_or_else(|| "corrupt AppImage: footer overflow".to_owned())?;
    if end != total_len {
        return Err(format!("corrupt AppImage: expected {end} bytes, found {total_len}"));
    }

    file.seek(SeekFrom::Start(offset))
        .map_err(|e| format!("seek payload failed: {e}"))?;
    let mut hasher = Sha256::new();
    let mut remaining = len;
    let mut buf = [0u8; 65_536];
    while remaining > 0 {
        let want = (remaining as usize).min(buf.len());
        let n = file.read(&mut buf[..want]).map_err(|e| format!("read payload failed: {e}"))?;
        if n == 0 {
            return Err("corrupt AppImage: unexpected EOF during SHA-256 verification".to_owned());
        }
        hasher.update(&buf[..n]);
        remaining -= n as u64;
    }
    let actual = hasher.finalize();
    if actual != expected {
        return Err("corrupt AppImage: payload SHA-256 verification failed".to_owned());
    }
    Ok(Footer { offset, len, sha256: expected })
}

fn extract_payload(file: &mut File, footer: &Footer, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("mkdir {} failed: {e}", dest.display()))?;
    file.seek(SeekFrom::Start(footer.offset))
        .map_err(|e| format!("seek payload failed: {e}"))?;
    let mut child = Command::new("tar")
        .args(["-xzf", "-", "-C"])
        .arg(dest)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn tar for AppImage extraction: {e}"))?;

    let write_res: io::Result<()> = (|| {
        let mut stdin = child.stdin.take().ok_or_else(|| io::Error::other("missing tar stdin"))?;
        let mut remaining = footer.len;
        let mut buf = [0u8; 65_536];
        while remaining > 0 {
            let want = (remaining as usize).min(buf.len());
            let n = file.read(&mut buf[..want])?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "truncated payload"));
            }
            stdin.write_all(&buf[..n])?;
            remaining -= n as u64;
        }
        Ok(())
    })();

    let status = child.wait().map_err(|e| format!("wait tar failed: {e}"))?;
    if let Err(err) = write_res {
        return Err(format!("stream payload to tar failed: {err}"));
    }
    if !status.success() {
        return Err(format!("tar extraction exited with status {status}"));
    }
    Ok(())
}

fn run_apprun(appdir: &Path, exe_path: &Path, forward_args: &[String]) -> Result<u8, String> {
    let owd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let apprun = appdir.join("AppRun");
    let status = Command::new(&apprun)
        .args(forward_args)
        .env("APPIMAGE", exe_path)
        .env("APPDIR", appdir)
        .env("OWD", &owd)
        .status()
        .map_err(|e| format!("failed to execute {}: {e}", apprun.display()))?;
    Ok(status.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1))
}

fn cache_base_dir() -> PathBuf {
    if let Ok(xdg) = env::var("XDG_CACHE_HOME")
        && !xdg.trim().is_empty()
    {
        return PathBuf::from(xdg.trim()).join("nibi-appimage");
    }
    if let Ok(home) = env::var("HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home.trim()).join(".cache").join("nibi-appimage");
    }
    PathBuf::from("/tmp/nibi-appimage")
}

fn run() -> Result<u8, String> {
    let args: Vec<String> = env::args().collect();
    let exe_path = env::current_exe().unwrap_or_else(|_| PathBuf::from("/proc/self/exe"));
    let self_file_path = if Path::new("/proc/self/exe").exists() {
        PathBuf::from("/proc/self/exe")
    } else {
        exe_path.clone()
    };
    let mut self_file =
        File::open(&self_file_path).map_err(|e| format!("open {} failed: {e}", self_file_path.display()))?;
    let footer = read_and_verify_footer(&mut self_file)?;

    if let Some(first) = args.get(1).map(String::as_str) {
        if first == "--appimage-version" {
            println!("NIBI AppImage {APPIMAGE_VERSION}");
            return Ok(0);
        }
        if first == "--appimage-help" {
            println!(
                "NIBI AppImage {APPIMAGE_VERSION} (pure-Rust zero-FUSE launcher)\n\
                 Options:\n\
                   --appimage-version          Print AppImage version\n\
                   --appimage-help             Show this help\n\
                   --appimage-extract          Extract payload into ./squashfs-root\n\
                   --appimage-extract-and-run  Extract to a temporary directory, run AppRun, and clean up"
            );
            return Ok(0);
        }
        if first == "--appimage-extract" {
            let dest = PathBuf::from("squashfs-root");
            let _ = fs::remove_dir_all(&dest);
            extract_payload(&mut self_file, &footer, &dest)?;
            return Ok(0);
        }
        if first == "--appimage-extract-and-run" {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let tmp = env::temp_dir().join(format!("nibi-appimage-run-{}-{nanos}", std::process::id()));
            extract_payload(&mut self_file, &footer, &tmp)?;
            let forward = if args.len() > 2 { &args[2..] } else { &[] };
            let res = run_apprun(&tmp, &exe_path, forward);
            let _ = fs::remove_dir_all(&tmp);
            return res;
        }
    }

    let hash_id = hex_prefix_16(&footer.sha256);
    let base = cache_base_dir();
    let final_dir = base.join(&hash_id);
    let ready_marker = final_dir.join(".nibi-appimage-ready");
    if !ready_marker.is_file() {
        fs::create_dir_all(&base).map_err(|e| format!("mkdir {} failed: {e}", base.display()))?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let staging = base.join(format!(".tmp-{hash_id}-{}-{nanos}", std::process::id()));
        extract_payload(&mut self_file, &footer, &staging)?;
        fs::write(staging.join(".nibi-appimage-ready"), b"ok\n")
            .map_err(|e| format!("write ready marker failed: {e}"))?;
        if fs::rename(&staging, &final_dir).is_err() {
            let _ = fs::remove_dir_all(&staging);
            if !ready_marker.is_file() {
                return Err(format!("failed to finalize AppImage cache at {}", final_dir.display()));
            }
        }
    }

    let forward = if args.len() > 1 { &args[1..] } else { &[] };
    run_apprun(&final_dir, &exe_path, forward)
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            eprintln!("[nibi-appimage] ERROR: {err}");
            ExitCode::FAILURE
        }
    }
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::sha256;

    #[test]
    fn footer_roundtrip_and_validation() {
        let stub = b"ELF-stub-bytes";
        let payload = b"gzipped-appdir-payload";
        let digest = sha256(payload);
        let footer = encode_footer(stub.len() as u64, payload.len() as u64, digest);

        let mut combined = Vec::new();
        combined.extend_from_slice(stub);
        combined.extend_from_slice(payload);
        combined.extend_from_slice(&footer);

        let decoded = decode_footer(&combined).expect("valid footer");
        assert_eq!(decoded.offset, stub.len() as u64);
        assert_eq!(decoded.len, payload.len() as u64);
        assert_eq!(decoded.sha256, digest);

        let mut bad_magic = combined.clone();
        *bad_magic.last_mut().expect("non-empty") = b'X';
        assert!(decode_footer(&bad_magic).is_err());

        let mut truncated = combined.clone();
        truncated.pop();
        assert!(decode_footer(&truncated).is_err());

        let src = render_appimage_stub_source("4.3.0");
        assert!(src.contains("NIBI AppImage {APPIMAGE_VERSION}"));
        assert!(src.contains("--appimage-extract-and-run"));
        assert!(src.contains("4.3.0"));
    }
}
