//! Minimal zero-dependency Apache Thrift Compact Protocol (`0x82`, version `1`) codec.
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

const PROTOCOL_ID: u8 = 0x82;
const VERSION: u8 = 1;
const MSG_CALL: u8 = 1;
const MSG_REPLY: u8 = 2;
const MSG_EXCEPTION: u8 = 3;
const MAX_DEPTH: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WireType {
    Stop = 0,
    BoolTrue = 1,
    BoolFalse = 2,
    Byte = 3,
    I16 = 4,
    I32 = 5,
    I64 = 6,
    Double = 7,
    Binary = 8,
    List = 9,
    Set = 10,
    Map = 11,
    Struct = 12,
}

impl WireType {
    fn from_u8(v: u8) -> Result<Self> {
        Ok(match v {
            0 => Self::Stop,
            1 => Self::BoolTrue,
            2 => Self::BoolFalse,
            3 => Self::Byte,
            4 => Self::I16,
            5 => Self::I32,
            6 => Self::I64,
            7 => Self::Double,
            8 => Self::Binary,
            9 => Self::List,
            10 => Self::Set,
            11 => Self::Map,
            12 => Self::Struct,
            _ => bail!("invalid Thrift compact wire type {v}"),
        })
    }

    fn collection_type(self) -> u8 {
        match self {
            Self::BoolTrue => Self::BoolFalse as u8,
            other => other as u8,
        }
    }
}

pub type TStruct = BTreeMap<i16, TValue>;

#[derive(Clone, Debug, PartialEq)]
pub enum TValue {
    Bool(bool),
    Byte(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    Double(f64),
    Bytes(Vec<u8>),
    List(WireType, Vec<TValue>),
    Set(WireType, Vec<TValue>),
    Map(WireType, WireType, Vec<(TValue, TValue)>),
    Struct(TStruct),
}

impl TValue {
    fn wire_type(&self) -> WireType {
        match self {
            Self::Bool(true) => WireType::BoolTrue,
            Self::Bool(false) => WireType::BoolFalse,
            Self::Byte(_) => WireType::Byte,
            Self::I16(_) => WireType::I16,
            Self::I32(_) => WireType::I32,
            Self::I64(_) => WireType::I64,
            Self::Double(_) => WireType::Double,
            Self::Bytes(_) => WireType::Binary,
            Self::List(_, _) => WireType::List,
            Self::Set(_, _) => WireType::Set,
            Self::Map(_, _, _) => WireType::Map,
            Self::Struct(_) => WireType::Struct,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            _ => None,
        }
    }
    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Self::I32(v) => Some(*v),
            Self::I16(v) => Some(i32::from(*v)),
            Self::Byte(v) => Some(i32::from(*v)),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::I64(v) => Some(*v),
            Self::I32(v) => Some(i64::from(*v)),
            Self::I16(v) => Some(i64::from(*v)),
            Self::Byte(v) => Some(i64::from(*v)),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Double(v) => Some(*v),
            _ => None,
        }
    }
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(v) => Some(v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        self.as_bytes().and_then(|b| std::str::from_utf8(b).ok())
    }
    pub fn as_struct(&self) -> Option<&TStruct> {
        match self {
            Self::Struct(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_list(&self) -> Option<&[TValue]> {
        match self {
            Self::List(_, v) | Self::Set(_, v) => Some(v),
            _ => None,
        }
    }
    pub fn as_map(&self) -> Option<&[(TValue, TValue)]> {
        match self {
            Self::Map(_, _, v) => Some(v),
            _ => None,
        }
    }
}

pub trait TStructExt {
    fn bool_field(&self, fid: i16) -> Option<bool>;
    fn i32_field(&self, fid: i16) -> Option<i32>;
    fn i64_field(&self, fid: i16) -> Option<i64>;
    fn f64_field(&self, fid: i16) -> Option<f64>;
    fn bytes_field(&self, fid: i16) -> Option<&[u8]>;
    fn str_field(&self, fid: i16) -> Option<&str>;
    fn struct_field(&self, fid: i16) -> Option<&TStruct>;
    fn list_field(&self, fid: i16) -> Option<&[TValue]>;
    fn map_field(&self, fid: i16) -> Option<&[(TValue, TValue)]>;
    fn string_map_field(&self, fid: i16) -> BTreeMap<String, String>;
}

impl TStructExt for TStruct {
    fn bool_field(&self, fid: i16) -> Option<bool> {
        self.get(&fid).and_then(TValue::as_bool)
    }
    fn i32_field(&self, fid: i16) -> Option<i32> {
        self.get(&fid).and_then(TValue::as_i32)
    }
    fn i64_field(&self, fid: i16) -> Option<i64> {
        self.get(&fid).and_then(TValue::as_i64)
    }
    fn f64_field(&self, fid: i16) -> Option<f64> {
        self.get(&fid).and_then(TValue::as_f64)
    }
    fn bytes_field(&self, fid: i16) -> Option<&[u8]> {
        self.get(&fid).and_then(TValue::as_bytes)
    }
    fn str_field(&self, fid: i16) -> Option<&str> {
        self.get(&fid).and_then(TValue::as_str)
    }
    fn struct_field(&self, fid: i16) -> Option<&TStruct> {
        self.get(&fid).and_then(TValue::as_struct)
    }
    fn list_field(&self, fid: i16) -> Option<&[TValue]> {
        self.get(&fid).and_then(TValue::as_list)
    }
    fn map_field(&self, fid: i16) -> Option<&[(TValue, TValue)]> {
        self.get(&fid).and_then(TValue::as_map)
    }
    fn string_map_field(&self, fid: i16) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        if let Some(entries) = self.map_field(fid) {
            for (k, v) in entries {
                if let (Some(k), Some(v)) = (k.as_str(), v.as_str()) {
                    out.insert(k.to_owned(), v.to_owned());
                }
            }
        }
        out
    }
}

pub fn t_str(s: impl Into<String>) -> TValue {
    TValue::Bytes(s.into().into_bytes())
}

pub fn t_bytes(b: impl Into<Vec<u8>>) -> TValue {
    TValue::Bytes(b.into())
}

pub fn t_struct(fields: impl IntoIterator<Item = (i16, TValue)>) -> TValue {
    TValue::Struct(fields.into_iter().collect())
}

pub fn struct_fields(fields: impl IntoIterator<Item = (i16, TValue)>) -> TStruct {
    fields.into_iter().collect()
}

pub fn write_call(method: &str, args: &TStruct) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64);
    buf.push(PROTOCOL_ID);
    buf.push((MSG_CALL << 5) | VERSION);
    write_varint(&mut buf, 0);
    write_bytes(&mut buf, method.as_bytes());
    write_struct_body(&mut buf, args);
    buf
}

#[cfg(test)]
pub fn write_reply(method: &str, body: &TStruct) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64);
    buf.push(PROTOCOL_ID);
    buf.push((MSG_REPLY << 5) | VERSION);
    write_varint(&mut buf, 0);
    write_bytes(&mut buf, method.as_bytes());
    write_struct_body(&mut buf, body);
    buf
}

#[cfg(test)]
pub fn write_exception(method: &str, message: &str, kind: i32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64);
    buf.push(PROTOCOL_ID);
    buf.push((MSG_EXCEPTION << 5) | VERSION);
    write_varint(&mut buf, 0);
    write_bytes(&mut buf, method.as_bytes());
    let body = struct_fields([(1, t_str(message)), (2, TValue::I32(kind))]);
    write_struct_body(&mut buf, &body);
    buf
}

pub fn write_struct(s: &TStruct) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64);
    write_struct_body(&mut buf, s);
    buf
}

fn write_varint(buf: &mut Vec<u8>, mut v: u64) {
    loop {
        if v & !0x7f == 0 {
            buf.push(v as u8);
            return;
        }
        buf.push(((v & 0x7f) as u8) | 0x80);
        v >>= 7;
    }
}

fn zigzag_i32(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}

fn zigzag_i64(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

fn write_bytes(buf: &mut Vec<u8>, bytes: &[u8]) {
    write_varint(buf, bytes.len() as u64);
    buf.extend_from_slice(bytes);
}

fn write_struct_body(buf: &mut Vec<u8>, s: &TStruct) {
    let mut last_fid: i16 = 0;
    for (&fid, val) in s {
        let ftype = val.wire_type() as u8;
        let delta = fid.wrapping_sub(last_fid);
        if fid > last_fid && (1..=15).contains(&delta) {
            buf.push(((delta as u8) << 4) | ftype);
        } else {
            buf.push(ftype);
            write_varint(buf, u64::from(zigzag_i32(i32::from(fid))));
        }
        last_fid = fid;
        if !matches!(val, TValue::Bool(_)) {
            write_value_body(buf, val);
        }
    }
    buf.push(WireType::Stop as u8);
}

fn write_value_body(buf: &mut Vec<u8>, val: &TValue) {
    match val {
        TValue::Bool(b) => buf.push(u8::from(*b)),
        TValue::Byte(b) => buf.push(*b as u8),
        TValue::I16(v) => write_varint(buf, u64::from(zigzag_i32(i32::from(*v)))),
        TValue::I32(v) => write_varint(buf, u64::from(zigzag_i32(*v))),
        TValue::I64(v) => write_varint(buf, zigzag_i64(*v)),
        TValue::Double(v) => buf.extend_from_slice(&v.to_le_bytes()),
        TValue::Bytes(b) => write_bytes(buf, b),
        TValue::List(elem, items) | TValue::Set(elem, items) => {
            let et = elem.collection_type();
            if items.len() < 15 {
                buf.push(((items.len() as u8) << 4) | et);
            } else {
                buf.push(0xf0 | et);
                write_varint(buf, items.len() as u64);
            }
            for item in items {
                write_value_body(buf, item);
            }
        }
        TValue::Map(ktype, vtype, entries) => {
            if entries.is_empty() {
                buf.push(0);
                return;
            }
            write_varint(buf, entries.len() as u64);
            buf.push((ktype.collection_type() << 4) | vtype.collection_type());
            for (k, v) in entries {
                write_value_body(buf, k);
                write_value_body(buf, v);
            }
        }
        TValue::Struct(s) => write_struct_body(buf, s),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Ok(TStruct),
    ApplicationException { message: String, kind: i32 },
}

pub fn read_reply(bytes: &[u8]) -> Result<Reply> {
    let mut r = Reader {
        buf: bytes,
        pos: 0,
        depth: 0,
    };
    let proto = r.read_u8()?;
    ensure!(
        proto == PROTOCOL_ID,
        "unexpected Thrift protocol id 0x{proto:02x}"
    );
    let ver_type = r.read_u8()?;
    let version = ver_type & 0x1f;
    let msg_type = (ver_type >> 5) & 0x07;
    ensure!(
        version == VERSION,
        "unexpected Thrift protocol version {version}"
    );
    let _seq_id = r.read_varint()?;
    let _name = r.read_bytes()?;
    let body = r.read_struct()?;
    match msg_type {
        MSG_REPLY => Ok(Reply::Ok(body)),
        MSG_EXCEPTION => {
            let message = body.str_field(1).unwrap_or_default().to_owned();
            let kind = body.i32_field(2).unwrap_or(0);
            Ok(Reply::ApplicationException { message, kind })
        }
        _ => bail!("unexpected Thrift message type {msg_type}"),
    }
}

/// Reads a single struct from the start of `bytes`, allowing trailing bytes
/// (used for `E2EEKeyChain` decrypted without strict PKCS#7 unpadding).
pub fn read_struct_prefix(bytes: &[u8]) -> Result<TStruct> {
    let mut r = Reader {
        buf: bytes,
        pos: 0,
        depth: 0,
    };
    r.read_struct()
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> Reader<'a> {
    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn read_u8(&mut self) -> Result<u8> {
        let b = *self.buf.get(self.pos).context("truncated Thrift frame")?;
        self.pos += 1;
        Ok(b)
    }

    fn read_exact(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).context("Thrift length overflow")?;
        let slice = self
            .buf
            .get(self.pos..end)
            .context("truncated Thrift bytes")?;
        self.pos = end;
        Ok(slice)
    }

    fn read_varint(&mut self) -> Result<u64> {
        let mut result = 0u64;
        let mut shift = 0u32;
        loop {
            let b = self.read_u8()?;
            ensure!(shift < 64, "Thrift varint overflow");
            result |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
    }

    fn read_zigzag_i32(&mut self) -> Result<i32> {
        let n = self.read_varint()? as u32;
        Ok(((n >> 1) as i32) ^ -((n & 1) as i32))
    }

    fn read_zigzag_i64(&mut self) -> Result<i64> {
        let n = self.read_varint()?;
        Ok(((n >> 1) as i64) ^ -((n & 1) as i64))
    }

    fn read_bytes(&mut self) -> Result<Vec<u8>> {
        let len = usize::try_from(self.read_varint()?).context("Thrift binary length overflow")?;
        ensure!(len <= self.remaining(), "Thrift binary exceeds frame");
        Ok(self.read_exact(len)?.to_vec())
    }

    fn read_struct(&mut self) -> Result<TStruct> {
        self.depth += 1;
        ensure!(self.depth <= MAX_DEPTH, "Thrift nesting too deep");
        let mut map = TStruct::new();
        let mut last_fid: i16 = 0;
        loop {
            let header = self.read_u8()?;
            let ftype = WireType::from_u8(header & 0x0f)?;
            if ftype == WireType::Stop {
                break;
            }
            let delta = (header >> 4) & 0x0f;
            let fid = if delta == 0 {
                let raw = self.read_zigzag_i32()?;
                i16::try_from(raw).context("Thrift field id out of range")?
            } else {
                last_fid
                    .checked_add(i16::from(delta))
                    .context("Thrift field id overflow")?
            };
            last_fid = fid;
            let val = match ftype {
                WireType::BoolTrue => TValue::Bool(true),
                WireType::BoolFalse => TValue::Bool(false),
                other => self.read_value(other)?,
            };
            map.insert(fid, val);
        }
        self.depth -= 1;
        Ok(map)
    }

    fn read_value(&mut self, wt: WireType) -> Result<TValue> {
        Ok(match wt {
            WireType::Stop => bail!("unexpected STOP wire type"),
            WireType::BoolTrue | WireType::BoolFalse => TValue::Bool(self.read_u8()? != 0),
            WireType::Byte => TValue::Byte(self.read_u8()? as i8),
            WireType::I16 => {
                let v = self.read_zigzag_i32()?;
                TValue::I16(i16::try_from(v).context("Thrift i16 out of range")?)
            }
            WireType::I32 => TValue::I32(self.read_zigzag_i32()?),
            WireType::I64 => TValue::I64(self.read_zigzag_i64()?),
            WireType::Double => {
                let b: [u8; 8] = self.read_exact(8)?.try_into().unwrap();
                TValue::Double(f64::from_le_bytes(b))
            }
            WireType::Binary => TValue::Bytes(self.read_bytes()?),
            WireType::List | WireType::Set => {
                let header = self.read_u8()?;
                let et = WireType::from_u8(header & 0x0f)?;
                let size_nibble = (header >> 4) & 0x0f;
                let size = if size_nibble == 15 {
                    usize::try_from(self.read_varint()?).context("Thrift list length overflow")?
                } else {
                    usize::from(size_nibble)
                };
                ensure!(size <= self.remaining(), "Thrift collection exceeds frame");
                let mut items = Vec::with_capacity(size);
                for _ in 0..size {
                    items.push(self.read_value(et)?);
                }
                if wt == WireType::List {
                    TValue::List(et, items)
                } else {
                    TValue::Set(et, items)
                }
            }
            WireType::Map => {
                let size =
                    usize::try_from(self.read_varint()?).context("Thrift map length overflow")?;
                if size == 0 {
                    return Ok(TValue::Map(WireType::Stop, WireType::Stop, Vec::new()));
                }
                let types = self.read_u8()?;
                let kt = WireType::from_u8((types >> 4) & 0x0f)?;
                let vt = WireType::from_u8(types & 0x0f)?;
                ensure!(size <= self.remaining() / 2 + 1, "Thrift map exceeds frame");
                let mut entries = Vec::with_capacity(size);
                for _ in 0..size {
                    let k = self.read_value(kt)?;
                    let v = self.read_value(vt)?;
                    entries.push((k, v));
                }
                TValue::Map(kt, vt, entries)
            }
            WireType::Struct => TValue::Struct(self.read_struct()?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logout_z_exact_wire_bytes() {
        let bytes = write_call("logoutZ", &TStruct::new());
        assert_eq!(
            bytes,
            [
                0x82, 0x21, 0x00, 0x07, b'l', b'o', b'g', b'o', b'u', b't', b'Z', 0x00
            ]
        );
    }

    #[test]
    fn roundtrips_all_compact_types_and_edge_cases() -> Result<()> {
        let list_14: Vec<_> = (0..14).map(|i| TValue::Bool(i % 2 == 0)).collect();
        let list_15: Vec<_> = (0..15).map(|i| TValue::I32(-i)).collect();
        let mut s = TStruct::new();
        s.insert(1, TValue::Bool(true));
        s.insert(2, TValue::Bool(false));
        s.insert(3, TValue::Byte(-5));
        s.insert(4, TValue::I16(-300));
        s.insert(5, TValue::I32(-123_456));
        s.insert(6, TValue::I64(i64::MIN));
        s.insert(7, TValue::Double(35.6895));
        s.insert(8, t_str("日本語"));
        s.insert(9, TValue::List(WireType::BoolFalse, list_14));
        s.insert(10, TValue::List(WireType::I32, list_15));
        s.insert(
            30,
            TValue::Map(WireType::Binary, WireType::Binary, Vec::new()),
        );
        s.insert(
            31,
            TValue::Map(
                WireType::I32,
                WireType::Binary,
                vec![(TValue::I32(1), t_str("one"))],
            ),
        );
        s.insert(
            32,
            t_struct([(1, TValue::I64(618_946_633_287_860_670)), (20, t_str("x"))]),
        );

        let reply_bytes = write_reply("test", &struct_fields([(0, TValue::Struct(s.clone()))]));
        let Reply::Ok(decoded_reply) = read_reply(&reply_bytes)? else {
            panic!("expected Reply::Ok");
        };
        let decoded = decoded_reply.struct_field(0).unwrap();
        assert_eq!(decoded.bool_field(1), Some(true));
        assert_eq!(decoded.bool_field(2), Some(false));
        assert_eq!(decoded.get(&3), Some(&TValue::Byte(-5)));
        assert_eq!(decoded.i32_field(4), Some(-300));
        assert_eq!(decoded.i32_field(5), Some(-123_456));
        assert_eq!(decoded.i64_field(6), Some(i64::MIN));
        assert_eq!(decoded.f64_field(7), Some(35.6895));
        assert_eq!(decoded.str_field(8), Some("日本語"));
        assert_eq!(decoded.list_field(9).unwrap().len(), 14);
        assert_eq!(decoded.list_field(9).unwrap()[0].as_bool(), Some(true));
        assert_eq!(decoded.list_field(9).unwrap()[1].as_bool(), Some(false));
        assert_eq!(decoded.list_field(10).unwrap().len(), 15);
        assert_eq!(decoded.list_field(10).unwrap()[14].as_i32(), Some(-14));
        assert_eq!(decoded.map_field(30).unwrap().len(), 0);
        assert_eq!(decoded.map_field(31).unwrap().len(), 1);
        assert_eq!(
            decoded.struct_field(32).unwrap().i64_field(1),
            Some(618_946_633_287_860_670)
        );
        assert_eq!(decoded.struct_field(32).unwrap().str_field(20), Some("x"));

        // Double is encoded little-endian IEEE 754.
        let dbl = write_struct(&struct_fields([(1, TValue::Double(1.0))]));
        assert_eq!(&dbl[1..9], &1.0f64.to_le_bytes());

        // ApplicationException decoding.
        let exc = write_exception("foo", "boom", 7);
        assert_eq!(
            read_reply(&exc)?,
            Reply::ApplicationException {
                message: "boom".into(),
                kind: 7
            }
        );

        // read_struct_prefix tolerates trailing padding bytes.
        let mut padded = write_struct(&struct_fields([(1, t_str("ok"))]));
        padded.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
        assert_eq!(read_struct_prefix(&padded)?.str_field(1), Some("ok"));
        Ok(())
    }
}
