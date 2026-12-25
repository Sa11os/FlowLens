//! Pure-Rust MaxMind DB (`.mmdb`) binary reader for GeoLite2-City, GeoLite2-Country,
//! DB-IP, and compatible MMDB files. Zero external dependencies, bounds-checked.
use anyhow::{Context, Result, bail, ensure};
use std::{collections::HashMap, fs, net::IpAddr, path::Path};

const METADATA_MARKER: &[u8] = b"\xab\xcd\xefMaxMind.com";
const DATA_SEPARATOR_SIZE: usize = 16;
const MAX_MMDB_BYTES: u64 = 256 * 1024 * 1024;
const MAX_DECODE_DEPTH: usize = 16;

#[derive(Debug, Clone)]
pub struct MmdbMetadata {
    pub node_count: u32,
    pub record_size: u16,
    pub ip_version: u16,
    pub database_type: String,
    pub build_epoch: u64,
}

#[derive(Debug, Clone, Default)]
pub struct MmdbRecord {
    pub iso_code: String,
    pub country_zh: String,
    pub country_en: String,
    pub region_zh: String,
    pub region_en: String,
    pub city_zh: String,
    pub city_en: String,
    pub isp: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

pub struct MmdbReader {
    data: Vec<u8>,
    meta: MmdbMetadata,
    data_start: usize,
    ipv4_start_node: u32,
}

#[derive(Debug, Clone)]
enum Val {
    Str(String),
    Double(f64),
    Float(f32),
    Uint(u64),
    Int(i32),
    Bool,
    Map(HashMap<String, Val>),
    Array(Vec<Val>),
    Bytes,
}

impl Val {
    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }
    fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Uint(n) => Some(*n),
            Self::Int(n) if *n >= 0 => Some(*n as u64),
            _ => None,
        }
    }
    fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Double(v) if v.is_finite() => Some(*v),
            Self::Float(v) if v.is_finite() => Some(f64::from(*v)),
            _ => None,
        }
    }
    fn as_map(&self) -> Option<&HashMap<String, Val>> {
        match self {
            Self::Map(m) => Some(m),
            _ => None,
        }
    }
    fn as_array(&self) -> Option<&[Val]> {
        match self {
            Self::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }
}

impl MmdbReader {
    pub fn open(path: &Path) -> Result<Self> {
        let len = fs::metadata(path)
            .with_context(|| format!("无法读取 MMDB 文件 {}", path.display()))?
            .len();
        ensure!(
            len > 0 && len <= MAX_MMDB_BYTES,
            "MMDB 文件体积无效（上限 256 MiB）"
        );
        let bytes = fs::read(path).with_context(|| format!("读取 MMDB 失败 {}", path.display()))?;
        Self::from_bytes(bytes)
    }

    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        let search_start = data.len().saturating_sub(128 * 1024);
        let marker_pos = rfind_bytes(&data[search_start..], METADATA_MARKER)
            .map(|rel| search_start + rel)
            .context("文件不是有效的 MaxMind MMDB 数据库")?;
        let meta_offset = marker_pos + METADATA_MARKER.len();
        let (meta_val, _) = decode_value(&data, meta_offset, meta_offset, 0)?;
        let meta_map = meta_val.as_map().context("MMDB 元数据格式错误")?;
        let node_count = meta_map
            .get("node_count")
            .and_then(Val::as_u64)
            .context("MMDB 缺少 node_count")? as u32;
        let record_size = meta_map
            .get("record_size")
            .and_then(Val::as_u64)
            .context("MMDB 缺少 record_size")? as u16;
        ensure!(
            matches!(record_size, 24 | 28 | 32),
            "不支持的 MMDB record_size: {record_size}"
        );
        let ip_version = meta_map
            .get("ip_version")
            .and_then(Val::as_u64)
            .unwrap_or(6) as u16;
        let database_type = meta_map
            .get("database_type")
            .and_then(Val::as_str)
            .unwrap_or("MMDB")
            .to_owned();
        let build_epoch = meta_map
            .get("build_epoch")
            .and_then(Val::as_u64)
            .unwrap_or(0);

        let node_bytes = usize::from(record_size) * 2 / 8;
        let tree_size = (node_count as usize)
            .checked_mul(node_bytes)
            .context("MMDB 树体积溢出")?;
        let data_start = tree_size
            .checked_add(DATA_SEPARATOR_SIZE)
            .context("MMDB 数据段偏移溢出")?;
        ensure!(data_start <= marker_pos, "MMDB 索引树越界");

        let mut reader = Self {
            data,
            meta: MmdbMetadata {
                node_count,
                record_size,
                ip_version,
                database_type,
                build_epoch,
            },
            data_start,
            ipv4_start_node: 0,
        };
        if reader.meta.ip_version == 6 {
            reader.ipv4_start_node = reader.find_ipv4_start_node();
        }
        Ok(reader)
    }

    pub fn metadata(&self) -> &MmdbMetadata {
        &self.meta
    }

    pub fn byte_len(&self) -> usize {
        self.data.len()
    }

    fn find_ipv4_start_node(&self) -> u32 {
        let mut node = 0u32;
        for _ in 0..96 {
            if node >= self.meta.node_count {
                break;
            }
            match self.read_node(node, false) {
                Some(next) => node = next,
                None => break,
            }
        }
        node
    }

    fn read_node(&self, node: u32, right: bool) -> Option<u32> {
        let rs = usize::from(self.meta.record_size);
        let node_bytes = rs * 2 / 8;
        let base = (node as usize).checked_mul(node_bytes)?;
        let slice = self.data.get(base..base + node_bytes)?;
        match self.meta.record_size {
            24 => {
                let off = if right { 3 } else { 0 };
                Some(
                    (u32::from(slice[off]) << 16)
                        | (u32::from(slice[off + 1]) << 8)
                        | u32::from(slice[off + 2]),
                )
            }
            28 => {
                let mid = slice[3];
                if right {
                    Some(
                        (u32::from(mid & 0x0f) << 24)
                            | (u32::from(slice[4]) << 16)
                            | (u32::from(slice[5]) << 8)
                            | u32::from(slice[6]),
                    )
                } else {
                    Some(
                        (u32::from(mid >> 4) << 24)
                            | (u32::from(slice[0]) << 16)
                            | (u32::from(slice[1]) << 8)
                            | u32::from(slice[2]),
                    )
                }
            }
            32 => {
                let off = if right { 4 } else { 0 };
                Some(u32::from_be_bytes([
                    slice[off],
                    slice[off + 1],
                    slice[off + 2],
                    slice[off + 3],
                ]))
            }
            _ => None,
        }
    }

    pub fn lookup(&self, raw: IpAddr) -> Option<MmdbRecord> {
        let ip = raw.to_canonical();
        let (mut node, bytes): (u32, &[u8]) = match ip {
            IpAddr::V4(v4) => {
                let octets = v4.octets();
                return self.walk_bits(self.ipv4_start_node, &octets);
            }
            IpAddr::V6(v6) => {
                if self.meta.ip_version != 6 {
                    return None;
                }
                let octets = v6.octets();
                return self.walk_bits(0, &octets);
            }
        };
        #[allow(unreachable_code)]
        {
            let _ = (&mut node, bytes);
            None
        }
    }

    fn walk_bits(&self, start_node: u32, octets: &[u8]) -> Option<MmdbRecord> {
        let mut node = start_node;
        let count = self.meta.node_count;
        if node < count {
            'outer: for &byte in octets {
                for bit in (0..8).rev() {
                    let right = ((byte >> bit) & 1) != 0;
                    node = self.read_node(node, right)?;
                    if node >= count {
                        break 'outer;
                    }
                }
            }
        }
        if node <= count {
            return None;
        }
        let resolved = (node as usize)
            .checked_sub(count as usize)?
            .checked_sub(DATA_SEPARATOR_SIZE)?;
        let offset = self.data_start.checked_add(resolved)?;
        let (val, _) = decode_value(&self.data, offset, self.data_start, 0).ok()?;
        extract_record(&val)
    }
}

fn rfind_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .rposition(|window| window == needle)
}

fn read_size(data: &[u8], pos: &mut usize, raw_size: usize) -> Result<usize> {
    match raw_size {
        0..=28 => Ok(raw_size),
        29 => {
            let b = *data.get(*pos).context("MMDB size29 越界")?;
            *pos += 1;
            Ok(29 + usize::from(b))
        }
        30 => {
            let s = data.get(*pos..*pos + 2).context("MMDB size30 越界")?;
            *pos += 2;
            Ok(285 + usize::from(u16::from_be_bytes([s[0], s[1]])))
        }
        31 => {
            let s = data.get(*pos..*pos + 3).context("MMDB size31 越界")?;
            *pos += 3;
            let n = (usize::from(s[0]) << 16) | (usize::from(s[1]) << 8) | usize::from(s[2]);
            Ok(65821 + n)
        }
        _ => bail!("无效 MMDB 长度字段"),
    }
}

fn read_be_uint(bytes: &[u8]) -> u64 {
    let mut out = 0u64;
    for &b in bytes {
        out = (out << 8) | u64::from(b);
    }
    out
}

fn decode_value(
    data: &[u8],
    offset: usize,
    data_start: usize,
    depth: usize,
) -> Result<(Val, usize)> {
    ensure!(depth <= MAX_DECODE_DEPTH, "MMDB 嵌套过深");
    let ctrl = *data.get(offset).context("MMDB 控制字节越界")?;
    let mut pos = offset + 1;
    let mut kind = ctrl >> 5;
    let size_bits = usize::from(ctrl & 0x1f);

    if kind == 1 {
        // Pointer
        let ptr_size = (size_bits >> 3) & 0x03;
        let low3 = size_bits & 0x07;
        let ptr_offset = match ptr_size {
            0 => {
                let b = *data.get(pos).context("MMDB ptr0 越界")?;
                pos += 1;
                (low3 << 8) | usize::from(b)
            }
            1 => {
                let s = data.get(pos..pos + 2).context("MMDB ptr1 越界")?;
                pos += 2;
                ((low3 << 16) | (usize::from(s[0]) << 8) | usize::from(s[1])) + 2048
            }
            2 => {
                let s = data.get(pos..pos + 3).context("MMDB ptr2 越界")?;
                pos += 3;
                ((low3 << 24)
                    | (usize::from(s[0]) << 16)
                    | (usize::from(s[1]) << 8)
                    | usize::from(s[2]))
                    + 526_336
            }
            3 => {
                let s = data.get(pos..pos + 4).context("MMDB ptr3 越界")?;
                pos += 4;
                u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize
            }
            _ => unreachable!(),
        };
        let target = data_start
            .checked_add(ptr_offset)
            .context("MMDB 指针偏移溢出")?;
        let (val, _) = decode_value(data, target, data_start, depth + 1)?;
        return Ok((val, pos));
    }

    if kind == 0 {
        // Extended type
        let ext = *data.get(pos).context("MMDB 扩展类型越界")?;
        pos += 1;
        kind = ext + 7;
    }

    let size = if kind == 14 {
        size_bits
    } else {
        read_size(data, &mut pos, size_bits)?
    };

    match kind {
        2 => {
            // UTF-8 string
            let bytes = data.get(pos..pos + size).context("MMDB 字符串越界")?;
            let text = String::from_utf8_lossy(bytes).into_owned();
            Ok((Val::Str(text), pos + size))
        }
        3 => {
            // IEEE 754 double (8 bytes)
            ensure!(size == 8, "MMDB double 长度无效");
            let s = data.get(pos..pos + 8).context("MMDB double 越界")?;
            let v = f64::from_be_bytes(s.try_into().unwrap());
            Ok((Val::Double(v), pos + 8))
        }
        4 => {
            // Bytes
            let _ = data.get(pos..pos + size).context("MMDB bytes 越界")?;
            Ok((Val::Bytes, pos + size))
        }
        5 | 6 | 9 => {
            // uint16 / uint32 / uint64
            ensure!(size <= 8, "MMDB uint 长度无效");
            let s = data.get(pos..pos + size).context("MMDB uint 越界")?;
            Ok((Val::Uint(read_be_uint(s)), pos + size))
        }
        7 => {
            // Map
            ensure!(size <= 4096, "MMDB map 项数超限");
            let mut map = HashMap::with_capacity(size.min(32));
            for _ in 0..size {
                let (k, next) = decode_value(data, pos, data_start, depth + 1)?;
                let (v, next2) = decode_value(data, next, data_start, depth + 1)?;
                pos = next2;
                if let Val::Str(key) = k {
                    map.insert(key, v);
                }
            }
            Ok((Val::Map(map), pos))
        }
        8 => {
            // int32
            ensure!(size <= 4, "MMDB int32 长度无效");
            let s = data.get(pos..pos + size).context("MMDB int32 越界")?;
            let v = read_be_uint(s) as i32;
            Ok((Val::Int(v), pos + size))
        }
        10 => {
            // uint128
            ensure!(size <= 16, "MMDB uint128 长度无效");
            let _ = data.get(pos..pos + size).context("MMDB uint128 越界")?;
            Ok((Val::Bytes, pos + size))
        }
        11 => {
            // Array
            ensure!(size <= 4096, "MMDB array 长度超限");
            let mut arr = Vec::with_capacity(size.min(16));
            for _ in 0..size {
                let (v, next) = decode_value(data, pos, data_start, depth + 1)?;
                pos = next;
                arr.push(v);
            }
            Ok((Val::Array(arr), pos))
        }
        14 => Ok((Val::Bool, pos)),
        15 => {
            // float (4 bytes)
            ensure!(size == 4, "MMDB float 长度无效");
            let s = data.get(pos..pos + 4).context("MMDB float 越界")?;
            let v = f32::from_be_bytes(s.try_into().unwrap());
            Ok((Val::Float(v), pos + 4))
        }
        _ => bail!("不支持的 MMDB 数据类型: {kind}"),
    }
}

fn names_pair(obj: &HashMap<String, Val>) -> (String, String) {
    let Some(names) = obj.get("names").and_then(Val::as_map) else {
        return (String::new(), String::new());
    };
    let zh = names
        .get("zh-CN")
        .or_else(|| names.get("zh"))
        .and_then(Val::as_str)
        .unwrap_or_default()
        .to_owned();
    let en = names
        .get("en")
        .and_then(Val::as_str)
        .unwrap_or_default()
        .to_owned();
    (zh, en)
}

fn extract_record(root: &Val) -> Option<MmdbRecord> {
    let map = root.as_map()?;
    let mut rec = MmdbRecord::default();

    let country_obj = map
        .get("country")
        .and_then(Val::as_map)
        .or_else(|| map.get("registered_country").and_then(Val::as_map));
    if let Some(country) = country_obj {
        if let Some(iso) = country.get("iso_code").and_then(Val::as_str) {
            rec.iso_code = iso.to_ascii_uppercase();
        }
        let (zh, en) = names_pair(country);
        rec.country_zh = zh;
        rec.country_en = en;
    }

    if let Some(subs) = map.get("subdivisions").and_then(Val::as_array)
        && let Some(first) = subs.first().and_then(Val::as_map)
    {
        let (zh, en) = names_pair(first);
        rec.region_zh = zh;
        rec.region_en = en;
    }

    if let Some(city) = map.get("city").and_then(Val::as_map) {
        let (zh, en) = names_pair(city);
        rec.city_zh = zh;
        rec.city_en = en;
    }

    if let Some(loc) = map.get("location").and_then(Val::as_map) {
        rec.lat = loc.get("latitude").and_then(Val::as_f64);
        rec.lon = loc.get("longitude").and_then(Val::as_f64);
    }

    if let Some(traits) = map.get("traits").and_then(Val::as_map)
        && let Some(isp) = traits
            .get("isp")
            .or_else(|| traits.get("organization"))
            .and_then(Val::as_str)
    {
        rec.isp = isp.to_owned();
    }

    if rec.iso_code.is_empty() && rec.country_en.is_empty() && rec.country_zh.is_empty() {
        return None;
    }
    Some(rec)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc_str(out: &mut Vec<u8>, s: &str) {
        let b = s.as_bytes();
        assert!(b.len() < 29);
        out.push((2 << 5) | (b.len() as u8));
        out.extend_from_slice(b);
    }

    fn enc_u16(out: &mut Vec<u8>, v: u16) {
        let bytes = v.to_be_bytes();
        out.push((5 << 5) | 2);
        out.extend_from_slice(&bytes);
    }

    fn enc_u32(out: &mut Vec<u8>, v: u32) {
        let bytes = v.to_be_bytes();
        out.push((6 << 5) | 4);
        out.extend_from_slice(&bytes);
    }

    fn enc_double(out: &mut Vec<u8>, v: f64) {
        out.push((3 << 5) | 8);
        out.extend_from_slice(&v.to_be_bytes());
    }

    fn enc_map(out: &mut Vec<u8>, len: u8) {
        assert!(len < 29);
        out.push((7 << 5) | len);
    }

    fn enc_arr(out: &mut Vec<u8>, len: u8) {
        assert!(len < 29);
        out.push(len); // kind=0 -> extended
        out.push(4); // 4 + 7 = 11 (array)
    }

    /// Build a minimal valid IPv4-only 24-bit MMDB where bit 0 == 0 -> US, bit 0 == 1 -> CN.
    fn synthetic_mmdb() -> Vec<u8> {
        let node_count: u32 = 1;
        let mut data_sec = Vec::new();

        // Record 0 at data_sec offset 0: US / Virginia / Ashburn
        let rec_us_off = data_sec.len();
        enc_map(&mut data_sec, 4);
        enc_str(&mut data_sec, "country");
        enc_map(&mut data_sec, 2);
        enc_str(&mut data_sec, "iso_code");
        enc_str(&mut data_sec, "US");
        enc_str(&mut data_sec, "names");
        enc_map(&mut data_sec, 2);
        enc_str(&mut data_sec, "zh-CN");
        enc_str(&mut data_sec, "美国");
        enc_str(&mut data_sec, "en");
        enc_str(&mut data_sec, "United States");
        enc_str(&mut data_sec, "subdivisions");
        enc_arr(&mut data_sec, 1);
        enc_map(&mut data_sec, 1);
        enc_str(&mut data_sec, "names");
        enc_map(&mut data_sec, 1);
        enc_str(&mut data_sec, "zh-CN");
        enc_str(&mut data_sec, "弗吉尼亚");
        enc_str(&mut data_sec, "city");
        enc_map(&mut data_sec, 1);
        enc_str(&mut data_sec, "names");
        enc_map(&mut data_sec, 1);
        enc_str(&mut data_sec, "en");
        enc_str(&mut data_sec, "Ashburn");
        enc_str(&mut data_sec, "location");
        enc_map(&mut data_sec, 2);
        enc_str(&mut data_sec, "latitude");
        enc_double(&mut data_sec, 39.03);
        enc_str(&mut data_sec, "longitude");
        enc_double(&mut data_sec, -77.5);

        // Record 1 at data_sec offset rec_cn_off: CN
        let rec_cn_off = data_sec.len();
        enc_map(&mut data_sec, 1);
        enc_str(&mut data_sec, "country");
        enc_map(&mut data_sec, 1);
        enc_str(&mut data_sec, "iso_code");
        enc_str(&mut data_sec, "CN");

        let left_val = node_count + DATA_SEPARATOR_SIZE as u32 + rec_us_off as u32;
        let right_val = node_count + DATA_SEPARATOR_SIZE as u32 + rec_cn_off as u32;

        let mut file = Vec::new();
        // Single 24-bit node (6 bytes)
        file.extend_from_slice(&left_val.to_be_bytes()[1..4]);
        file.extend_from_slice(&right_val.to_be_bytes()[1..4]);
        file.extend_from_slice(&[0u8; DATA_SEPARATOR_SIZE]);
        file.extend_from_slice(&data_sec);
        file.extend_from_slice(METADATA_MARKER);

        // Metadata map
        enc_map(&mut file, 4);
        enc_str(&mut file, "node_count");
        enc_u32(&mut file, node_count);
        enc_str(&mut file, "record_size");
        enc_u16(&mut file, 24);
        enc_str(&mut file, "ip_version");
        enc_u16(&mut file, 4);
        enc_str(&mut file, "database_type");
        enc_str(&mut file, "GeoLite2-City");

        file
    }

    #[test]
    fn decodes_synthetic_mmdb_records() {
        let reader = MmdbReader::from_bytes(synthetic_mmdb()).unwrap();
        assert_eq!(reader.metadata().database_type, "GeoLite2-City");

        // 8.8.8.8 starts with bit 0 -> US
        let us = reader.lookup("8.8.8.8".parse().unwrap()).unwrap();
        assert_eq!(us.iso_code, "US");
        assert_eq!(us.country_zh, "美国");
        assert_eq!(us.region_zh, "弗吉尼亚");
        assert_eq!(us.city_en, "Ashburn");
        assert_eq!(us.lat, Some(39.03));
        assert_eq!(us.lon, Some(-77.5));

        // 211.154.245.228 starts with bit 1 -> CN
        let cn = reader.lookup("211.154.245.228".parse().unwrap()).unwrap();
        assert_eq!(cn.iso_code, "CN");
    }

    #[test]
    fn rejects_invalid_mmdb_bytes() {
        assert!(MmdbReader::from_bytes(b"not an mmdb file".to_vec()).is_err());
    }
}
