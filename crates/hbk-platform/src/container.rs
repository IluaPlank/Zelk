//! Контейнер V8 Storage (формат файлов `.hbk`, `.cf`, `.epf`): заголовок 16 байт, затем документы
//! из цепочек блоков. Блок начинается с `\r\n<длина документа> <длина блока> <следующий блок> \r\n`
//! (числа — 8 hex-цифр), первый документ по адресу 16 — оглавление из троек (адрес заголовка,
//! адрес данных, 0x7fffffff).

use crate::Error;
use std::collections::BTreeMap;

const END_MARKER: u32 = 0x7fff_ffff;
const BLOCK_HEADER_LEN: usize = 31;

pub fn read_files(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, Error> {
    if bytes.len() < 16 + BLOCK_HEADER_LEN {
        return Err(Error::Container("файл короче заголовка".into()));
    }
    let toc = read_document(bytes, 16)?;
    let mut files = BTreeMap::new();
    for entry in toc.chunks_exact(12) {
        let header_addr = u32::from_le_bytes(entry[0..4].try_into().unwrap());
        let data_addr = u32::from_le_bytes(entry[4..8].try_into().unwrap());
        if header_addr == END_MARKER || data_addr == END_MARKER {
            continue;
        }
        let header = read_document(bytes, header_addr as usize)?;
        let name = file_name(&header)?;
        let data = read_document(bytes, data_addr as usize)?;
        files.insert(name, data);
    }
    Ok(files)
}

/// Заголовок файла: дата создания (8 байт), дата изменения (8), резерв (4), имя в UTF-16LE до нуля.
fn file_name(header: &[u8]) -> Result<String, Error> {
    if header.len() < 20 {
        return Err(Error::Container("заголовок файла короче 20 байт".into()));
    }
    let units: Vec<u16> = header[20..]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16(&units).map_err(|_| Error::Container("имя файла не UTF-16".into()))
}

fn read_document(bytes: &[u8], mut addr: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let mut total: Option<usize> = None;
    let mut guard = 0usize;
    while addr as u32 != END_MARKER {
        guard += 1;
        if guard > 1_000_000 {
            return Err(Error::Container("цикл в цепочке блоков".into()));
        }
        let header = bytes
            .get(addr..addr + BLOCK_HEADER_LEN)
            .ok_or_else(|| Error::Container(format!("блок {addr:#x} за пределами файла")))?;
        let doc_len = hex_field(&header[2..10])?;
        let block_len = hex_field(&header[11..19])?;
        let next = hex_field(&header[20..28])?;
        if total.is_none() {
            total = Some(doc_len);
        }
        let start = addr + BLOCK_HEADER_LEN;
        let remaining = total.unwrap().saturating_sub(out.len());
        let take = block_len.min(remaining);
        let chunk = bytes
            .get(start..start + take)
            .ok_or_else(|| Error::Container(format!("данные блока {addr:#x} за пределами файла")))?;
        out.extend_from_slice(chunk);
        if out.len() >= total.unwrap() {
            break;
        }
        addr = next;
    }
    Ok(out)
}

fn hex_field(raw: &[u8]) -> Result<usize, Error> {
    let text = std::str::from_utf8(raw).map_err(|_| Error::Container("заголовок блока не ASCII".into()))?;
    usize::from_str_radix(text, 16).map_err(|_| Error::Container(format!("не hex: {text:?}")))
}
