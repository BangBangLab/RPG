//! Pure-safe ISO 32000-1 §7.5.6 & §7.5.8 O(1) PDF Incremental Update Writer.
//!
//! Appends only newly created and modified PDF objects plus an incremental
//! cross-reference section (classic XRef table or PDF 1.5+ XRef stream),
//! supporting both unencrypted and encrypted base PDFs, preserving `/Info`, `/Encrypt`,
//! `/ID`, and valid `/Size`, plus two-pass `/ByteRange` + `/Contents` digital signatures.

use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::security_pdf::{EncryptedIncContext, extract_encryption_context};
use crate::trailer::inspect_trailer;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use hayro_syntax::object::{Dict, MaybeRef, Object};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;

/// Fixed-width `/ByteRange` placeholder (36 bytes): `[0 0000000000 0000000000 0000000000]`.
const BYTE_RANGE_PLACEHOLDER: &[u8] = b"[0 0000000000 0000000000 0000000000]";

/// Minimal serializable PDF object value for incremental updates.
#[derive(Debug, Clone)]
pub enum PdfObj {
    /// Null object.
    Null,
    /// Boolean literal.
    Bool(bool),
    /// Signed integer.
    Int(i64),
    /// Real number.
    Real(f64),
    /// PDF name (without leading `/`).
    Name(Vec<u8>),
    /// Literal or hex string (automatically encrypted on encrypted PDFs).
    String(Vec<u8>),
    /// Indirect object reference `(obj_num, gen_num)`.
    Ref(u32, u16),
    /// Array of PDF objects.
    Array(Vec<PdfObj>),
    /// Dictionary mapping key names (without `/`) to PDF objects.
    Dict(Vec<(Vec<u8>, PdfObj)>),
    /// Stream with dictionary entries (excluding auto-computed `/Length`) and raw data bytes.
    Stream {
        /// Dictionary entries (`Length` is added automatically).
        dict: Vec<(Vec<u8>, PdfObj)>,
        /// Stream payload bytes (compressed automatically if `compress` is set).
        data: Vec<u8>,
        /// Whether to apply `FlateDecode` compression when emitting.
        compress: bool,
    },
    /// Fixed-width `/ByteRange` placeholder patched after incremental tail assembly.
    ByteRangePlaceholder,
    /// Unencrypted zero-filled `/Contents <0000...>` hex placeholder of `N` binary bytes
    /// (ISO 32000-1 §7.6.1 explicitly exempts signature `/Contents` from encryption).
    SigContentsPlaceholder(usize),
    /// Pre-serialized verbatim PDF object bytes.
    Raw(Vec<u8>),
}

impl PdfObj {
    /// Helper for building a PDF Name object from ASCII text.
    #[must_use]
    pub fn name(s: &str) -> Self {
        Self::Name(s.as_bytes().to_vec())
    }

    /// Helper for building a Dictionary from `(&str, PdfObj)` pairs.
    #[must_use]
    pub fn dict(entries: Vec<(&str, PdfObj)>) -> Self {
        Self::Dict(
            entries
                .into_iter()
                .map(|(k, v)| (k.as_bytes().to_vec(), v))
                .collect(),
        )
    }

    /// Serialize this object in valid PDF syntax (unencrypted).
    pub fn write_to(&self, out: &mut Vec<u8>) {
        let mut marks = SigMarks::default();
        let _ = self.write_with_ctx(out, (0, 0), None, &mut marks);
    }

    fn write_with_ctx(
        &self,
        out: &mut Vec<u8>,
        obj_id: (u32, u16),
        enc: Option<&EncryptedIncContext>,
        marks: &mut SigMarks,
    ) -> Result<(), PdfError> {
        match self {
            Self::Null => out.extend_from_slice(b"null"),
            Self::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
            Self::Int(n) => {
                let _ = write!(out, "{n}");
            }
            Self::Real(f) => {
                if f.is_finite() {
                    let s = format!("{f:.4}");
                    out.extend_from_slice(s.trim_end_matches('0').trim_end_matches('.').as_bytes());
                } else {
                    out.push(b'0');
                }
            }
            Self::Name(bytes) => write_pdf_name(out, bytes),
            Self::String(bytes) => {
                let payload = encrypt_if_needed(bytes, obj_id, enc, false)?;
                write_hex_string(out, &payload);
            }
            Self::Ref(num, gen_num) => {
                let _ = write!(out, "{num} {gen_num} R");
            }
            Self::Array(items) => {
                out.push(b'[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(b' ');
                    }
                    item.write_with_ctx(out, obj_id, enc, marks)?;
                }
                out.push(b']');
            }
            Self::Dict(entries) => {
                out.extend_from_slice(b"<<");
                for (key, val) in entries {
                    out.push(b' ');
                    write_pdf_name(out, key);
                    out.push(b' ');
                    val.write_with_ctx(out, obj_id, enc, marks)?;
                }
                out.extend_from_slice(b" >>");
            }
            Self::Stream {
                dict,
                data,
                compress,
            } => {
                let (compressed, did_compress) = if *compress {
                    compress_flate(data)
                        .map(|c| (c, true))
                        .unwrap_or_else(|| (data.clone(), false))
                } else {
                    (data.clone(), false)
                };
                // ISO 32000-1 §7.6.1: encrypt stream bytes AFTER applying filters (FlateDecode).
                let final_data = encrypt_if_needed(&compressed, obj_id, enc, true)?;
                let mut entries = dict.clone();
                entries.retain(|(k, _)| k != b"Length" && (!did_compress || k != b"Filter"));
                entries.push((b"Length".to_vec(), Self::Int(final_data.len() as i64)));
                if did_compress {
                    entries.push((b"Filter".to_vec(), Self::name("FlateDecode")));
                }
                Self::Dict(entries).write_with_ctx(out, obj_id, enc, marks)?;
                out.extend_from_slice(b"\nstream\n");
                out.extend_from_slice(&final_data);
                out.extend_from_slice(b"\nendstream");
            }
            Self::ByteRangePlaceholder => {
                marks.byte_range_offset = Some(out.len());
                out.extend_from_slice(BYTE_RANGE_PLACEHOLDER);
            }
            Self::SigContentsPlaceholder(byte_cap) => {
                let lt = out.len();
                out.push(b'<');
                out.resize(out.len() + byte_cap.saturating_mul(2), b'0');
                let gt = out.len();
                out.push(b'>');
                marks.contents_span = Some((lt, gt, *byte_cap));
            }
            Self::Raw(bytes) => out.extend_from_slice(bytes),
        }
        Ok(())
    }
}

#[derive(Default)]
struct SigMarks {
    byte_range_offset: Option<usize>,
    contents_span: Option<(usize, usize, usize)>,
}

/// Prepared incremental PDF signature tail ready for two-pass `/ByteRange` hashing & DER patching.
#[derive(Debug, Clone)]
pub struct PreparedSignatureTail {
    /// Base PDF length in bytes prior to appending `tail_bytes`.
    pub base_len: u64,
    /// Complete incremental tail bytes containing fixed-width `/ByteRange` and `/Contents <...>`.
    pub tail_bytes: Vec<u8>,
    byte_range_offset: usize,
    /// Offset of `<` for `/Contents` inside `tail_bytes`.
    pub contents_lt_in_tail: usize,
    /// Offset of `>` for `/Contents` inside `tail_bytes`.
    pub contents_gt_in_tail: usize,
    /// Maximum binary DER byte capacity reserved in `/Contents`.
    pub max_der_bytes: usize,
    /// Finalized `/ByteRange [b0, b1, b2, b3]` once patched.
    pub byte_range: [u64; 4],
}

impl PreparedSignatureTail {
    /// Compute exact file-level `/ByteRange [0, b1, b2, b3]` and patch it in place inside `tail_bytes`.
    pub fn patch_byte_range(&mut self) -> Result<[u64; 4], PdfError> {
        let b0 = 0u64;
        let b1 = self.base_len + self.contents_lt_in_tail as u64;
        let b2 = self.base_len + self.contents_gt_in_tail as u64 + 1;
        let total_len = self.base_len + self.tail_bytes.len() as u64;
        let b3 = total_len.saturating_sub(b2);
        let formatted = format!("[{b0} {b1} {b2} {b3}]");
        if formatted.len() > BYTE_RANGE_PLACEHOLDER.len() {
            return Err(PdfError::Invalid(
                "PDF file too large for fixed-width /ByteRange placeholder".into(),
            ));
        }
        let slot = &mut self.tail_bytes
            [self.byte_range_offset..self.byte_range_offset + BYTE_RANGE_PLACEHOLDER.len()];
        slot.fill(b' ');
        slot[..formatted.len()].copy_from_slice(formatted.as_bytes());
        self.byte_range = [b0, b1, b2, b3];
        Ok(self.byte_range)
    }

    /// Return the slice of `tail_bytes` BEFORE `/Contents <` that must be hashed after `base_pdf`.
    #[must_use]
    pub fn tail_pre_contents(&self) -> &[u8] {
        &self.tail_bytes[..self.contents_lt_in_tail]
    }

    /// Return the slice of `tail_bytes` AFTER `/Contents >` that must be hashed last.
    #[must_use]
    pub fn tail_post_contents(&self) -> &[u8] {
        &self.tail_bytes[self.contents_gt_in_tail + 1..]
    }

    /// Write raw CMS/PKCS#7 DER bytes as uppercase hex into `/Contents <...>` (zero-padded to cap).
    pub fn patch_signature_der(&mut self, der: &[u8]) -> Result<(), PdfError> {
        if der.len() > self.max_der_bytes {
            return Err(PdfError::Invalid(format!(
                "CMS signature ({} bytes) exceeds reserved /Contents capacity ({} bytes)",
                der.len(),
                self.max_der_bytes
            )));
        }
        let slot = &mut self.tail_bytes[self.contents_lt_in_tail + 1..self.contents_gt_in_tail];
        slot.fill(b'0');
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        for (i, &b) in der.iter().enumerate() {
            slot[i * 2] = HEX[(b >> 4) as usize];
            slot[i * 2 + 1] = HEX[(b & 0x0F) as usize];
        }
        Ok(())
    }
}

/// Convert a `hayro_syntax::object::Dict` into editable `(key, PdfObj)` entries (depth-capped).
pub(crate) fn clone_hayro_dict_entries(dict: &Dict<'_>) -> Vec<(Vec<u8>, PdfObj)> {
    clone_hayro_dict_entries_bounded(dict, 0)
}

fn clone_hayro_dict_entries_bounded(dict: &Dict<'_>, depth: usize) -> Vec<(Vec<u8>, PdfObj)> {
    if depth >= 64 {
        return Vec::new();
    }
    dict.entries()
        .map(|(name, val)| (name.as_ref().to_vec(), maybe_ref_to_pdf_obj(val, depth + 1)))
        .collect()
}

pub(crate) fn maybe_ref_to_pdf_obj(val: MaybeRef<Object<'_>>, depth: usize) -> PdfObj {
    match val {
        MaybeRef::Ref(r) => PdfObj::Ref(r.obj_number, r.gen_number as u16),
        MaybeRef::NotRef(obj) => hayro_object_to_pdf_obj(obj, depth),
    }
}

pub(crate) fn hayro_object_to_pdf_obj(obj: Object<'_>, depth: usize) -> PdfObj {
    if depth >= 64 {
        return PdfObj::Null;
    }
    match obj {
        Object::Null(_) => PdfObj::Null,
        Object::Boolean(b) => PdfObj::Bool(b),
        Object::Number(n) => {
            let f = n.as_f64();
            if f.fract() == 0.0 && f >= i64::MIN as f64 && f <= i64::MAX as f64 {
                PdfObj::Int(f as i64)
            } else {
                PdfObj::Real(f)
            }
        }
        Object::String(s) => PdfObj::String(s.as_bytes().to_vec()),
        Object::Name(n) => PdfObj::Name(n.as_ref().to_vec()),
        Object::Dict(d) => PdfObj::Dict(clone_hayro_dict_entries_bounded(&d, depth + 1)),
        Object::Array(a) => PdfObj::Array(
            a.raw_iter()
                .map(|item| maybe_ref_to_pdf_obj(item, depth + 1))
                .collect(),
        ),
        Object::Stream(s) => PdfObj::Dict(clone_hayro_dict_entries_bounded(s.dict(), depth + 1)),
    }
}

/// Appends new and updated objects to an existing PDF (plain or encrypted) without rewriting base bytes.
pub struct IncrementalWriter {
    base_len: u64,
    prev_xref_offset: u64,
    use_xref_stream: bool,
    root_id: (u32, u16),
    info_ref: Option<(u32, u16)>,
    next_obj_num: u32,
    objects: BTreeMap<u32, (u16, PdfObj)>,
    enc_ctx: Option<EncryptedIncContext>,
}

impl IncrementalWriter {
    /// Prepare an incremental update anchored to the tail of `doc` (works on both plain & encrypted PDFs).
    pub fn for_document(doc: &PdfDocument) -> Result<Self, PdfError> {
        let enc_ctx = extract_encryption_context(doc)?;
        let backing = doc.backing();
        let base_len = backing.len();
        let trailer = inspect_trailer(backing);
        let prev_xref_offset = trailer.prev_xref_offset.ok_or_else(|| {
            PdfError::Invalid("could not locate valid `startxref` marker in PDF trailer".into())
        })?;

        let root = doc.syntax().xref().root_id();
        let root_id = (root.obj_number, root.gen_number as u16);

        let mut min_next = trailer
            .size
            .unwrap_or(0)
            .max(doc.syntax().len() as u32)
            .max(root_id.0.saturating_add(1));
        if let Some(ctx) = &enc_ctx {
            min_next = min_next.max(ctx.encrypt_ref.0.saturating_add(1));
        }
        if let Some((info_num, _)) = trailer.info_ref {
            min_next = min_next.max(info_num.saturating_add(1));
        }
        for page in doc.syntax().pages().iter() {
            if let Some(id) = page.raw().obj_id() {
                min_next = min_next.max(id.obj_number.saturating_add(1));
            }
        }
        let next_obj_num = min_next.max(1);

        Ok(Self {
            base_len,
            prev_xref_offset,
            use_xref_stream: trailer.use_xref_stream,
            root_id,
            info_ref: trailer.info_ref,
            next_obj_num,
            objects: BTreeMap::new(),
            enc_ctx,
        })
    }

    /// Allocate a brand-new indirect object number and store `obj`.
    pub fn add_object(&mut self, obj: PdfObj) -> u32 {
        let id = self.next_obj_num;
        self.next_obj_num = self.next_obj_num.saturating_add(1);
        self.objects.insert(id, (0, obj));
        id
    }

    /// Reserve an indirect object number before populating its contents.
    pub fn reserve_object_id(&mut self) -> u32 {
        let id = self.next_obj_num;
        self.next_obj_num = self.next_obj_num.saturating_add(1);
        id
    }

    /// Override an existing indirect object `(obj_num, gen_num)` in this incremental revision.
    pub fn update_object(&mut self, obj_num: u32, gen_num: u16, obj: PdfObj) {
        if obj_num >= self.next_obj_num {
            self.next_obj_num = obj_num.saturating_add(1);
        }
        self.objects.insert(obj_num, (gen_num, obj));
    }

    /// Serialize the incremental tail bytes (ready to append directly after the original file).
    pub fn finish_tail(self) -> Result<Vec<u8>, PdfError> {
        let (out, _) = self.serialize_internal()?;
        Ok(out)
    }

    /// Serialize an incremental tail containing a `/ByteRange` + `/Contents` signature placeholder.
    pub fn finish_for_signature(self) -> Result<PreparedSignatureTail, PdfError> {
        let base_len = self.base_len;
        let (tail_bytes, marks) = self.serialize_internal()?;
        let byte_range_offset = marks.byte_range_offset.ok_or_else(|| {
            PdfError::Invalid("missing ByteRangePlaceholder in signature update".into())
        })?;
        let (contents_lt_in_tail, contents_gt_in_tail, max_der_bytes) =
            marks.contents_span.ok_or_else(|| {
                PdfError::Invalid("missing SigContentsPlaceholder in signature update".into())
            })?;
        let mut prepared = PreparedSignatureTail {
            base_len,
            tail_bytes,
            byte_range_offset,
            contents_lt_in_tail,
            contents_gt_in_tail,
            max_der_bytes,
            byte_range: [0; 4],
        };
        prepared.patch_byte_range()?;
        Ok(prepared)
    }

    fn serialize_internal(self) -> Result<(Vec<u8>, SigMarks), PdfError> {
        let mut out = Vec::new();
        out.push(b'\n');

        let mut marks = SigMarks::default();
        let mut offsets: BTreeMap<u32, (u64, u16)> = BTreeMap::new();
        for (&obj_num, (gen_num, obj)) in &self.objects {
            let abs_offset = self.base_len + out.len() as u64;
            offsets.insert(obj_num, (abs_offset, *gen_num));
            let _ = writeln!(out, "{obj_num} {gen_num} obj");
            obj.write_with_ctx(
                &mut out,
                (obj_num, *gen_num),
                self.enc_ctx.as_ref(),
                &mut marks,
            )?;
            out.extend_from_slice(b"\nendobj\n");
        }

        let xref_offset = self.base_len + out.len() as u64;
        if self.use_xref_stream {
            self.write_xref_stream(&mut out, &mut offsets, xref_offset);
        } else {
            self.write_classic_xref(&mut out, &offsets);
        }

        let _ = write!(out, "startxref\n{xref_offset}\n%%EOF\n");
        Ok((out, marks))
    }

    fn trailer_extra_entries(&self) -> String {
        let mut extra = String::new();
        if let Some((in_num, in_gen)) = self.info_ref {
            let _ = write!(extra, " /Info {in_num} {in_gen} R");
        }
        if let Some(ctx) = &self.enc_ctx {
            let (en, eg) = ctx.encrypt_ref;
            let _ = write!(extra, " /Encrypt {en} {eg} R");
            if let Some((id0, id1)) = &ctx.file_id {
                let mut h0 = Vec::new();
                let mut h1 = Vec::new();
                write_hex_string(&mut h0, id0);
                write_hex_string(&mut h1, id1);
                let _ = write!(
                    extra,
                    " /ID [{} {}]",
                    String::from_utf8_lossy(&h0),
                    String::from_utf8_lossy(&h1)
                );
            }
        }
        extra
    }

    fn write_classic_xref(&self, out: &mut Vec<u8>, offsets: &BTreeMap<u32, (u64, u16)>) {
        out.extend_from_slice(b"xref\n");
        for (start, entries) in group_contiguous(offsets) {
            let _ = writeln!(out, "{start} {}", entries.len());
            for (offset, gen_num) in entries {
                let _ = writeln!(out, "{offset:010} {gen_num:05} n ");
            }
        }
        let size = self.next_obj_num;
        let (root_num, root_gen) = self.root_id;
        let prev = self.prev_xref_offset;
        let extra = self.trailer_extra_entries();
        let _ = write!(
            out,
            "trailer\n<< /Size {size} /Root {root_num} {root_gen} R /Prev {prev}{extra} >>\n"
        );
    }

    fn write_xref_stream(
        &self,
        out: &mut Vec<u8>,
        offsets: &mut BTreeMap<u32, (u64, u16)>,
        xref_offset: u64,
    ) {
        let xref_obj_num = self.next_obj_num;
        let size = xref_obj_num.saturating_add(1);
        offsets.insert(xref_obj_num, (xref_offset, 0));

        let use_u64 = offsets.values().any(|&(off, _)| off > u64::from(u32::MAX));
        let offset_width: u8 = if use_u64 { 8 } else { 4 };

        let groups = group_contiguous(offsets);
        let mut index_arr = String::new();
        let mut stream_data = Vec::with_capacity(offsets.len() * (1 + offset_width as usize + 2));
        for (start, entries) in groups {
            if !index_arr.is_empty() {
                index_arr.push(' ');
            }
            let _ = write!(index_arr, "{start} {}", entries.len());
            for (offset, gen_num) in entries {
                stream_data.push(1u8);
                if use_u64 {
                    stream_data.extend_from_slice(&offset.to_be_bytes());
                } else {
                    stream_data.extend_from_slice(&(offset as u32).to_be_bytes());
                }
                stream_data.extend_from_slice(&gen_num.to_be_bytes());
            }
        }

        let (root_num, root_gen) = self.root_id;
        let prev = self.prev_xref_offset;
        let len = stream_data.len();
        let extra = self.trailer_extra_entries();
        let _ = write!(
            out,
            "{xref_obj_num} 0 obj\n<< /Type /XRef /Size {size} /W [1 {offset_width} 2] /Index [{index_arr}] /Root {root_num} {root_gen} R /Prev {prev}{extra} /Length {len} >>\nstream\n"
        );
        out.extend_from_slice(&stream_data);
        out.extend_from_slice(b"\nendstream\nendobj\n");
    }
}

fn encrypt_if_needed(
    plaintext: &[u8],
    obj_id: (u32, u16),
    enc: Option<&EncryptedIncContext>,
    is_stream: bool,
) -> Result<Vec<u8>, PdfError> {
    let Some(ctx) = enc else {
        return Ok(plaintext.to_vec());
    };
    let filter = if is_stream {
        ctx.state.get_stream_filter()
    } else {
        ctx.state.get_string_filter()
    };
    let key = filter
        .compute_key(ctx.state.file_encryption_key(), obj_id)
        .map_err(|e| PdfError::Invalid(format!("PDF object key derivation failed: {e}")))?;
    filter
        .encrypt(&key, plaintext)
        .map_err(|e| PdfError::Invalid(format!("PDF object encryption failed: {e}")))
}

fn write_pdf_name(out: &mut Vec<u8>, bytes: &[u8]) {
    out.push(b'/');
    for &b in bytes {
        if b <= 0x20
            || b >= 0x7F
            || matches!(
                b,
                b'#' | b'/' | b'%' | b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}'
            )
        {
            let _ = write!(out, "#{b:02X}");
        } else {
            out.push(b);
        }
    }
}

fn write_hex_string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.push(b'<');
    for &b in bytes {
        let _ = write!(out, "{b:02X}");
    }
    out.push(b'>');
}

fn group_contiguous(offsets: &BTreeMap<u32, (u64, u16)>) -> Vec<(u32, Vec<(u64, u16)>)> {
    let mut groups: Vec<(u32, Vec<(u64, u16)>)> = Vec::new();
    for (&obj_num, &entry) in offsets {
        if let Some((start, list)) = groups.last_mut()
            && *start + list.len() as u32 == obj_num
        {
            list.push(entry);
            continue;
        }
        groups.push((obj_num, vec![entry]));
    }
    groups
}

fn compress_flate(data: &[u8]) -> Option<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(data).ok()?;
    encoder.finish().ok()
}
