//! 纯 Rust ISO/IEC 18004 QR Code 编码器（Byte 模式，Version 1–10，ECC L/M）。
//!
//! 零外部依赖：仅使用 `std`，供 GPUI 原生 `div()` 网格直接渲染高对比度配对二维码，
//! 也可通过 `rustc --edition 2024 --test src/qr_code.rs` 独立编译运行单测。

use std::fmt;

/// 二维码纠错等级（ISO/IEC 18004）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EccLevel {
    /// 约 7% 纠错能力（容量更高）。
    L,
    /// 约 15% 纠错能力（配对场景默认推荐）。
    M,
}

impl EccLevel {
    /// 格式信息中的 2 位纠错等级指示位（ISO/IEC 18004 Table 12）。
    const fn format_bits(self) -> u16 {
        match self {
            Self::L => 0b01,
            Self::M => 0b00,
        }
    }
}

/// QR 编码错误（超容量时 fail-closed，不静默截断）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QrError {
    /// 输入字节长度超过 Version 10 在指定纠错等级下的 Byte 模式上限。
    DataTooLong {
        len: usize,
        max_bytes: usize,
        ecc: EccLevel,
    },
    /// 内部编码不变量校验失败（例如位流或模块容量不匹配）。
    Internal(&'static str),
}

impl fmt::Display for QrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DataTooLong {
                len,
                max_bytes,
                ecc,
            } => write!(
                f,
                "QR 数据过长：{len} 字节超出 Version 10（ECC {ecc:?}）上限 {max_bytes} 字节"
            ),
            Self::Internal(msg) => write!(f, "QR 内部编码错误：{msg}"),
        }
    }
}

impl std::error::Error for QrError {}

/// 二维码点阵输出（`modules` 按行优先存储，`true` 表示深色模块）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    pub size: usize,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    /// 读取 `(x, y)` 处模块是否为深色；越界返回 `false`（视为浅色静区）。
    #[inline]
    pub fn get(&self, x: usize, y: usize) -> bool {
        if x >= self.size || y >= self.size {
            return false;
        }
        self.modules
            .get(y.saturating_mul(self.size).saturating_add(x))
            .copied()
            .unwrap_or(false)
    }

    /// 返回带静区（推荐 4 模块）的新矩阵，方便渲染与扫描测试。
    pub fn with_quiet_zone(&self, quiet_zone: usize) -> Self {
        let padded = self.size.saturating_add(quiet_zone.saturating_mul(2));
        let mut modules = vec![false; padded.saturating_mul(padded)];
        for y in 0..self.size {
            let dst_row = (y + quiet_zone) * padded + quiet_zone;
            for x in 0..self.size {
                if self.get(x, y) {
                    modules[dst_row + x] = true;
                }
            }
        }
        Self {
            size: padded,
            modules,
        }
    }

    /// 导出带 4 模块默认静区的 ASCII 点阵（`##` 为深色，两个空格为浅色）。
    pub fn to_ascii(&self) -> String {
        self.to_ascii_with_quiet_zone(4)
    }

    /// 导出带指定静区宽度的 ASCII 点阵。
    pub fn to_ascii_with_quiet_zone(&self, quiet_zone: usize) -> String {
        let padded = self.with_quiet_zone(quiet_zone);
        let mut out = String::with_capacity(padded.size * (padded.size * 2 + 1));
        for y in 0..padded.size {
            for x in 0..padded.size {
                out.push_str(if padded.get(x, y) { "##" } else { "  " });
            }
            if y + 1 < padded.size {
                out.push('\n');
            }
        }
        out
    }

    /// 返回矩阵对应的 QR 版本（Version 1–10）；非法边长返回 `None`。
    pub fn version(&self) -> Option<u8> {
        if self.size < 21 || !(self.size - 17).is_multiple_of(4) {
            return None;
        }
        let ver = (self.size - 17) / 4;
        (1..=10).contains(&ver).then_some(ver as u8)
    }
}

/// 某个 `(version, ecc)` 组合的 ISO/IEC 18004 容量与 Reed-Solomon 分块参数。
#[derive(Debug, Clone, Copy)]
struct VersionSpec {
    version: u8,
    ecc_per_block: usize,
    g1_blocks: usize,
    g1_data: usize,
    g2_blocks: usize,
    g2_data: usize,
    remainder_bits: usize,
}

impl VersionSpec {
    const fn size(self) -> usize {
        17 + 4 * (self.version as usize)
    }

    const fn total_data_codewords(self) -> usize {
        self.g1_blocks * self.g1_data + self.g2_blocks * self.g2_data
    }

    const fn total_ecc_codewords(self) -> usize {
        (self.g1_blocks + self.g2_blocks) * self.ecc_per_block
    }

    const fn count_bits(self) -> usize {
        if self.version <= 9 { 8 } else { 16 }
    }

    const fn max_byte_len(self) -> usize {
        let total_bits = self.total_data_codewords() * 8;
        let overhead = 4 + self.count_bits();
        total_bits.saturating_sub(overhead) / 8
    }
}

const SPECS_L: [VersionSpec; 10] = [
    VersionSpec {
        version: 1,
        ecc_per_block: 7,
        g1_blocks: 1,
        g1_data: 19,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 0,
    },
    VersionSpec {
        version: 2,
        ecc_per_block: 10,
        g1_blocks: 1,
        g1_data: 34,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 7,
    },
    VersionSpec {
        version: 3,
        ecc_per_block: 15,
        g1_blocks: 1,
        g1_data: 55,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 7,
    },
    VersionSpec {
        version: 4,
        ecc_per_block: 20,
        g1_blocks: 1,
        g1_data: 80,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 7,
    },
    VersionSpec {
        version: 5,
        ecc_per_block: 26,
        g1_blocks: 1,
        g1_data: 108,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 7,
    },
    VersionSpec {
        version: 6,
        ecc_per_block: 18,
        g1_blocks: 2,
        g1_data: 68,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 7,
    },
    VersionSpec {
        version: 7,
        ecc_per_block: 20,
        g1_blocks: 2,
        g1_data: 78,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 0,
    },
    VersionSpec {
        version: 8,
        ecc_per_block: 24,
        g1_blocks: 2,
        g1_data: 97,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 0,
    },
    VersionSpec {
        version: 9,
        ecc_per_block: 30,
        g1_blocks: 2,
        g1_data: 116,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 0,
    },
    VersionSpec {
        version: 10,
        ecc_per_block: 18,
        g1_blocks: 2,
        g1_data: 68,
        g2_blocks: 2,
        g2_data: 69,
        remainder_bits: 0,
    },
];

const SPECS_M: [VersionSpec; 10] = [
    VersionSpec {
        version: 1,
        ecc_per_block: 10,
        g1_blocks: 1,
        g1_data: 16,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 0,
    },
    VersionSpec {
        version: 2,
        ecc_per_block: 16,
        g1_blocks: 1,
        g1_data: 28,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 7,
    },
    VersionSpec {
        version: 3,
        ecc_per_block: 26,
        g1_blocks: 1,
        g1_data: 44,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 7,
    },
    VersionSpec {
        version: 4,
        ecc_per_block: 18,
        g1_blocks: 2,
        g1_data: 32,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 7,
    },
    VersionSpec {
        version: 5,
        ecc_per_block: 24,
        g1_blocks: 2,
        g1_data: 43,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 7,
    },
    VersionSpec {
        version: 6,
        ecc_per_block: 16,
        g1_blocks: 4,
        g1_data: 27,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 7,
    },
    VersionSpec {
        version: 7,
        ecc_per_block: 18,
        g1_blocks: 4,
        g1_data: 31,
        g2_blocks: 0,
        g2_data: 0,
        remainder_bits: 0,
    },
    VersionSpec {
        version: 8,
        ecc_per_block: 22,
        g1_blocks: 2,
        g1_data: 38,
        g2_blocks: 2,
        g2_data: 39,
        remainder_bits: 0,
    },
    VersionSpec {
        version: 9,
        ecc_per_block: 22,
        g1_blocks: 3,
        g1_data: 36,
        g2_blocks: 2,
        g2_data: 37,
        remainder_bits: 0,
    },
    VersionSpec {
        version: 10,
        ecc_per_block: 26,
        g1_blocks: 4,
        g1_data: 43,
        g2_blocks: 1,
        g2_data: 44,
        remainder_bits: 0,
    },
];

const fn specs_for(ecc: EccLevel) -> &'static [VersionSpec; 10] {
    match ecc {
        EccLevel::L => &SPECS_L,
        EccLevel::M => &SPECS_M,
    }
}

/// 返回指定纠错等级下 Version 1–10 Byte 模式的最大字节容量。
pub fn max_byte_capacity(ecc: EccLevel) -> usize {
    specs_for(ecc)[9].max_byte_len()
}

fn select_spec(data_len: usize, ecc: EccLevel) -> Result<VersionSpec, QrError> {
    let table = specs_for(ecc);
    for spec in table {
        if data_len <= spec.max_byte_len() {
            return Ok(*spec);
        }
    }
    Err(QrError::DataTooLong {
        len: data_len,
        max_bytes: table[9].max_byte_len(),
        ecc,
    })
}

/// ISO/IEC 18004 Table E.1 对齐图形中心坐标（Versions 1–10）。
fn alignment_centers(version: u8) -> &'static [usize] {
    match version {
        2 => &[6, 18],
        3 => &[6, 22],
        4 => &[6, 26],
        5 => &[6, 30],
        6 => &[6, 34],
        7 => &[6, 22, 38],
        8 => &[6, 24, 42],
        9 => &[6, 26, 46],
        10 => &[6, 28, 50],
        _ => &[],
    }
}

/// GF(256) 伽罗瓦域算术表（本原多项式 `x^8 + x^4 + x^3 + x^2 + 1 = 0x11D`）。
struct Gf256 {
    exp: [u8; 512],
    log: [u8; 256],
}

impl Gf256 {
    fn new() -> Self {
        let mut exp = [0u8; 512];
        let mut log = [0u8; 256];
        let mut value: u16 = 1;
        for i in 0..255usize {
            let byte = value as u8;
            exp[i] = byte;
            exp[i + 255] = byte;
            log[byte as usize] = i as u8;
            value <<= 1;
            if (value & 0x100) != 0 {
                value ^= 0x11D;
            }
        }
        Self { exp, log }
    }

    #[inline]
    fn mul(&self, a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 {
            return 0;
        }
        self.exp[usize::from(self.log[usize::from(a)]) + usize::from(self.log[usize::from(b)])]
    }

    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    fn div(&self, a: u8, b: u8) -> Option<u8> {
        if b == 0 {
            return None;
        }
        if a == 0 {
            return Some(0);
        }
        let idx =
            usize::from(self.log[usize::from(a)]) + 255 - usize::from(self.log[usize::from(b)]);
        Some(self.exp[idx])
    }

    /// 生成 `degree` 阶 Reed-Solomon 生成多项式（最高次项系数在索引 0）。
    fn generator_poly(&self, degree: usize) -> Vec<u8> {
        let mut poly = Vec::with_capacity(degree + 1);
        poly.push(1);
        for i in 0..degree {
            let root = self.exp[i];
            let mut next = vec![0u8; poly.len() + 1];
            for (idx, &coeff) in poly.iter().enumerate() {
                next[idx] ^= coeff;
                next[idx + 1] ^= self.mul(coeff, root);
            }
            poly = next;
        }
        poly
    }

    /// 计算 `data * x^ecc_len mod g(x)` 的 Reed-Solomon 纠错码字。
    fn rs_remainder(&self, data: &[u8], ecc_len: usize) -> Vec<u8> {
        let generator = self.generator_poly(ecc_len);
        let mut rem = vec![0u8; ecc_len];
        for &byte in data {
            let factor = byte ^ rem[0];
            rem.rotate_left(1);
            if let Some(last) = rem.last_mut() {
                *last = 0;
            }
            if factor != 0 {
                for j in 0..ecc_len {
                    rem[j] ^= self.mul(generator[j + 1], factor);
                }
            }
        }
        rem
    }
}

/// 比特流写入器（高位优先）。
struct BitWriter {
    bytes: Vec<u8>,
    bit_len: usize,
}

impl BitWriter {
    fn with_capacity_bytes(cap: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(cap),
            bit_len: 0,
        }
    }

    fn push_bits(&mut self, value: u32, count: usize) {
        for shift in (0..count).rev() {
            let bit = ((value >> shift) & 1) as u8;
            let byte_idx = self.bit_len / 8;
            let bit_in_byte = 7 - (self.bit_len % 8);
            if byte_idx == self.bytes.len() {
                self.bytes.push(0);
            }
            self.bytes[byte_idx] |= bit << bit_in_byte;
            self.bit_len += 1;
        }
    }
}

fn encode_data_codewords(
    data: &[u8],
    spec: VersionSpec,
    ecc: EccLevel,
) -> Result<Vec<u8>, QrError> {
    let total_bytes = spec.total_data_codewords();
    let total_bits = total_bytes * 8;
    let mut writer = BitWriter::with_capacity_bytes(total_bytes);

    // Byte 模式指示符：0100
    writer.push_bits(0b0100, 4);
    let count_bits = spec.count_bits();
    let data_len =
        u32::try_from(data.len()).map_err(|_| QrError::Internal("数据长度超出 u32 范围"))?;
    writer.push_bits(data_len, count_bits);
    for &byte in data {
        writer.push_bits(u32::from(byte), 8);
    }

    if writer.bit_len > total_bits {
        return Err(QrError::DataTooLong {
            len: data.len(),
            max_bytes: spec.max_byte_len(),
            ecc,
        });
    }

    // 终止符（最多 4 个 0 位）并按字节对齐。
    let terminator = (total_bits - writer.bit_len).min(4);
    if terminator > 0 {
        writer.push_bits(0, terminator);
    }
    let align_bits = (8 - (writer.bit_len % 8)) % 8;
    if align_bits > 0 {
        writer.push_bits(0, align_bits);
    }

    // 交替填充码字 0xEC / 0x11 至容量上限。
    let mut pad_toggle = false;
    while writer.bytes.len() < total_bytes {
        writer.bytes.push(if pad_toggle { 0x11 } else { 0xEC });
        pad_toggle = !pad_toggle;
    }
    Ok(writer.bytes)
}

fn build_interleaved_codewords(data_codewords: &[u8], spec: VersionSpec) -> Vec<u8> {
    let gf = Gf256::new();
    let total_blocks = spec.g1_blocks + spec.g2_blocks;
    let mut data_blocks: Vec<&[u8]> = Vec::with_capacity(total_blocks);
    let mut ecc_blocks: Vec<Vec<u8>> = Vec::with_capacity(total_blocks);

    let mut offset = 0usize;
    for _ in 0..spec.g1_blocks {
        let block = &data_codewords[offset..offset + spec.g1_data];
        offset += spec.g1_data;
        ecc_blocks.push(gf.rs_remainder(block, spec.ecc_per_block));
        data_blocks.push(block);
    }
    for _ in 0..spec.g2_blocks {
        let block = &data_codewords[offset..offset + spec.g2_data];
        offset += spec.g2_data;
        ecc_blocks.push(gf.rs_remainder(block, spec.ecc_per_block));
        data_blocks.push(block);
    }

    let max_data_len = spec.g1_data.max(spec.g2_data);
    let mut out = Vec::with_capacity(spec.total_data_codewords() + spec.total_ecc_codewords());
    for col in 0..max_data_len {
        for block in &data_blocks {
            if let Some(&byte) = block.get(col) {
                out.push(byte);
            }
        }
    }
    for col in 0..spec.ecc_per_block {
        for block in &ecc_blocks {
            if let Some(&byte) = block.get(col) {
                out.push(byte);
            }
        }
    }
    out
}

/// BCH(15, 5) 格式信息编码并 XOR 固定掩码 `0x5412`（ISO/IEC 18004 §7.9）。
fn format_info_bits(ecc: EccLevel, mask: u8) -> u16 {
    let data = (ecc.format_bits() << 3) | u16::from(mask & 0b111);
    let mut rem = data << 10;
    const GEN: u16 = 0b101_0011_0111; // 0x537
    for bit in (10..=14).rev() {
        if ((rem >> bit) & 1) != 0 {
            rem ^= GEN << (bit - 10);
        }
    }
    ((data << 10) | (rem & 0x3FF)) ^ 0x5412
}

/// BCH(18, 6) 版本信息编码（仅 Version 7–10 使用，ISO/IEC 18004 §7.10）。
fn version_info_bits(version: u8) -> u32 {
    let data = u32::from(version);
    let mut rem = data << 12;
    const GEN: u32 = 0b1_1111_0010_0101; // 0x1F25
    for bit in (12..=17).rev() {
        if ((rem >> bit) & 1) != 0 {
            rem ^= GEN << (bit - 12);
        }
    }
    (data << 12) | (rem & 0xFFF)
}

#[inline]
fn mask_bit(mask: u8, x: usize, y: usize) -> bool {
    match mask {
        0 => (y + x).is_multiple_of(2),
        1 => y.is_multiple_of(2),
        2 => x.is_multiple_of(3),
        3 => (y + x).is_multiple_of(3),
        4 => (y / 2 + x / 3).is_multiple_of(2),
        5 => ((y * x) % 2) + ((y * x) % 3) == 0,
        6 => (((y * x) % 2) + ((y * x) % 3)).is_multiple_of(2),
        7 => (((y + x) % 2) + ((y * x) % 3)).is_multiple_of(2),
        _ => false,
    }
}

struct MatrixBuilder {
    size: usize,
    modules: Vec<bool>,
    reserved: Vec<bool>,
}

impl MatrixBuilder {
    fn new(size: usize) -> Self {
        let count = size * size;
        Self {
            size,
            modules: vec![false; count],
            reserved: vec![false; count],
        }
    }

    #[inline]
    fn set_function(&mut self, x: usize, y: usize, dark: bool) {
        if x < self.size && y < self.size {
            let idx = y * self.size + x;
            self.modules[idx] = dark;
            self.reserved[idx] = true;
        }
    }

    fn place_finder_with_separator(&mut self, origin_x: isize, origin_y: isize) {
        let size = self.size as isize;
        for dy in -1..=7isize {
            for dx in -1..=7isize {
                let x = origin_x + dx;
                let y = origin_y + dy;
                if x < 0 || y < 0 || x >= size || y >= size {
                    continue;
                }
                let in_finder = (0..=6).contains(&dx) && (0..=6).contains(&dy);
                let dark = in_finder
                    && (dx == 0
                        || dx == 6
                        || dy == 0
                        || dy == 6
                        || ((2..=4).contains(&dx) && (2..=4).contains(&dy)));
                self.set_function(x as usize, y as usize, dark);
            }
        }
    }

    fn place_alignment(&mut self, cx: usize, cy: usize) {
        for dy in -2..=2isize {
            for dx in -2..=2isize {
                let dark = dx.abs() == 2 || dy.abs() == 2 || (dx == 0 && dy == 0);
                let x = (cx as isize + dx) as usize;
                let y = (cy as isize + dy) as usize;
                self.set_function(x, y, dark);
            }
        }
    }

    fn reserve_function_patterns(&mut self, version: u8) {
        let size = self.size;
        // 三个 7×7 定位图形及其 1 模块白色分隔带。
        self.place_finder_with_separator(0, 0);
        self.place_finder_with_separator((size - 7) as isize, 0);
        self.place_finder_with_separator(0, (size - 7) as isize);

        // 对齐图形（跳过与定位图形分隔带重叠的三个角坐标）。
        let centers = alignment_centers(version);
        for &cy in centers {
            for &cx in centers {
                if !self.reserved[cy * size + cx] {
                    self.place_alignment(cx, cy);
                }
            }
        }

        // 定时图形（第 6 行与第 6 列交替黑白，起止均避开分隔带）。
        for i in 8..(size - 8) {
            let dark = i.is_multiple_of(2);
            self.set_function(i, 6, dark);
            self.set_function(6, i, dark);
        }

        // 固定深色模块 (8, 4 * version + 9) == (8, size - 8)。
        self.set_function(8, size - 8, true);

        // 预留两份格式信息区域（具体掩码位在掩码评估时写入）。
        for i in 0..=8 {
            if i != 6 {
                self.set_function(i, 8, false);
                self.set_function(8, i, false);
            }
        }
        for i in 0..7 {
            self.set_function(8, size - 1 - i, false);
        }
        for i in 0..8 {
            self.set_function(size - 8 + i, 8, false);
        }

        // Version 7–10 写入两份 18 位版本信息。
        if version >= 7 {
            let info = version_info_bits(version);
            for i in 0..18usize {
                let dark = ((info >> i) & 1) != 0;
                let a = size - 11 + (i % 3);
                let b = i / 3;
                self.set_function(b, a, dark);
                self.set_function(a, b, dark);
            }
        }
    }

    fn place_codewords(&mut self, codewords: &[u8], remainder_bits: usize) -> Result<(), QrError> {
        let size = self.size;
        let total_bits = codewords.len() * 8 + remainder_bits;
        let mut bit_idx = 0usize;
        let mut col = size as isize - 1;
        let mut upward = true;

        while col > 0 {
            if col == 6 {
                col -= 1;
            }
            for step in 0..size {
                let y = if upward { size - 1 - step } else { step };
                for offset in 0..=1isize {
                    let x = (col - offset) as usize;
                    let idx = y * size + x;
                    if self.reserved[idx] {
                        continue;
                    }
                    let dark = if bit_idx < codewords.len() * 8 {
                        let byte = codewords[bit_idx / 8];
                        let shift = 7 - (bit_idx % 8);
                        ((byte >> shift) & 1) != 0
                    } else {
                        false
                    };
                    self.modules[idx] = dark;
                    bit_idx += 1;
                }
            }
            upward = !upward;
            col -= 2;
        }

        if bit_idx != total_bits {
            return Err(QrError::Internal("数据模块容量与码字位长不一致"));
        }
        Ok(())
    }
}

fn write_format_info(modules: &mut [bool], size: usize, ecc: EccLevel, mask: u8) {
    let bits = format_info_bits(ecc, mask);
    // 按 bit 0..=14 顺序（bit 14 为 MSB）写入 ISO/IEC 18004 Figure 25 两份格式信息。
    const TOP_LEFT: [(usize, usize); 15] = [
        (8, 0),
        (8, 1),
        (8, 2),
        (8, 3),
        (8, 4),
        (8, 5),
        (8, 7),
        (8, 8),
        (7, 8),
        (5, 8),
        (4, 8),
        (3, 8),
        (2, 8),
        (1, 8),
        (0, 8),
    ];
    for (i, &(x, y)) in TOP_LEFT.iter().enumerate() {
        modules[y * size + x] = ((bits >> i) & 1) != 0;
    }
    for i in 0..8usize {
        modules[8 * size + (size - 1 - i)] = ((bits >> i) & 1) != 0;
    }
    for i in 8..15usize {
        modules[(size - 15 + i) * size + 8] = ((bits >> i) & 1) != 0;
    }
}

/// ISO/IEC 18004 §7.8.3 四项掩码惩罚打分（越低越优）。
fn penalty_score(modules: &[bool], size: usize) -> u32 {
    let mut score = 0u32;

    // 规则 1：同行/同列连续 >= 5 个同色模块。
    for y in 0..size {
        let mut run_len = 1u32;
        for x in 1..size {
            if modules[y * size + x] == modules[y * size + (x - 1)] {
                run_len += 1;
            } else {
                if run_len >= 5 {
                    score += 3 + (run_len - 5);
                }
                run_len = 1;
            }
        }
        if run_len >= 5 {
            score += 3 + (run_len - 5);
        }
    }
    for x in 0..size {
        let mut run_len = 1u32;
        for y in 1..size {
            if modules[y * size + x] == modules[(y - 1) * size + x] {
                run_len += 1;
            } else {
                if run_len >= 5 {
                    score += 3 + (run_len - 5);
                }
                run_len = 1;
            }
        }
        if run_len >= 5 {
            score += 3 + (run_len - 5);
        }
    }

    // 规则 2：每个 2×2 同色块加 3 分。
    for y in 0..(size - 1) {
        for x in 0..(size - 1) {
            let color = modules[y * size + x];
            if modules[y * size + (x + 1)] == color
                && modules[(y + 1) * size + x] == color
                && modules[(y + 1) * size + (x + 1)] == color
            {
                score += 3;
            }
        }
    }

    // 规则 3：行/列出现伪定位符 10111010000 或 00001011101 各加 40 分。
    const PATTERN_A: [bool; 11] = [
        true, false, true, true, true, false, true, false, false, false, false,
    ];
    const PATTERN_B: [bool; 11] = [
        false, false, false, false, true, false, true, true, true, false, true,
    ];
    if size >= 11 {
        for y in 0..size {
            for x in 0..=(size - 11) {
                let mut match_a = true;
                let mut match_b = true;
                for k in 0..11 {
                    let bit = modules[y * size + x + k];
                    match_a &= bit == PATTERN_A[k];
                    match_b &= bit == PATTERN_B[k];
                }
                if match_a || match_b {
                    score += 40;
                }
            }
        }
        for x in 0..size {
            for y in 0..=(size - 11) {
                let mut match_a = true;
                let mut match_b = true;
                for k in 0..11 {
                    let bit = modules[(y + k) * size + x];
                    match_a &= bit == PATTERN_A[k];
                    match_b &= bit == PATTERN_B[k];
                }
                if match_a || match_b {
                    score += 40;
                }
            }
        }
    }

    // 规则 4：深色模块占比偏离 50% 的 5% 步进惩罚。
    let dark = modules.iter().filter(|&&m| m).count() as i64;
    let total = modules.len() as i64;
    let k = (2 * dark - total).abs() * 10 / total;
    score += (k as u32) * 10;

    score
}

/// 将任意字节序列以 Byte 模式编码为 QR Code（自动选择 Version 1–10 最小版本与最优掩码）。
pub fn encode(data: &[u8], ecc: EccLevel) -> Result<QrMatrix, QrError> {
    let spec = select_spec(data.len(), ecc)?;
    let data_codewords = encode_data_codewords(data, spec, ecc)?;
    let interleaved = build_interleaved_codewords(&data_codewords, spec);

    let size = spec.size();
    let mut builder = MatrixBuilder::new(size);
    builder.reserve_function_patterns(spec.version);
    builder.place_codewords(&interleaved, spec.remainder_bits)?;

    let mut best_modules = Vec::new();
    let mut best_score = u32::MAX;
    for mask in 0..8u8 {
        let mut candidate = builder.modules.clone();
        for y in 0..size {
            for x in 0..size {
                let idx = y * size + x;
                if !builder.reserved[idx] && mask_bit(mask, x, y) {
                    candidate[idx] = !candidate[idx];
                }
            }
        }
        write_format_info(&mut candidate, size, ecc, mask);
        let score = penalty_score(&candidate, size);
        if score < best_score {
            best_score = score;
            best_modules = candidate;
        }
    }

    Ok(QrMatrix {
        size,
        modules: best_modules,
    })
}

/// 将 UTF-8 文本以 Byte 模式编码为指定纠错等级的 QR Code。
pub fn encode_str(text: &str, ecc: EccLevel) -> Result<QrMatrix, QrError> {
    encode(text.as_bytes(), ecc)
}

/// 使用推荐的 `EccLevel::M` 编码 UTF-8 文本。
pub fn encode_default(text: &str) -> Result<QrMatrix, QrError> {
    encode_str(text, EccLevel::M)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_finder_geometry(matrix: &QrMatrix, origin_x: usize, origin_y: usize) {
        for dy in 0..7 {
            for dx in 0..7 {
                let expected = dx == 0
                    || dx == 6
                    || dy == 0
                    || dy == 6
                    || ((2..=4).contains(&dx) && (2..=4).contains(&dy));
                assert_eq!(
                    matrix.get(origin_x + dx, origin_y + dy),
                    expected,
                    "finder mismatch at origin=({origin_x},{origin_y}) delta=({dx},{dy})"
                );
            }
        }
    }

    #[test]
    fn gf256_arithmetic_and_reed_solomon_vectors() {
        let gf = Gf256::new();
        assert_eq!(gf.mul(0, 123), 0);
        assert_eq!(gf.mul(1, 0xAB), 0xAB);
        // 0x53 * 0xCA = 0x01 in GF(2^8) with poly 0x11D
        for a in 1..=255u8 {
            let inv = gf.div(1, a).expect("non-zero inverse");
            assert_eq!(gf.mul(a, inv), 1, "inverse failed for {a}");
            assert_eq!(gf.div(a, a), Some(1));
        }
        assert_eq!(gf.div(5, 0), None);
        assert_eq!(gf.div(0, 7), Some(0));

        // 10-byte RS generator poly (ISO/IEC 18004 Annex A / Thonky V1-M)
        // [alpha^0, alpha^251, alpha^67, alpha^46, alpha^61, alpha^118, alpha^70, alpha^64, alpha^94, alpha^32, alpha^45]
        let gen10 = gf.generator_poly(10);
        assert_eq!(gen10.len(), 11);
        assert_eq!(gen10[0], 1);
        assert_eq!(gen10[1], gf.exp[251]);
        assert_eq!(gen10[10], gf.exp[45]);

        // Byte mode "Hello, world!" (13 bytes) V1-M 纠错码字校验（poly 0x11D）。
        let data =
            encode_data_codewords(b"Hello, world!", SPECS_M[0], EccLevel::M).expect("v1-m data");
        assert_eq!(data.len(), 16);
        let ecc = gf.rs_remainder(&data, 10);
        assert_eq!(ecc.len(), 10);
        // 将 [data || ecc] 代入 RS 生成多项式所有根 alpha^0..alpha^9，余数必须全为 0。
        for root_idx in 0..10 {
            let root = gf.exp[root_idx];
            let mut eval = 0u8;
            for &byte in data.iter().chain(ecc.iter()) {
                eval = gf.mul(eval, root) ^ byte;
            }
            assert_eq!(eval, 0, "syndrome non-zero at alpha^{root_idx}");
        }
    }

    #[test]
    fn format_and_version_bch_match_iso_vectors() {
        // ISO/IEC 18004 Annex C：
        // M + mask 0 -> data=00000 -> BCH=0 -> XOR 0x5412 = 0x5412
        assert_eq!(format_info_bits(EccLevel::M, 0), 0x5412);
        // L + mask 0 -> 0x77C4
        assert_eq!(format_info_bits(EccLevel::L, 0), 0x77C4);
        // L + mask 4 -> 0x662F
        assert_eq!(format_info_bits(EccLevel::L, 4), 0x662F);
        // M + mask 4 -> 0x45F9
        assert_eq!(format_info_bits(EccLevel::M, 4), 0x45F9);
        // ISO/IEC 18004 Annex D：Version 7 = 0x07C94, Version 10 = 0x0A4D3
        assert_eq!(version_info_bits(7), 0x07C94);
        assert_eq!(version_info_bits(10), 0x0A4D3);
    }

    #[test]
    fn version_selection_capacity_and_module_count_match_iso_table() {
        let expected_l = [17, 32, 53, 78, 106, 134, 154, 192, 230, 271];
        let expected_m = [14, 26, 42, 62, 84, 106, 122, 152, 180, 213];
        for (i, &cap) in expected_l.iter().enumerate() {
            assert_eq!(SPECS_L[i].max_byte_len(), cap, "V{} L cap", i + 1);
            let spec = SPECS_L[i];
            let mut builder = MatrixBuilder::new(spec.size());
            builder.reserve_function_patterns(spec.version);
            let free = builder.reserved.iter().filter(|&&r| !r).count();
            let needed = (spec.total_data_codewords() + spec.total_ecc_codewords()) * 8
                + spec.remainder_bits;
            assert_eq!(free, needed, "V{} L free modules", i + 1);
        }
        for (i, &cap) in expected_m.iter().enumerate() {
            assert_eq!(SPECS_M[i].max_byte_len(), cap, "V{} M cap", i + 1);
            let spec = SPECS_M[i];
            let mut builder = MatrixBuilder::new(spec.size());
            builder.reserve_function_patterns(spec.version);
            let free = builder.reserved.iter().filter(|&&r| !r).count();
            let needed = (spec.total_data_codewords() + spec.total_ecc_codewords()) * 8
                + spec.remainder_bits;
            assert_eq!(free, needed, "V{} M free modules", i + 1);
        }

        // 边界版本切换
        assert_eq!(select_spec(14, EccLevel::M).expect("v1").version, 1);
        assert_eq!(select_spec(15, EccLevel::M).expect("v2").version, 2);
        assert_eq!(select_spec(213, EccLevel::M).expect("v10").version, 10);
        assert_eq!(max_byte_capacity(EccLevel::M), 213);
        assert_eq!(max_byte_capacity(EccLevel::L), 271);

        // 超限 fail-closed
        let err_m = encode(&vec![b'a'; 214], EccLevel::M).expect_err("must reject 214 for M");
        assert!(matches!(
            err_m,
            QrError::DataTooLong {
                len: 214,
                max_bytes: 213,
                ecc: EccLevel::M
            }
        ));
        let err_l = encode(&vec![b'a'; 272], EccLevel::L).expect_err("must reject 272 for L");
        assert!(matches!(
            err_l,
            QrError::DataTooLong {
                len: 272,
                max_bytes: 271,
                ecc: EccLevel::L
            }
        ));
    }

    #[test]
    fn encodes_pairing_urls_with_valid_finders_timing_and_determinism() {
        let urls = [
            "https://relay.example.com/remote/v4?app_version=0.1.0&sid=dev_abc123&mid=mid-42&name=Desk",
            "nibi://relay/pair?sid=dev_xyz789&mid=host-01&name=My%20Workstation",
            "https://example.com/remote?code=ABCD1234",
            "",
        ];
        for url in urls {
            let qr = encode_default(url).expect("encode pairing url");
            let qr2 = encode_default(url).expect("deterministic re-encode");
            assert_eq!(qr, qr2, "encoding must be deterministic for {url}");
            assert_eq!(qr.modules.len(), qr.size * qr.size);
            assert!(qr.version().is_some());

            // 定位符 7×7 外框与 3×3 实心中心校验
            assert_finder_geometry(&qr, 0, 0);
            assert_finder_geometry(&qr, qr.size - 7, 0);
            assert_finder_geometry(&qr, 0, qr.size - 7);

            // 1 模块白色分隔带
            for i in 0..8 {
                assert!(!qr.get(7, i));
                assert!(!qr.get(i, 7));
                assert!(!qr.get(qr.size - 8, i));
                assert!(!qr.get(i, qr.size - 8));
            }

            // 定时图形交替黑白（起止于 8..size-8）
            for i in 8..(qr.size - 8) {
                assert_eq!(qr.get(i, 6), i % 2 == 0);
                assert_eq!(qr.get(6, i), i % 2 == 0);
            }

            // 固定深色模块
            assert!(qr.get(8, qr.size - 8));

            // 静区与 ASCII 输出尺寸一致性
            let ascii = qr.to_ascii();
            let lines: Vec<&str> = ascii.lines().collect();
            assert_eq!(lines.len(), qr.size + 8);
            assert_eq!(lines[0].len(), (qr.size + 8) * 2);
            assert!(lines[0].chars().all(|c| c == ' '));
        }
    }

    #[test]
    fn encodes_version_10_max_capacity_with_16_bit_count() {
        let payload = "x".repeat(213);
        let qr = encode_str(&payload, EccLevel::M).expect("v10-m max");
        assert_eq!(qr.version(), Some(10));
        assert_eq!(qr.size, 57);
        assert_finder_geometry(&qr, 0, 0);
        assert_finder_geometry(&qr, 50, 0);
        assert_finder_geometry(&qr, 0, 50);

        let payload_l = "y".repeat(271);
        let qr_l = encode_str(&payload_l, EccLevel::L).expect("v10-l max");
        assert_eq!(qr_l.version(), Some(10));
        assert_eq!(qr_l.size, 57);
    }

    #[test]
    fn format_info_copies_in_matrix_match_each_other() {
        let qr =
            encode_default("https://relay.example.com/remote/v4?sid=dev_1&mid=m1").expect("qr");
        let size = qr.size;
        let top_left = [
            (8, 0),
            (8, 1),
            (8, 2),
            (8, 3),
            (8, 4),
            (8, 5),
            (8, 7),
            (8, 8),
            (7, 8),
            (5, 8),
            (4, 8),
            (3, 8),
            (2, 8),
            (1, 8),
            (0, 8),
        ];
        let mut extracted_a = 0u16;
        let mut extracted_b = 0u16;
        for (i, &(x, y)) in top_left.iter().enumerate() {
            if qr.get(x, y) {
                extracted_a |= 1 << i;
            }
            let (bx, by) = if i < 8 {
                (size - 1 - i, 8)
            } else {
                (8, size - 15 + i)
            };
            if qr.get(bx, by) {
                extracted_b |= 1 << i;
            }
        }
        assert_eq!(extracted_a, extracted_b);
        // 确认该格式字属于合法的 EccLevel::M (mask 0..8) 集合
        let valid: Vec<u16> = (0..8u8).map(|m| format_info_bits(EccLevel::M, m)).collect();
        assert!(valid.contains(&extracted_a));
    }

    #[test]
    fn encodes_utf8_multibyte_text() {
        let qr = encode_default("手机远控配对：你好 NIBI").expect("utf8 qr");
        assert!(qr.size >= 25);
        assert_finder_geometry(&qr, 0, 0);
    }

    #[test]
    fn penalty_score_prefers_balanced_over_uniform() {
        let size = 21;
        let all_dark = vec![true; size * size];
        let mut checker = vec![false; size * size];
        for y in 0..size {
            for x in 0..size {
                checker[y * size + x] = (x + y) % 2 == 0;
            }
        }
        assert!(penalty_score(&checker, size) < penalty_score(&all_dark, size));
    }
}
