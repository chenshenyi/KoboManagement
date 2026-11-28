//! 只為了換封面而讀寫 zip（epub）：整個檔案讀進記憶體（有上限），解析中央目錄與每個項目的本地標頭。
//!
//! 改寫（[`Archive::rewrite`]）時沒換的項目「本地標頭＋資料（＋資料描述）」逐位元組照抄、順序不變；
//! 換掉的項目寫新的本地標頭（不壓縮、不帶資料描述），中央目錄照抄、只改偏移（換掉的項目另改方法、CRC、大小）；
//! 新增的項目（不壓縮）接在最後，時間沿用第一個項目的。
//! 不支援的格式一律拒絕：Zip64、分卷、加密項目、重複名稱、非 UTF-8 檔名、項目互相重疊。

use std::collections::{BTreeMap, BTreeSet};
use std::str;

use miniz_oxide::inflate::decompress_to_vec_with_limit;

/// 整個 epub 讀進記憶體處理的上限
pub const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
/// 解壓 OPF、container.xml 的上限
const MAX_INFLATED_BYTES: usize = 16 * 1024 * 1024;

const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const END_SIGNATURE: u32 = 0x0605_4b50;
const ZIP64_LOCATOR_SIGNATURE: u32 = 0x0706_4b50;
const LOCAL_HEADER_BYTES: usize = 30;
const CENTRAL_HEADER_BYTES: usize = 46;
const END_RECORD_BYTES: usize = 22;
const ZIP64_LOCATOR_BYTES: usize = 20;
const MAX_COMMENT_BYTES: usize = 0xffff;
const ZIP64_EXTRA_ID: u16 = 0x0001;
const FLAG_ENCRYPTED: u16 = 0x0001;
const FLAG_DATA_DESCRIPTOR: u16 = 0x0008;
const FLAG_UTF8: u16 = 0x0800;
pub const METHOD_STORED: u16 = 0;
const METHOD_DEFLATED: u16 = 8;
/// epub 規定第一個項目是不壓縮的 `mimetype`
pub const MIMETYPE_NAME: &str = "mimetype";

/// 中央目錄裡的一個項目
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub method: u16,
    flags: u16,
    crc: u32,
    compressed: usize,
    local_offset: usize,
    /// 這個項目在中央目錄裡的位元組範圍
    central: (usize, usize),
    /// 資料（壓縮後）的位元組範圍
    data: (usize, usize),
}

/// 解析好的 zip
#[derive(Debug, Clone)]
pub struct Archive {
    bytes: Vec<u8>,
    /// 中央目錄的順序
    entries: Vec<Entry>,
    end_record: usize,
}

fn slice(bytes: &[u8], start: usize, length: usize) -> Result<&[u8], String> {
    start
        .checked_add(length)
        .and_then(|end| bytes.get(start..end))
        .ok_or_else(|| "zip 結構不完整（超出檔案範圍）".to_owned())
}

fn read_u16(bytes: &[u8], at: usize) -> Result<u16, String> {
    let field: [u8; 2] = slice(bytes, at, 2)?.try_into().map_err(|error| format!("zip 欄位長度不對：{error}"))?;
    Ok(u16::from_le_bytes(field))
}

fn read_u32(bytes: &[u8], at: usize) -> Result<u32, String> {
    let field: [u8; 4] = slice(bytes, at, 4)?.try_into().map_err(|error| format!("zip 欄位長度不對：{error}"))?;
    Ok(u32::from_le_bytes(field))
}

fn read_offset(bytes: &[u8], at: usize) -> Result<usize, String> {
    let value = read_u32(bytes, at)?;
    if value == u32::MAX {
        return Err("書檔是 Zip64 格式，不支援".to_owned());
    }
    usize::try_from(value).map_err(|error| error.to_string())
}

fn put_u16(bytes: &mut [u8], at: usize, value: u16) -> Result<(), String> {
    let field = bytes.get_mut(at..at.saturating_add(2)).ok_or("zip 欄位超出範圍")?;
    field.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

fn put_u32(bytes: &mut [u8], at: usize, value: u32) -> Result<(), String> {
    let field = bytes.get_mut(at..at.saturating_add(4)).ok_or("zip 欄位超出範圍")?;
    field.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

fn to_u32(value: usize) -> Result<u32, String> {
    u32::try_from(value).map_err(|error| format!("改寫後超過 4 GiB，需要 Zip64，不支援（{error}）"))
}

/// 從檔尾往前找中央目錄結尾記錄（註解長度要剛好接到檔尾）
fn find_end_record(bytes: &[u8]) -> Result<usize, String> {
    let latest = bytes.len().checked_sub(END_RECORD_BYTES).ok_or("不是 zip 檔（太短）")?;
    let earliest = latest.saturating_sub(MAX_COMMENT_BYTES);
    (earliest..=latest)
        .rev()
        .find(|&at| {
            read_u32(bytes, at).is_ok_and(|signature| signature == END_SIGNATURE)
                && read_u16(bytes, at + 20)
                    .is_ok_and(|comment| at + END_RECORD_BYTES + usize::from(comment) == bytes.len())
        })
        .ok_or_else(|| "不是 zip 檔（找不到中央目錄）".to_owned())
}

fn has_zip64_extra(extra: &[u8]) -> bool {
    let mut at = 0;
    while let (Ok(id), Ok(length)) = (read_u16(extra, at), read_u16(extra, at + 2)) {
        if id == ZIP64_EXTRA_ID {
            return true;
        }
        at += 4 + usize::from(length);
    }
    false
}

/// 名稱一定要是 UTF-8；沒有 UTF-8 旗標時只接受 ASCII（否則是 CP437 之類的舊編碼）
fn entry_name(raw: &[u8], flags: u16) -> Result<String, String> {
    let name = str::from_utf8(raw).map_err(|error| format!("書檔裡有不是 UTF-8 的檔名，不支援（{error}）"))?;
    if flags & FLAG_UTF8 == 0 && !name.is_ascii() {
        return Err(format!("書檔裡的檔名「{name}」沒有標示 UTF-8，不支援"));
    }
    Ok(name.to_owned())
}

fn parse_entry(bytes: &[u8], at: usize) -> Result<Entry, String> {
    if read_u32(bytes, at)? != CENTRAL_SIGNATURE {
        return Err("zip 的中央目錄壞掉".to_owned());
    }
    let flags = read_u16(bytes, at + 8)?;
    let name_length = usize::from(read_u16(bytes, at + 28)?);
    let extra_length = usize::from(read_u16(bytes, at + 30)?);
    let comment_length = usize::from(read_u16(bytes, at + 32)?);
    let name = entry_name(slice(bytes, at + CENTRAL_HEADER_BYTES, name_length)?, flags)?;
    let extra = slice(bytes, at + CENTRAL_HEADER_BYTES + name_length, extra_length)?;
    if has_zip64_extra(extra) || read_u32(bytes, at + 24)? == u32::MAX {
        return Err("書檔是 Zip64 格式，不支援".to_owned());
    }
    if flags & FLAG_ENCRYPTED != 0 {
        return Err(format!("書檔裡的「{name}」有加密，不支援"));
    }
    if read_u16(bytes, at + 34)? != 0 {
        return Err("書檔是分卷的 zip，不支援".to_owned());
    }
    let compressed = read_offset(bytes, at + 20)?;
    let local_offset = read_offset(bytes, at + 42)?;
    if read_u32(bytes, local_offset)? != LOCAL_SIGNATURE {
        return Err(format!("書檔裡「{name}」的本地標頭壞掉"));
    }
    let local_name_length = usize::from(read_u16(bytes, local_offset + 26)?);
    let local_extra_length = usize::from(read_u16(bytes, local_offset + 28)?);
    if slice(bytes, local_offset + LOCAL_HEADER_BYTES, local_name_length)? != name.as_bytes() {
        return Err(format!("書檔裡「{name}」的本地標頭跟中央目錄不一致"));
    }
    let data_start = local_offset + LOCAL_HEADER_BYTES + local_name_length + local_extra_length;
    slice(bytes, data_start, compressed)?;
    Ok(Entry {
        name,
        method: read_u16(bytes, at + 10)?,
        flags,
        crc: read_u32(bytes, at + 16)?,
        compressed,
        local_offset,
        central: (at, at + CENTRAL_HEADER_BYTES + name_length + extra_length + comment_length),
        data: (data_start, data_start + compressed),
    })
}

/// 依本地標頭的位置排序，每個項目的範圍到下一個項目（或中央目錄）為止；資料超出範圍就是互相重疊
fn spans(entries: &[Entry], central_start: usize) -> Result<BTreeMap<usize, usize>, String> {
    let starts: BTreeSet<usize> = entries.iter().map(|entry| entry.local_offset).collect();
    if starts.len() != entries.len() {
        return Err("書檔裡有兩個項目指向同一個位置".to_owned());
    }
    let ends = starts.iter().skip(1).copied().chain([central_start]);
    let spans: BTreeMap<usize, usize> = starts.iter().copied().zip(ends).collect();
    for entry in entries {
        let end = spans.get(&entry.local_offset).copied().unwrap_or_default();
        if entry.data.1 > end {
            return Err(format!("書檔裡的「{}」跟其他項目重疊", entry.name));
        }
    }
    Ok(spans)
}

impl Archive {
    /// 解析 zip；不支援的格式回傳原因
    pub fn parse(bytes: Vec<u8>) -> Result<Self, String> {
        let end_record = find_end_record(&bytes)?;
        if end_record >= ZIP64_LOCATOR_BYTES
            && read_u32(&bytes, end_record - ZIP64_LOCATOR_BYTES).is_ok_and(|value| value == ZIP64_LOCATOR_SIGNATURE)
        {
            return Err("書檔是 Zip64 格式，不支援".to_owned());
        }
        let count = read_u16(&bytes, end_record + 10)?;
        if read_u16(&bytes, end_record + 4)? != 0 || read_u16(&bytes, end_record + 8)? != count {
            return Err("書檔是分卷的 zip，不支援".to_owned());
        }
        if count == u16::MAX {
            return Err("書檔是 Zip64 格式，不支援".to_owned());
        }
        let central_size = read_offset(&bytes, end_record + 12)?;
        let central_start = read_offset(&bytes, end_record + 16)?;
        // 中央目錄要剛好接到結尾記錄：中間夾著其他資料（例：Zip64 或被附加過的檔案）就不認
        if central_start.checked_add(central_size) != Some(end_record) {
            return Err("zip 的中央目錄沒有接到結尾記錄，不支援".to_owned());
        }
        let mut entries = Vec::with_capacity(usize::from(count));
        let mut at = central_start;
        let mut names = BTreeSet::new();
        for _ in 0..count {
            let entry = parse_entry(&bytes, at)?;
            if !names.insert(entry.name.clone()) {
                return Err(format!("書檔裡有重複的檔名「{}」，不支援", entry.name));
            }
            at = entry.central.1;
            entries.push(entry);
        }
        if at != end_record {
            return Err("zip 的中央目錄項目數跟大小對不上".to_owned());
        }
        spans(&entries, central_start)?;
        Ok(Self { bytes, entries, end_record })
    }

    pub fn entry(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    /// 有沒有同名的項目（不分大小寫：FAT 上解開時會撞名）
    pub fn contains_ignoring_case(&self, name: &str) -> bool {
        self.entries.iter().any(|entry| entry.name.eq_ignore_ascii_case(name))
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// 壓縮後的資料（比對沒換的項目用）
    pub fn raw_data(&self, entry: &Entry) -> &[u8] {
        self.bytes.get(entry.data.0..entry.data.1).unwrap_or_default()
    }

    /// 解壓一個項目並檢查 CRC；只支援不壓縮與 deflate
    pub fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        let entry = self.entry(name).ok_or_else(|| format!("書檔裡沒有 {name}"))?;
        let raw = self.raw_data(entry);
        let content = match entry.method {
            METHOD_STORED => raw.to_vec(),
            METHOD_DEFLATED => decompress_to_vec_with_limit(raw, MAX_INFLATED_BYTES)
                .map_err(|error| format!("解壓 {name} 失敗：{error}"))?,
            other => return Err(format!("{name} 用了不支援的壓縮方式（{other}）")),
        };
        if crc32fast::hash(&content) != entry.crc {
            return Err(format!("{name} 的 CRC 不符，書檔可能壞了"));
        }
        Ok(content)
    }

    /// 第一個項目（中央目錄與檔案位置都是）是不壓縮的 `mimetype`
    pub fn mimetype_first(&self) -> bool {
        let first_by_offset = self.entries.iter().min_by_key(|entry| entry.local_offset);
        self.entries.first().is_some_and(|entry| entry.name == MIMETYPE_NAME && entry.method == METHOD_STORED)
            && first_by_offset.is_some_and(|entry| entry.name == MIMETYPE_NAME)
    }

    /// 把 replacements（名稱 → 新內容）的項目換掉、additions 接在最後，其他照抄。
    /// 要換的名稱都要存在，要新增的名稱都不能存在
    pub fn rewrite(
        &self,
        replacements: &BTreeMap<String, Vec<u8>>,
        additions: &[(String, Vec<u8>)],
    ) -> Result<Vec<u8>, String> {
        if let Some(missing) = replacements.keys().find(|name| self.entry(name).is_none()) {
            return Err(format!("書檔裡沒有 {missing}"));
        }
        if let Some((existing, _)) = additions.iter().find(|(name, _)| self.contains_ignoring_case(name)) {
            return Err(format!("書檔裡已經有 {existing}"));
        }
        let stamp = self.entries.first().map_or(Ok(0), |entry| read_u32(&self.bytes, entry.central.0 + 12))?;
        let central_start = read_offset(&self.bytes, self.end_record + 16)?;
        let spans = spans(&self.entries, central_start)?;
        let first = spans.keys().next().copied().unwrap_or(central_start);
        let mut output = slice(&self.bytes, 0, first)?.to_vec();
        let mut offsets = BTreeMap::new();
        for (&start, &end) in &spans {
            let entry = self.entries.iter().find(|entry| entry.local_offset == start).ok_or("zip 結構不一致")?;
            offsets.insert(entry.name.clone(), output.len());
            match replacements.get(&entry.name) {
                None => output.extend_from_slice(slice(&self.bytes, start, end - start)?),
                Some(content) => self.write_local(&mut output, entry, content)?,
            }
        }
        let mut added_offsets = Vec::new();
        for (name, content) in additions {
            added_offsets.push(output.len());
            output.extend_from_slice(&new_header(LOCAL_SIGNATURE, name, content, stamp, None)?);
            output.extend_from_slice(content);
        }
        let new_central_start = output.len();
        for entry in &self.entries {
            let mut record = slice(&self.bytes, entry.central.0, entry.central.1 - entry.central.0)?.to_vec();
            put_u32(&mut record, 42, to_u32(offsets.get(&entry.name).copied().unwrap_or_default())?)?;
            if let Some(content) = replacements.get(&entry.name) {
                put_u16(&mut record, 8, entry.flags & !FLAG_DATA_DESCRIPTOR)?;
                put_u16(&mut record, 10, METHOD_STORED)?;
                put_u32(&mut record, 16, crc32fast::hash(content))?;
                put_u32(&mut record, 20, to_u32(content.len())?)?;
                put_u32(&mut record, 24, to_u32(content.len())?)?;
            }
            output.extend_from_slice(&record);
        }
        for ((name, content), offset) in additions.iter().zip(added_offsets) {
            output.extend_from_slice(&new_header(CENTRAL_SIGNATURE, name, content, stamp, Some(offset))?);
        }
        let central_size = output.len() - new_central_start;
        let mut end = self.bytes.get(self.end_record..).unwrap_or_default().to_vec();
        let count = u16::try_from(self.entries.len() + additions.len())
            .map_err(|error| format!("項目超過 65535 個，需要 Zip64，不支援（{error}）"))?;
        put_u16(&mut end, 8, count)?;
        put_u16(&mut end, 10, count)?;
        put_u32(&mut end, 12, to_u32(central_size)?)?;
        put_u32(&mut end, 16, to_u32(new_central_start)?)?;
        output.extend_from_slice(&end);
        Ok(output)
    }

    /// 新的本地標頭：版本、時間沿用原本的，不壓縮、不帶額外欄位與資料描述
    fn write_local(&self, output: &mut Vec<u8>, entry: &Entry, content: &[u8]) -> Result<(), String> {
        let start = entry.local_offset;
        let mut header = slice(&self.bytes, start, LOCAL_HEADER_BYTES)?.to_vec();
        put_u16(&mut header, 6, entry.flags & !FLAG_DATA_DESCRIPTOR)?;
        put_u16(&mut header, 8, METHOD_STORED)?;
        put_u32(&mut header, 14, crc32fast::hash(content))?;
        put_u32(&mut header, 18, to_u32(content.len())?)?;
        put_u32(&mut header, 22, to_u32(content.len())?)?;
        put_u16(&mut header, 26, u16::try_from(entry.name.len()).map_err(|error| error.to_string())?)?;
        put_u16(&mut header, 28, 0)?;
        output.extend_from_slice(&header);
        output.extend_from_slice(entry.name.as_bytes());
        output.extend_from_slice(content);
        Ok(())
    }
}

const VERSION_NEEDED: u16 = 20;

/// 新增項目的本地標頭（offset 是 None）或中央目錄記錄：不壓縮、UTF-8 檔名、沒有額外欄位與註解
fn new_header(
    signature: u32,
    name: &str,
    content: &[u8],
    stamp: u32,
    offset: Option<usize>,
) -> Result<Vec<u8>, String> {
    let name_length = u16::try_from(name.len()).map_err(|error| error.to_string())?;
    let size = to_u32(content.len())?;
    let mut header = signature.to_le_bytes().to_vec();
    if offset.is_some() {
        header.extend_from_slice(&VERSION_NEEDED.to_le_bytes());
    }
    for value in [VERSION_NEEDED, FLAG_UTF8, METHOD_STORED] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    for value in [stamp, crc32fast::hash(content), size, size] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    header.extend_from_slice(&name_length.to_le_bytes());
    header.extend_from_slice(&0_u16.to_le_bytes());
    if let Some(offset) = offset {
        // 註解長度、起始分卷、內部屬性（各 2）、外部屬性（4）、本地標頭位置
        header.extend_from_slice(&[0; 10]);
        header.extend_from_slice(&to_u32(offset)?.to_le_bytes());
    }
    header.extend_from_slice(name.as_bytes());
    Ok(header)
}

/// 改寫後的檢查：原有項目的名稱與順序相同、新增的接在最後、沒換的項目壓縮後的資料逐位元組相同、
/// 換掉與新增的項目解出來是新內容、`mimetype` 仍是第一個且不壓縮
pub fn verify_rewrite(
    original: &Archive,
    rewritten: &Archive,
    replacements: &BTreeMap<String, Vec<u8>>,
    additions: &[(String, Vec<u8>)],
) -> Result<(), String> {
    let names = |archive: &Archive| archive.entries.iter().map(|entry| entry.name.clone()).collect::<Vec<_>>();
    let mut expected = names(original);
    expected.extend(additions.iter().map(|(name, _)| name.clone()));
    if names(rewritten) != expected {
        return Err("改寫後的項目名稱或順序跟預期不同".to_owned());
    }
    for (name, content) in additions {
        if rewritten.read(name)? != *content {
            return Err(format!("改寫後新增的 {name} 跟新封面不同"));
        }
    }
    if !rewritten.mimetype_first() {
        return Err("改寫後 mimetype 不是第一個不壓縮的項目".to_owned());
    }
    for (before, after) in original.entries.iter().zip(&rewritten.entries) {
        match replacements.get(&before.name) {
            Some(content) => {
                if rewritten.read(&after.name)? != *content {
                    return Err(format!("改寫後的 {} 跟新封面不同", after.name));
                }
            }
            None => {
                if original.raw_data(before) != rewritten.raw_data(after)
                    || (before.method, before.crc, before.compressed) != (after.method, after.crc, after.compressed)
                {
                    return Err(format!("改寫後沒換的 {} 變了", after.name));
                }
            }
        }
    }
    Ok(())
}
